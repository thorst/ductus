# Backups of ductus-postgres to another machine's share, as ductus-postgres-setup.sh --backup-to
# does on Linux. As an administrator, once:
#
#   & "C:\Program Files\Ductus Postgres\backup.ps1" -To \\nas1\ductus-backup [-Credential (Get-Credential)]
#
#   1. Continuous archiving: each finished 16 MB piece of Postgres's write-ahead log (WAL), and at
#      least once a minute while anything is written, copied to <To>\wal by Postgres itself
#      (archive_command: this script with -Archive), gzipped: a piece closed by the clock is
#      mostly empty. A restore loses at most the last minute.
#   2. A base backup to <To>\base now and every Sunday at 02:30 (a scheduled task; one missed while
#      the server was off runs when it's back), the last two kept, with the log since the older.
#
# Who connects to the share: this server's own account (HOSPITAL\DB1$: give it Modify on the share
# and the folder) where both are in a domain; else -Credential, an account on the other machine,
# kept encrypted for this machine in C:\ProgramData\Ductus Postgres\backup (administrators, SYSTEM
# and the database's service can read it).
#
#   backup.ps1 -Status      what's set up, the last archived piece, the base backups (exit 1 when
#                           something's wrong)
#   backup.ps1 -Now         a base backup now (what the scheduled task runs)
#   backup.ps1 -Off         stop archiving and remove the task; what's in <To> stays
#
# Run -To again to change where. Windows PowerShell 5.1. Restoring: docs/install/postgres-with-ductus.md.
[CmdletBinding(DefaultParameterSetName = "Status")]
param(
    [Parameter(ParameterSetName = "Setup", Mandatory)] [string] $To,
    [Parameter(ParameterSetName = "Setup")] [pscredential] $Credential,
    # Accept a folder on this machine's own disks (a second disk; tests): lost with the machine.
    [Parameter(ParameterSetName = "Setup")] [switch] $AllowLocal,
    [Parameter(ParameterSetName = "Now", Mandatory)] [switch] $Now,
    [Parameter(ParameterSetName = "Status")] [switch] $Status,
    [Parameter(ParameterSetName = "Off", Mandatory)] [switch] $Off,
    # The installer's: the scheduled task made again after an uninstall, when backups are set up.
    [Parameter(ParameterSetName = "Register", Mandatory)] [switch] $Register,
    # Postgres's archive_command: the piece's path (%p) and name (%f).
    [Parameter(ParameterSetName = "Archive", Mandatory)] [string] $Archive,
    # Postgres's restore_command: where to put the piece %f (%p). It also unpacks the pieces after
    # it into restore-ahead in the data folder, which the command tries first (starting PowerShell
    # for each of a week's pieces would take hours): move /y "restore-ahead\%f" "%p" || this script.
    [Parameter(ParameterSetName = "Restore", Mandatory)] [string] $Restore,
    [Parameter(ParameterSetName = "Archive", Mandatory)] [Parameter(ParameterSetName = "Restore", Mandatory)] [string] $Name,
    # Where the backups are, on a machine where they aren't set up (a replacement server).
    [Parameter(ParameterSetName = "Restore")] [string] $From,
    [string] $Root = (Join-Path $env:ProgramData "Ductus Postgres"),
    # The programs; default: bin beside this script.
    [string] $Bin,
    [string] $Service = "ductus-postgres",
    # A test as an ordinary user: no service, no scheduled task, no folder locked.
    [switch] $NoService
)
$ErrorActionPreference = "Stop"
# Here, not as the parameter's default: Windows PowerShell has no $PSScriptRoot yet there.
if (-not $Bin) { $Bin = Join-Path $PSScriptRoot "bin" }
$data = Join-Path $Root "data"
$folder = Join-Path $Root "backup"
$settingsFile = Join-Path $folder "backup.json"
$conf = Join-Path $data "conf.d\ductus-backup.conf"
$task = "Ductus Postgres backup"

function Settings {
    if (-not (Test-Path -LiteralPath $settingsFile)) { throw "backups aren't set up here: backup.ps1 -To \\server\share" }
    Get-Content -LiteralPath $settingsFile -Raw | ConvertFrom-Json
}
function Connect-Share($s) {
    # With -Credential: a connection for this process's account, kept by Windows until it signs out
    # or the machine restarts; asked for again, it's the same one. Never "can I see the share
    # already?" first: as this process's own account that's access denied, or a share everyone may
    # read and only the given account may write.
    if (-not $s.user) { return }
    Add-Type -AssemblyName System.Security
    $secret = [Security.Cryptography.ProtectedData]::Unprotect([Convert]::FromBase64String($s.secret), $null, "LocalMachine")
    $share = ($s.to -split '\\')[0..3] -join '\'
    try {
        # In this process (no drive letter, not remembered), so the password is on no command line.
        (New-Object -ComObject WScript.Network).MapNetworkDrive("", $share, $false, $s.user, [Text.Encoding]::UTF8.GetString($secret))
    } catch {
        # An administrator already connected to that server as someone else (Windows allows one
        # account at a time): fine when that account sees the share.
        $why = "$_".Trim()
        if (-not (Test-Path -LiteralPath $s.to -ErrorAction SilentlyContinue)) { throw "can't connect to $share as $($s.user): $why" }
    }
}
function Compress-Flushed([string] $source, [string] $to) {
    # On the other machine's disk when this returns, not in a cache. Shared for writing: Postgres
    # may hold the piece open.
    $in = [IO.File]::Open($source, "Open", "Read", "ReadWrite, Delete")
    try {
        $out = [IO.File]::Open($to, "Create", "Write", "None")
        try {
            $gzip = [IO.Compression.GZipStream]::new($out, [IO.Compression.CompressionLevel]::Fastest, $true)
            try { $in.CopyTo($gzip, 1MB) } finally { $gzip.Dispose() }
            $out.Flush($true)
        } finally { $out.Dispose() }
    } finally { $in.Dispose() }
}
function Expand-To([string] $gz, $out) {
    $in = [IO.File]::OpenRead($gz)
    try {
        $gzip = [IO.Compression.GZipStream]::new($in, [IO.Compression.CompressionMode]::Decompress)
        try { $gzip.CopyTo($out, 1MB) } finally { $gzip.Dispose() }
    } finally { $in.Dispose() }
}
function Test-Same([string] $piece, [string] $gz) {
    $there = [IO.MemoryStream]::new()
    Expand-To $gz $there
    $there.Position = 0
    (Get-FileHash -LiteralPath $piece).Hash -eq (Get-FileHash -InputStream $there).Hash
}
function Port { [int](Select-String -LiteralPath (Join-Path $data "conf.d\ductus.conf") -Pattern '^port = (\d+)').Matches[0].Groups[1].Value }
function Invoke-Pg([string] $exe, [string[]] $arguments) {
    # As the superuser, whose password the installer wrote beside the data.
    $env:PGPASSWORD = (Get-Content -LiteralPath (Join-Path $Root "postgres-password.txt") -Raw).Trim()
    $ErrorActionPreference = "Continue" # a native program's stderr is text until its exit code says so
    $out = & (Join-Path $Bin $exe) @arguments 2>&1 | ForEach-Object { "$_" }
    $code = $LASTEXITCODE
    $ErrorActionPreference = "Stop"
    Remove-Item env:PGPASSWORD
    if ($code -ne 0) { throw "$exe exited $code`: $($out -join '; ')" }
    $out
}
function Sql([string] $sql) { Invoke-Pg "psql.exe" @("-X", "-q", "-h", "localhost", "-p", (Port), "-U", "postgres", "-d", "postgres", "-v", "ON_ERROR_STOP=1", "-Atc", $sql) }
function Bases([string] $to) {
    # Finished ones only (a backup under way is .partial), oldest first.
    @(Get-ChildItem -LiteralPath (Join-Path $to "base") -Directory -ErrorAction SilentlyContinue | Where-Object Name -match '^\d{8}T\d{6}Z$' | Sort-Object Name)
}
function Restart-Postgres {
    if ($NoService) { Write-Host "  (restart Postgres to apply it)"; return }
    # -Force: services that depend on it are stopped too; the engine isn't one, it waits and reconnects.
    Restart-Service $Service -Force
    for ($i = 0; $i -lt 60; $i++) { & (Join-Path $Bin "pg_isready.exe") -q -h localhost -p (Port); if ($LASTEXITCODE -eq 0) { return }; Start-Sleep -Milliseconds 500 }
    throw "Postgres didn't come back within 30 s: its log is in $data\log"
}
function Register-Backup {
    if ($NoService) { return }
    $run = New-ScheduledTaskAction -Execute "$env:SystemRoot\System32\WindowsPowerShell\v1.0\powershell.exe" `
        -Argument "-NoProfile -NonInteractive -ExecutionPolicy Bypass -File `"$PSCommandPath`" -Now"
    $when = New-ScheduledTaskTrigger -Weekly -DaysOfWeek Sunday -At "02:30"
    $how = New-ScheduledTaskSettingsSet -StartWhenAvailable -ExecutionTimeLimit (New-TimeSpan -Hours 12) `
        -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries
    Register-ScheduledTask -TaskName $task -Action $run -Trigger $when -Settings $how -User "SYSTEM" -RunLevel Highest -Force `
        -Description "Ductus Postgres: a base backup every Sunday at 02:30 (backup.ps1)" | Out-Null
}
function Backup {
    $s = Settings
    Connect-Share $s
    $at = [DateTime]::UtcNow.ToString("yyyyMMddTHHmmssZ")
    $base = Join-Path $s.to "base"
    # What an interrupted backup left (the server went down under it).
    Get-ChildItem -LiteralPath $base -Directory -Filter "*.partial" | Remove-Item -Recurse -Force
    Invoke-Pg "pg_basebackup.exe" @("-h", "localhost", "-p", (Port), "-U", "postgres", "-D", "$base\$at.partial", "-Ft", "-z", "-X", "fetch", "-c", "fast") | Out-Null
    # The first piece of the log it needs: kept beside it, for the cleanup below.
    $manifest = Get-Content -LiteralPath "$base\$at.partial\backup_manifest" -Raw | ConvertFrom-Json
    $range = @($manifest.'WAL-Ranges')[0]
    $start = Sql "SET search_path = pg_catalog; SELECT lpad(to_hex($($range.Timeline)), 8, '0') || substr(upper(pg_walfile_name('$($range.'Start-LSN')')), 9)"
    Set-Content -LiteralPath "$base\$at.partial\wal-start" -Value $start.ToUpper() -NoNewline -Encoding ascii
    Rename-Item -LiteralPath "$base\$at.partial" -NewName $at
    $all = Bases $s.to
    if ($all.Count -gt 2) { $all[0..($all.Count - 3)] | ForEach-Object { Remove-Item -LiteralPath $_.FullName -Recurse -Force } }
    $oldest = (Bases $s.to)[0]
    $keep = Get-Content -LiteralPath (Join-Path $oldest.FullName "wal-start") -Raw -ErrorAction SilentlyContinue
    if ($keep) { Invoke-Pg "pg_archivecleanup.exe" @("-x", ".gz", (Join-Path $s.to "wal"), $keep.Trim()) | Out-Null }
    $size = (Get-ChildItem -LiteralPath "$base\$at" | Measure-Object Length -Sum).Sum
    "base backup $at`: $([math]::Round($size / 1MB)) MB"
}

switch ($PSCmdlet.ParameterSetName) {
    "Archive" {
        # Postgres keeps the piece and tries again (in its log) whenever this exits non-zero.
        try {
            $s = Settings
            Connect-Share $s
            $there = Join-Path $s.to "wal\$Name.gz"
            if (Test-Path -LiteralPath $there) {
                # The same piece again, after a crash between the copy and Postgres noting it.
                if (Test-Same $Archive $there) { exit 0 }
                throw "$there is already archived and differs: is another server archiving there?"
            }
            # Copied under another name, then renamed: the archive never holds half a piece.
            Compress-Flushed $Archive "$there.part"
            Move-Item -LiteralPath "$there.part" -Destination $there
            exit 0
        } catch {
            [Console]::Error.WriteLine("backup.ps1 -Archive $Name`: $_")
            exit 1
        }
    }
    "Restore" {
        # 1 says "no such piece", which Postgres takes for the end of the log: it opens the database
        # with what it has. So anything else (the share unreachable, a damaged piece) is 255, which
        # stops the restore instead of ending it early with messages missing.
        try {
            $s = if (-not $From -or (Test-Path -LiteralPath $settingsFile)) { Settings } else { [pscustomobject]@{ to = $From } }
            if ($From) { $s.to = $From.TrimEnd('\') } # with the account backups are set up with, if any
            Connect-Share $s
            $there = Join-Path $s.to "wal\$Name.gz"
            $ahead = Join-Path (Get-Location) "restore-ahead"
            if (-not (Test-Path -LiteralPath $there)) {
                if (-not (Test-Path -LiteralPath (Join-Path $s.to "wal"))) { throw "can't reach $($s.to)\wal" }
                Remove-Item -LiteralPath $ahead -Recurse -Force -ErrorAction SilentlyContinue
                exit 1
            }
            $out = [IO.File]::Open((Join-Path (Get-Location) $Restore), "Create", "Write", "None")
            try { Expand-To $there $out } finally { $out.Dispose() }
            if ($Name -match '^[0-9A-F]{24}$') {
                New-Item -ItemType Directory -Force $ahead | Out-Null
                $next = [IO.Directory]::EnumerateFiles((Join-Path $s.to "wal"), $Name.Substring(0, 8) + "*.gz") |
                    ForEach-Object { [IO.Path]::GetFileNameWithoutExtension($_) } |
                    Where-Object { $_ -match '^[0-9A-F]{24}$' -and $_ -gt $Name } | Sort-Object | Select-Object -First 64
                foreach ($n in $next) {
                    $out = [IO.File]::Open((Join-Path $ahead "$n.part"), "Create", "Write", "None")
                    try { Expand-To (Join-Path $s.to "wal\$n.gz") $out } finally { $out.Dispose() }
                    Move-Item -LiteralPath (Join-Path $ahead "$n.part") -Destination (Join-Path $ahead $n) -Force
                }
            }
            exit 0
        } catch {
            [Console]::Error.WriteLine("backup.ps1 -Restore $Name`: $_")
            exit 255
        }
    }
    "Now" {
        $log = Join-Path $folder "backup.log"
        try {
            $said = Backup
            "$(Get-Date -Format s) $said" | Add-Content -LiteralPath $log -Encoding utf8
            Write-Host $said
            exit 0
        } catch {
            "$(Get-Date -Format s) FAILED: $_" | Add-Content -LiteralPath $log -Encoding utf8
            Write-Host "FAILED: $_"
            exit 1
        }
    }
    "Register" { if (Test-Path -LiteralPath $settingsFile) { Register-Backup }; exit 0 }
    "Off" {
        if (Test-Path -LiteralPath $conf) { Remove-Item -LiteralPath $conf; Restart-Postgres }
        if (-not $NoService) { Unregister-ScheduledTask -TaskName $task -Confirm:$false -ErrorAction SilentlyContinue }
        Remove-Item -LiteralPath $folder -Recurse -Force -ErrorAction SilentlyContinue
        Write-Host "backups are off; what was backed up stays where it is"
        exit 0
    }
    "Status" {
        $problems = 0
        try {
            $s = Settings
            Write-Host "backups go to $($s.to)$(if ($s.user) { " as $($s.user)" })"
            $row = (Sql "SELECT coalesce(last_archived_wal, '-'), coalesce(to_char(last_archived_time, 'YYYY-MM-DD HH24:MI:SS'), 'never'), failed_count, coalesce(last_failed_time > coalesce(last_archived_time, '-infinity'), false) FROM pg_stat_archiver") -split '\|'
            Write-Host "log archived: last $($row[0]) at $($row[1]); $($row[2]) failed tries"
            if ($row[3] -eq "t") { $problems++; Write-Host "PROBLEM: archiving fails now; Postgres's log says why ($data\log). It keeps the log on this disk until it works again: the disk can fill." }
            Connect-Share $s
            $all = Bases $s.to
            $all | ForEach-Object { Write-Host "base backup $($_.Name)" }
            $last = if ($all) { [DateTime]::ParseExact($all[-1].Name, "yyyyMMddTHHmmssZ", [Globalization.CultureInfo]::InvariantCulture, "AssumeUniversal, AdjustToUniversal") }
            if (-not $last -or ([DateTime]::UtcNow - $last).TotalDays -gt 8) { $problems++; Write-Host "PROBLEM: no base backup in the last 8 days: $folder\backup.log says why" }
        } catch { $problems++; Write-Host "PROBLEM: $_" }
        exit [int]($problems -gt 0)
    }
    "Setup" {
        $To = $To.TrimEnd('\')
        if ($To -notmatch '^\\\\[^\\]+\\[^\\]+' -and -not $AllowLocal) {
            throw "$To is on this machine: a backup there is lost with it. Give another machine's share (\\nas1\ductus-backup; a mapped drive letter isn't seen by services), or say you know with -AllowLocal"
        }
        if (-not (Test-Path -LiteralPath (Join-Path $data "PG_VERSION"))) { throw "no ductus-postgres data in $data`: install it first" }
        # (A path like \backup means a different drive to this session than to the service.)
        if ($To -notmatch '^(\\\\[^\\]+\\[^\\]+|[A-Za-z]:\\.)') { throw "$To isn't a whole path: \\nas1\ductus-backup, or E:\ductus-backup with -AllowLocal" }
        if ($To -match "'") { throw "the share's path can't hold a quote" }
        New-Item -ItemType Directory -Force $folder | Out-Null
        if (-not $NoService) {
            & icacls.exe $folder /inheritance:r /grant:r "*S-1-5-32-544:(OI)(CI)F" "*S-1-5-18:(OI)(CI)F" "NT SERVICE\${Service}:(OI)(CI)RX" | Out-Null
            if ($LASTEXITCODE -ne 0) { throw "icacls $folder failed" }
        }
        $s = [ordered]@{ to = $To }
        if ($Credential) {
            Add-Type -AssemblyName System.Security
            $plain = [Text.Encoding]::UTF8.GetBytes($Credential.GetNetworkCredential().Password)
            $s.user = $Credential.UserName
            $s.secret = [Convert]::ToBase64String([Security.Cryptography.ProtectedData]::Protect($plain, $null, "LocalMachine"))
        }
        $s | ConvertTo-Json | Set-Content -LiteralPath $settingsFile -Encoding utf8
        Connect-Share ([pscustomobject]$s)
        New-Item -ItemType Directory -Force (Join-Path $To "wal"), (Join-Path $To "base") | Out-Null
        Write-Host "  $To\wal and $To\base"

        # A file of its own: the installer rewrites ductus.conf, never this one. Backslashes are
        # doubled in Postgres's settings; no byte-order mark (see setup.ps1).
        $extra = if ($NoService) { " -Root `"$Root`" -NoService" } else { "" }
        $command = "powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -File `"$PSCommandPath`" -Archive `"%p`" -Name `"%f`"$extra"
        $text = "# Written by backup.ps1 -To (removed by backup.ps1 -Off): the write-ahead log copied to $To\wal.`n" +
            "archive_mode = on`narchive_command = '$($command.Replace('\', '\\').Replace("'", "''"))'`narchive_timeout = 60`n"
        $before = if (Test-Path -LiteralPath $conf) { [IO.File]::ReadAllText($conf) }
        if ($before -ne $text) {
            [IO.File]::WriteAllText($conf, $text, [Text.UTF8Encoding]::new($false))
            Write-Host "  archiving on ($conf); restarting Postgres (the engine waits, then goes on)"
            Restart-Postgres
        }
        if ($NoService) { exit 0 }

        # Proof that the service itself can write there, before anyone relies on it.
        Sql "SELECT pg_switch_wal()" | Out-Null
        $since = Sql "SELECT now()"
        Sql "SELECT txid_current()" | Out-Null
        Sql "SELECT pg_switch_wal()" | Out-Null
        $ok = $false
        for ($i = 0; $i -lt 60 -and -not $ok; $i++) {
            Start-Sleep 1
            $ok = (Sql "SELECT coalesce(last_archived_time > '$since', false) FROM pg_stat_archiver") -eq "t"
        }
        if (-not $ok) {
            throw "the database's service can't write to $To\wal (its log in $data\log says why). In a domain, give $env:USERDOMAIN\$env:COMPUTERNAME`$ Modify on the share and the folder; else run this again with -Credential. Until then Postgres keeps its log on this disk: -Off if you stop here"
        }
        Write-Host "  the first piece of the log is archived"
        Register-Backup
        Write-Host "  scheduled: a base backup every Sunday at 02:30 (task `"$task`")"
        # Through the task, so what runs on Sunday is what's proven now.
        Start-ScheduledTask -TaskName $task
        do { Start-Sleep 2 } while ((Get-ScheduledTask -TaskName $task).State -eq "Running")
        $result = (Get-ScheduledTaskInfo -TaskName $task).LastTaskResult
        $said = Get-Content -LiteralPath (Join-Path $folder "backup.log") -Tail 1 -ErrorAction SilentlyContinue
        if ($result -ne 0) { throw "the first base backup failed ($result): $said" }
        Write-Host "  $said"
        Write-Host "backups are on. Check them with: backup.ps1 -Status"
        exit 0
    }
}

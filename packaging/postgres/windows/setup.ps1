# The ductus-postgres installer's own step (a deferred custom action, as SYSTEM, after the service
# is registered and before it starts). Run at every install, upgrade and repair; does only what
# isn't done yet:
#   1. The data folder, C:\ProgramData\Ductus Postgres\data: made by initdb on the first install
#      (UTF-8, Postgres's own builtin C.UTF-8 locale, and C for the system's, which has no
#      C.UTF-8 on Windows: no Windows locale names to get wrong), the folder locked
#      to administrators, SYSTEM and the service. Never touched again but by Postgres; never
#      removed by an uninstall.
#   2. A major version the data wasn't made with is refused (that's pg_upgrade, by a person).
#   3. conf.d\ductus.conf, rewritten each time: this machine only, a free port (5432 unless taken),
#      memory from this machine's, wal_sync_method = fsync (Postgres's Windows default doesn't
#      flush the drive's cache: doctor's DOC011).
#   4. The login: role `ductus` and database `ductus` it owns, with a generated password; the
#      engine's URL in C:\ProgramData\Ductus\ductus.env if that file has none yet, and always in
#      ductus-database-url.txt beside the data (administrators only).
# Everything it does goes to C:\ProgramData\Ductus Postgres\setup.log. Exit 1 fails the install
# (Windows Installer rolls it back) with the reason in that log and in the install log.
param(
    [Parameter(Mandatory)] [string] $Bin,
    [Parameter(Mandatory)] [string] $Root,
    [string] $Service = "ductus-postgres",
    # A test of this script as an ordinary user: no service to grant the data folder to, and the
    # folder isn't locked to administrators (that would lock the user out).
    [switch] $NoService,
    # The engine's settings file, given its database URL when it names none.
    [string] $EngineEnv = (Join-Path $env:ProgramData "Ductus\ductus.env"),
    # Percent of this machine's memory for Postgres's own cache.
    [int] $MemoryShare = 25
)
$ErrorActionPreference = "Stop"
$Bin = $Bin.TrimEnd('\')
$Root = $Root.TrimEnd('\')
$data = Join-Path $Root "data"
New-Item -ItemType Directory -Force $Root | Out-Null
$log = Join-Path $Root "setup.log"
function Say([string] $text) { "$(Get-Date -Format s) $text" | Add-Content -Encoding utf8 $log; Write-Host $text }
function Run([string] $exe, [string[]] $arguments) {
    # Native programs' stderr is text, not an error, until the exit code says so.
    $ErrorActionPreference = "Continue"
    $out = & (Join-Path $Bin $exe) @arguments 2>&1 | ForEach-Object { "$_" }
    $code = $LASTEXITCODE
    $ErrorActionPreference = "Stop"
    $out | ForEach-Object { "    $_" } | Add-Content -Encoding utf8 $log
    if ($code -ne 0) { throw "$exe exited $code (see $log)" }
    $out
}
function PgCtl([string[]] $arguments) {
    # Not through Run: the server pg_ctl starts inherits its output handles, and a pipe it holds
    # never ends, so reading pg_ctl's output waits for the server to stop. Files instead, and a
    # wait for pg_ctl alone.
    $out = Join-Path $Root "pg_ctl.out"
    $quoted = $arguments | ForEach-Object { if ($_ -match '\s') { "`"$_`"" } else { $_ } }
    $p = Start-Process -FilePath (Join-Path $Bin "pg_ctl.exe") -ArgumentList $quoted -NoNewWindow -PassThru `
        -RedirectStandardOutput $out -RedirectStandardError "$out.err"
    $null = $p.Handle # read while it runs, or ExitCode is empty after it ends (Windows PowerShell)
    $p.WaitForExit()
    Get-Content $out, "$out.err" -ErrorAction SilentlyContinue | ForEach-Object { "    $_" } | Add-Content -Encoding utf8 $log
    Remove-Item $out, "$out.err" -ErrorAction SilentlyContinue
    if ($p.ExitCode -ne 0) { throw "pg_ctl $($arguments[0]) exited $($p.ExitCode) (see $log)" }
}
function NewSecret { -join ((1..32) | ForEach-Object { "abcdefghijkmnopqrstuvwxyzABCDEFGHJKLMNPQRSTUVWXYZ23456789"[(Get-Random -Maximum 57)] }) }
function Lock([string] $path) {
    # Administrators and SYSTEM only: the passwords are in here.
    & icacls.exe $path /inheritance:r /grant:r "*S-1-5-32-544:(OI)(CI)F" "*S-1-5-18:(OI)(CI)F" | Out-Null
    if ($LASTEXITCODE -ne 0) { throw "icacls $path failed" }
}

try {
    $binMajor = [int]((Run "postgres.exe" @("--version")) -replace '^.* (\d+)\.\d+.*$', '$1')
    Say "== ductus-postgres: PostgreSQL $binMajor from $Bin, data in $data"

    # 1. The data folder.
    if (-not (Test-Path (Join-Path $data "PG_VERSION"))) {
        if (-not $NoService) { Lock $Root }
        New-Item -ItemType Directory -Force $data | Out-Null
        if (-not $NoService) {
            & icacls.exe $data /grant "NT SERVICE\${Service}:(OI)(CI)F" | Out-Null
            if ($LASTEXITCODE -ne 0) { throw "icacls $data failed (is the service NT SERVICE\$Service registered?)" }
        }
        $pwfile = Join-Path $Root "postgres-password.txt"
        NewSecret | Set-Content -NoNewline -Encoding ascii $pwfile
        Say "initdb: a new database cluster (superuser postgres, its password in $pwfile)"
        # initdb drops administrator rights itself (a restricted token), as Postgres requires.
        Run "initdb.exe" @("-D", $data, "-U", "postgres", "--pwfile=$pwfile", "-E", "UTF8",
            "--locale-provider=builtin", "--builtin-locale=C.UTF-8", "--locale=C", "--auth=scram-sha-256") | Out-Null
    } else {
        Say "the data folder exists (kept as it is)"
    }

    # 2. The data's major version is the program's.
    $dataMajor = [int](Get-Content (Join-Path $data "PG_VERSION") -Raw).Trim()
    if ($dataMajor -ne $binMajor) {
        throw "the data in $data is PostgreSQL $dataMajor's and this installer is PostgreSQL $binMajor's: a major version needs pg_upgrade (docs: install/postgres-with-ductus.md, 'A new major version'). Install ductus-postgres $dataMajor.x again to keep running."
    }

    # 3. Settings: our file, read last (include_dir at the end of postgresql.conf).
    $conf = Join-Path $data "postgresql.conf"
    if (-not (Select-String -Quiet -Pattern "^include_dir = 'conf.d'" $conf)) {
        Add-Content -Encoding utf8 $conf "`n# Added by the ductus-postgres installer: the files in conf.d (ductus.conf, yours).`ninclude_dir = 'conf.d'"
        Say "postgresql.conf reads conf.d"
    }
    New-Item -ItemType Directory -Force (Join-Path $data "conf.d") | Out-Null
    $ours = Join-Path $data "conf.d\ductus.conf"
    $port = 5432
    if (Test-Path $ours) {
        $kept = Select-String -Pattern '^port = (\d+)' $ours | Select-Object -First 1
        if ($kept) { $port = [int]$kept.Matches[0].Groups[1].Value }
    } else {
        # A port another Postgres (or anything) holds is skipped: the first free one from 5432.
        while (Get-NetTCPConnection -State Listen -LocalPort $port -ErrorAction SilentlyContinue) { $port++ }
    }
    $memoryMb = [int]((Get-CimInstance Win32_ComputerSystem).TotalPhysicalMemory / 1MB)
    $shared = [int]($memoryMb * $MemoryShare / 100)
    $settings = @"
# Written by the ductus-postgres installer: each install, upgrade or repair rewrites this file.
# Your own changes go in a file of your own in this folder, read after this one by name
# (zz-local.conf). What each line is for: docs/install/postgres-with-ductus.md.

# This machine only, on the port chosen at the first install (kept since).
listen_addresses = 'localhost'
port = $port
# Postgres's own cache: $MemoryShare% of this machine's $memoryMb MB. The planner's guess of what is
# cached: half of it.
shared_buffers = ${shared}MB
effective_cache_size = $([int]($memoryMb / 2))MB
# SSD, NVMe or a cloud disk.
random_page_cost = 1.1
# Postgres's Windows default, open_datasync, doesn't make the drive flush its own cache: a commit
# (a strict ACK) could come before the message is on the disk. fsync does (doctor's DOC011).
wal_sync_method = fsync
synchronous_commit = on
# Its log in data\log, a file a day, a week kept.
logging_collector = on
log_filename = 'postgresql-%a.log'
log_truncate_on_rotation = on
log_rotation_age = 1d
"@
    # Without a byte-order mark (Windows PowerShell's `-Encoding utf8` writes one): Postgres reads
    # it as part of the first line, a syntax error, and doesn't start.
    [IO.File]::WriteAllText($ours, ($settings -replace "`r`n", "`n") + "`n", [Text.UTF8Encoding]::new($false))
    Say "conf.d\ductus.conf: port $port, shared_buffers ${shared}MB, wal_sync_method fsync"

    # 4. The login, with Postgres started for a moment (pg_ctl too drops administrator rights).
    $env:PGPASSWORD = (Get-Content (Join-Path $Root "postgres-password.txt") -Raw).Trim()
    $env:PGUSER = "postgres"
    PgCtl @("start", "-D", $data, "-w", "-t", "120", "-l", (Join-Path $Root "setup-postgres.log"))
    try {
        $psql = @("-X", "-q", "-h", "localhost", "-p", "$port", "-d", "postgres", "-v", "ON_ERROR_STOP=1", "-Atc")
        $urlFile = Join-Path $Root "ductus-database-url.txt"
        if ((Run "psql.exe" ($psql + "SELECT count(*) FROM pg_roles WHERE rolname = 'ductus'")) -eq "0") {
            $pw = NewSecret
            Run "psql.exe" ($psql + "CREATE ROLE ductus LOGIN PASSWORD '$pw'") | Out-Null
            "postgres://ductus:$pw@localhost:$port/ductus" | Set-Content -NoNewline -Encoding ascii $urlFile
            Say "role ductus (its URL in $urlFile)"
        } else {
            Say "role ductus exists"
        }
        if ((Run "psql.exe" ($psql + "SELECT count(*) FROM pg_database WHERE datname = 'ductus'")) -eq "0") {
            Run "psql.exe" ($psql + "CREATE DATABASE ductus OWNER ductus") | Out-Null
            Say "database ductus, owned by ductus"
        }
    } finally {
        PgCtl @("stop", "-D", $data, "-m", "fast", "-w")
    }

    # The engine's settings: its URL, unless it names a database already.
    $envFile = $EngineEnv
    if ((Test-Path $envFile) -and (Test-Path $urlFile) -and -not (Select-String -Quiet -Pattern '^\s*DUCTUS_DATABASE_URL\s*=' $envFile)) {
        Add-Content -Encoding utf8 $envFile "`n# Added by the ductus-postgres installer: its database on this machine.`nDUCTUS_DATABASE_URL=$((Get-Content $urlFile -Raw).Trim())"
        Say "the engine's database in $envFile"
    }
    # Backups set up before (backup.ps1 -To): their scheduled task, which an uninstall removed.
    if (-not $NoService -and (Test-Path (Join-Path $Root "backup\backup.json"))) {
        & (Join-Path $PSScriptRoot "backup.ps1") -Register -Root $Root -Bin $Bin
        Say "the weekly base backup is scheduled"
    }
    Say "done: the $Service service starts it"
    exit 0
} catch {
    Say "FAILED: $_"
    exit 1
}

# The ductus-postgres installer, end to end (elevated; CI's windows job):
#   install (silent) -> the service runs as NT SERVICE\ductus-postgres -> the engine's doctor logs
#   in with the URL it wrote: the version and its support's end, wal_sync_method fsync (no DOC011)
#   -> backups to a share, as an account of the share's (backup.ps1): archiving proven, a base
#   backup by the scheduled task, a restore into a scratch folder has every row
#   -> a stored row survives an upgrade to a newer build (the data kept, the login the same)
#   -> uninstall: the service and the program gone, the data kept -> install again: the same data
#   and login -> uninstall, data removed (by this demo; an uninstall never does).
#
#   .\scripts\demo-windows-postgres.ps1 -Msi A.msi -UpgradeMsi B.msi -Ductus target\release\ductus.exe
#
# Ends with PASS, or FAIL and what failed. On a developer's machine: it removes an existing
# C:\ProgramData\Ductus Postgres only if this demo made it (it refuses to start otherwise).
param(
    [Parameter(Mandatory)] [string] $Msi,
    [Parameter(Mandatory)] [string] $UpgradeMsi,
    [Parameter(Mandatory)] [string] $Ductus,
    [string] $LogDir = (Join-Path $env:TEMP "ductus-postgres-demo")
)
$ErrorActionPreference = "Stop"
$root = Join-Path $env:ProgramData "Ductus Postgres"
if (Test-Path $root) { throw "$root exists: this demo installs a fresh one (uninstall ductus-postgres and remove it first)" }
New-Item -ItemType Directory -Force $LogDir | Out-Null
$Ductus = (Resolve-Path $Ductus).Path
$fail = @()
function Check([string] $name, [bool] $ok) { if (-not $ok) { $script:fail += $name; Write-Host "   FAILED: $name" } }
function Msiexec([string] $what, [string[]] $arguments) {
    $log = Join-Path $LogDir "$what.log"
    $p = Start-Process msiexec.exe -ArgumentList ($arguments + @("/qn", "/l*v", "`"$log`"")) -Wait -PassThru
    Write-Host "   msiexec $what`: exit $($p.ExitCode)"
    if ($p.ExitCode -ne 0) { Get-Content $log -Tail 40; Get-Content (Join-Path $root "setup.log") -ErrorAction SilentlyContinue }
    $p.ExitCode
}
function Url { (Get-Content (Join-Path $root "ductus-database-url.txt") -Raw).Trim() }
function Psql([string] $sql) {
    $bin = Join-Path $env:ProgramFiles "Ductus Postgres\bin\psql.exe"
    $out = & $bin -X -Atc $sql (Url) 2>&1 | ForEach-Object { "$_" }
    ($out -join "`n").Trim()
}
function Doctor {
    $env:DUCTUS_DATABASE_URL = Url
    $out = & $Ductus doctor --root (Resolve-Path examples/adt-relay) 2>&1 | ForEach-Object { "$_" }
    Remove-Item env:DUCTUS_DATABASE_URL
    $out
}

Write-Host "== install"
Check "install" ((Msiexec "install" @("/i", "`"$((Resolve-Path $Msi).Path)`"")) -eq 0)
$svc = Get-CimInstance Win32_Service -Filter "Name='ductus-postgres'"
Write-Host "   service: $($svc.State), $($svc.StartMode), as $($svc.StartName)"
Check "service-running" ($svc.State -eq "Running")
Check "service-account" ($svc.StartName -eq "NT SERVICE\ductus-postgres")
Check "service-auto" ($svc.StartMode -eq "Auto")
Get-Content (Join-Path $root "setup.log") | ForEach-Object { "   | $_" }

Write-Host "== the engine's doctor, with the URL the installer wrote"
$doctor = Doctor
$doctor | Where-Object { $_ -match '^\s*(login|commits|settings)\b|DOC0' } | ForEach-Object { "   | $_" }
Check "doctor-version" (($doctor -match 'settings +Postgres 18\.\d+ \(supported until 2030-11-14\)').Count -gt 0)
Check "doctor-fsync" (($doctor -match 'wal_sync_method fsync').Count -gt 0 -and ($doctor -match 'DOC011').Count -eq 0)
Check "doctor-login" (($doctor -match '^\s*.\s*login').Count -gt 0)
Psql "CREATE TABLE IF NOT EXISTS demo_kept (note text); INSERT INTO demo_kept VALUES ('before the upgrade')" | Out-Null
$port = (Url) -replace '^.*:(\d+)/ductus$', '$1'
Write-Host "   listening on 127.0.0.1:$port; a row stored"

Write-Host "== backups to a share, with an account of its own (what a NAS without a domain needs)"
$backupPs1 = Join-Path $env:ProgramFiles "Ductus Postgres\backup.ps1"
$shareDir = Join-Path $env:SystemDrive "ductus-demo-share"
$shareUser = "ductusbackup"
$sharePw = "Dx9!" + [guid]::NewGuid().ToString("N").Substring(0, 20)
function Backup([string[]] $arguments) {
    $ErrorActionPreference = "Continue"
    $out = & powershell.exe -NoProfile -ExecutionPolicy Bypass -File $backupPs1 @arguments 2>&1 | ForEach-Object { "$_" }
    $script:backupExit = $LASTEXITCODE
    $out | ForEach-Object { Write-Host "   | $_" }
}
New-LocalUser $shareUser -Password (ConvertTo-SecureString $sharePw -AsPlainText -Force) | Out-Null
New-Item -ItemType Directory -Force $shareDir | Out-Null
& icacls.exe $shareDir /grant "${shareUser}:(OI)(CI)M" | Out-Null
New-SmbShare -Name ductus-demo -Path $shareDir -ChangeAccess $shareUser | Out-Null
$share = "\\localhost\ductus-demo"
# (A credential can't be given on -File's command line: the setup runs in this session.)
$setup = & powershell.exe -NoProfile -ExecutionPolicy Bypass -Command "& '$backupPs1' -To '$share' -Credential ([pscredential]::new('$env:COMPUTERNAME\$shareUser', (ConvertTo-SecureString '$sharePw' -AsPlainText -Force))); exit `$LASTEXITCODE" 2>&1 | ForEach-Object { "$_" }
$setupExit = $LASTEXITCODE
$setup | ForEach-Object { Write-Host "   | $_" }
Check "backup-setup" ($setupExit -eq 0)
if ($setupExit -ne 0) { Get-ChildItem (Join-Path $root "data\log") | Get-Content -Tail 30 }
Check "backup-no-plain-password" (-not (Select-String -Quiet -SimpleMatch $sharePw (Join-Path $root "backup\backup.json")))
Backup @("-Status")
Check "backup-status" ($backupExit -eq 0)
Psql "INSERT INTO demo_kept VALUES ('after the base backup')" | Out-Null
$super = (Get-Content (Join-Path $root "postgres-password.txt") -Raw).Trim()
$pgBin = Join-Path $env:ProgramFiles "Ductus Postgres\bin"
$env:PGPASSWORD = $super
function Super([string] $sql, [int] $at = $port) { & "$pgBin\psql.exe" -X -Atc $sql -h localhost -p $at -U postgres ductus }
$piece = Super "SELECT pg_walfile_name(pg_switch_wal())"
for ($i = 0; $i -lt 60; $i++) { if ((Super "SELECT last_archived_wal >= '$piece' FROM pg_stat_archiver") -eq "t") { break }; Start-Sleep 1 }
# The documented restore (docs/install/postgres-with-ductus.md), into a scratch folder.
$restored = Join-Path $env:TEMP "ductus-pg-restored"
Remove-Item -Recurse -Force $restored -ErrorAction SilentlyContinue
New-Item -ItemType Directory $restored | Out-Null
$base = Get-ChildItem "$shareDir\base" -Directory | Sort-Object Name | Select-Object -Last 1
& "$env:SystemRoot\System32\tar.exe" -xzf "$($base.FullName)\base.tar.gz" -C $restored
$command = 'move /y "restore-ahead\%f" "%p" >nul 2>&1 || powershell.exe -NoProfile -ExecutionPolicy Bypass -File "' + $backupPs1 + '" -Restore "%p" -Name "%f"'
Add-Content -Encoding ascii "$restored\postgresql.auto.conf" "restore_command = '$($command.Replace('\', '\\'))'"
New-Item "$restored\recovery.signal" | Out-Null
$ctl = Start-Process "$pgBin\pg_ctl.exe" -NoNewWindow -PassThru -ArgumentList @("start", "-D", "`"$restored`"", "-w", "-t", "120", "-l", "`"$LogDir\restored.log`"", "-o", "`"-p 5599 -c archive_mode=off`"") -RedirectStandardOutput "$LogDir\restore-ctl.log" -RedirectStandardError "$LogDir\restore-ctl.err"
$null = $ctl.Handle
$ctl.WaitForExit()
for ($i = 0; $i -lt 60 -and $ctl.ExitCode -eq 0; $i++) { if ((Super "SELECT pg_is_in_recovery()" 5599) -eq "f") { break }; Start-Sleep 1 }
$rows = if ($ctl.ExitCode -eq 0) { Super "SELECT count(*) FROM demo_kept" 5599 }
Write-Host "   restored rows: $rows (live: $(Super 'SELECT count(*) FROM demo_kept'))"
Check "backup-restore" ($rows -eq "2")
if ($rows -ne "2") { Get-Content "$LogDir\restored.log", "$LogDir\restore-ctl.err" -ErrorAction SilentlyContinue; Get-ChildItem "$restored\log" -ErrorAction SilentlyContinue | Get-Content -Tail 30 }
if ($ctl.ExitCode -eq 0) { Start-Process "$pgBin\pg_ctl.exe" -NoNewWindow -Wait -ArgumentList @("stop", "-D", "`"$restored`"", "-m", "fast", "-w") }
Psql "DELETE FROM demo_kept WHERE note <> 'before the upgrade'" | Out-Null
Remove-Item env:PGPASSWORD

Write-Host "== upgrade to a newer build: the data and the login kept"
Check "upgrade" ((Msiexec "upgrade" @("/i", "`"$((Resolve-Path $UpgradeMsi).Path)`"")) -eq 0)
Check "upgrade-running" ((Get-Service ductus-postgres).Status -eq "Running")
Check "upgrade-kept-data" ((Psql "SELECT note FROM demo_kept") -eq "before the upgrade")
Check "upgrade-kept-backups" ($null -ne (Get-ScheduledTask "Ductus Postgres backup" -ErrorAction SilentlyContinue))
Check "upgrade-kept-port" (((Url) -replace '^.*:(\d+)/ductus$', '$1') -eq $port)
Check "upgrade-log" ((Select-String -Quiet "the data folder exists" (Join-Path $root "setup.log")))
$version = (Get-ItemProperty HKLM:\Software\Microsoft\Windows\CurrentVersion\Uninstall\* | Where-Object DisplayName -eq "Ductus Postgres").DisplayVersion
Write-Host "   installed: Ductus Postgres $version; the row: $(Psql 'SELECT note FROM demo_kept')"

Write-Host "== uninstall: the program and the service gone, the data kept"
$product = (Get-ItemProperty HKLM:\Software\Microsoft\Windows\CurrentVersion\Uninstall\* | Where-Object DisplayName -eq "Ductus Postgres").PSChildName
Check "uninstall" ((Msiexec "uninstall" @("/x", $product)) -eq 0)
Check "uninstall-service" ($null -eq (Get-Service ductus-postgres -ErrorAction SilentlyContinue))
Check "uninstall-program" (-not (Test-Path (Join-Path $env:ProgramFiles "Ductus Postgres\bin\postgres.exe")))
Check "uninstall-backup-task" ($null -eq (Get-ScheduledTask "Ductus Postgres backup" -ErrorAction SilentlyContinue))
Check "uninstall-kept-data" (Test-Path (Join-Path $root "data\PG_VERSION"))

Write-Host "== install again: the same data and login"
Check "reinstall" ((Msiexec "reinstall" @("/i", "`"$((Resolve-Path $UpgradeMsi).Path)`"")) -eq 0)
Check "reinstall-kept-data" ((Psql "SELECT note FROM demo_kept") -eq "before the upgrade")

Check "reinstall-backup-task" ($null -ne (Get-ScheduledTask "Ductus Postgres backup" -ErrorAction SilentlyContinue))
Backup @("-Off")
Check "backup-off" ($backupExit -eq 0 -and $null -eq (Get-ScheduledTask "Ductus Postgres backup" -ErrorAction SilentlyContinue))

Write-Host "== clean up"
Remove-SmbShare -Name ductus-demo -Force
Remove-LocalUser $shareUser
Remove-Item -Recurse -Force $shareDir, $restored -ErrorAction SilentlyContinue
$product = (Get-ItemProperty HKLM:\Software\Microsoft\Windows\CurrentVersion\Uninstall\* | Where-Object DisplayName -eq "Ductus Postgres").PSChildName
Msiexec "cleanup" @("/x", $product) | Out-Null
Remove-Item -Recurse -Force $root

if ($fail.Count -gt 0) { Write-Host "FAIL: $($fail -join ' ')"; exit 1 }
Write-Host "PASS"

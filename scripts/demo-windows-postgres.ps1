# The ductus-postgres installer, end to end (elevated; CI's windows job):
#   install (silent) -> the service runs as NT SERVICE\ductus-postgres -> the engine's doctor logs
#   in with the URL it wrote: the version and its support's end, wal_sync_method fsync (no DOC011)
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

Write-Host "== upgrade to a newer build: the data and the login kept"
Check "upgrade" ((Msiexec "upgrade" @("/i", "`"$((Resolve-Path $UpgradeMsi).Path)`"")) -eq 0)
Check "upgrade-running" ((Get-Service ductus-postgres).Status -eq "Running")
Check "upgrade-kept-data" ((Psql "SELECT note FROM demo_kept") -eq "before the upgrade")
Check "upgrade-kept-port" (((Url) -replace '^.*:(\d+)/ductus$', '$1') -eq $port)
Check "upgrade-log" ((Select-String -Quiet "the data folder exists" (Join-Path $root "setup.log")))
$version = (Get-ItemProperty HKLM:\Software\Microsoft\Windows\CurrentVersion\Uninstall\* | Where-Object DisplayName -eq "Ductus Postgres").DisplayVersion
Write-Host "   installed: Ductus Postgres $version; the row: $(Psql 'SELECT note FROM demo_kept')"

Write-Host "== uninstall: the program and the service gone, the data kept"
$product = (Get-ItemProperty HKLM:\Software\Microsoft\Windows\CurrentVersion\Uninstall\* | Where-Object DisplayName -eq "Ductus Postgres").PSChildName
Check "uninstall" ((Msiexec "uninstall" @("/x", $product)) -eq 0)
Check "uninstall-service" ($null -eq (Get-Service ductus-postgres -ErrorAction SilentlyContinue))
Check "uninstall-program" (-not (Test-Path (Join-Path $env:ProgramFiles "Ductus Postgres\bin\postgres.exe")))
Check "uninstall-kept-data" (Test-Path (Join-Path $root "data\PG_VERSION"))

Write-Host "== install again: the same data and login"
Check "reinstall" ((Msiexec "reinstall" @("/i", "`"$((Resolve-Path $UpgradeMsi).Path)`"")) -eq 0)
Check "reinstall-kept-data" ((Psql "SELECT note FROM demo_kept") -eq "before the upgrade")

Write-Host "== clean up"
$product = (Get-ItemProperty HKLM:\Software\Microsoft\Windows\CurrentVersion\Uninstall\* | Where-Object DisplayName -eq "Ductus Postgres").PSChildName
Msiexec "cleanup" @("/x", $product) | Out-Null
Remove-Item -Recurse -Force $root

if ($fail.Count -gt 0) { Write-Host "FAIL: $($fail -join ' ')"; exit 1 }
Write-Host "PASS"

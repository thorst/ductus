# Builds the ductus-postgres installer from EDB's Windows binaries.
#
#   bash scripts/dev/pg-windows.sh $env:TEMP\pg        (Git Bash: bin, lib, share, licenses)
#   .\packaging\postgres\windows\build.ps1 -Postgres $env:TEMP\pg -Version 18.7.1
#
# -Version is <postgres major>.<postgres minor>.<our build>: it must match the binaries' own
# version (a check below), and our build goes up when only our setup changes. Needs WiX v5 and
# its Util extension, as the engine's installer (packaging/windows/build.ps1).
param(
    [Parameter(Mandatory)] [string] $Postgres,
    [Parameter(Mandatory)] [string] $Version,
    [string] $Out = "dist"
)
$ErrorActionPreference = "Stop"
$here = Split-Path -Parent $MyInvocation.MyCommand.Path
if ($Version -notmatch '^(\d+)\.(\d+)\.(\d+)$') { throw "Version is <postgres major>.<minor>.<our build>, like 18.7.1; got '$Version'" }
$said = & (Join-Path $Postgres "bin\postgres.exe") --version
if ($said -notmatch " $($Matches[1])\.$($Matches[2])$") { throw "the binaries say '$said', not PostgreSQL $($Matches[1]).$($Matches[2])" }
New-Item -ItemType Directory -Force $Out | Out-Null
$msi = Join-Path $Out "ductus-postgres-$Version-x64.msi"
wix build -arch x64 -ext WixToolset.Util.wixext -d "Version=$Version" -bindpath "Postgres=$(Resolve-Path $Postgres)" `
    -b $here -o $msi (Join-Path $here "ductus-postgres.wxs")
if ($LASTEXITCODE -ne 0) { throw "wix build failed" }
Write-Host "built $msi ($said; $([int]((Get-Item $msi).Length / 1MB)) MB)"

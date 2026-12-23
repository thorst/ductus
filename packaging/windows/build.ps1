# Builds the installer: ductus.msi from a release ductus.exe, ductus-service.exe and TypeScript's
# compiler.
#
#   .\packaging\windows\build.ps1 -Binary E:\target-win\release\ductus.exe -TypeScript $ts -Version 0.5.0-dev.20261012
#
# -TypeScript is the folder `bash scripts/dev/tsc.sh win32-x64 DIR` fills (tsc.exe and its
# lib.*.d.ts): installed as C:\Program Files\Ductus\typescript, where ductus.exe looks for it.
# ductus-service.exe (the service's launcher) is taken from beside -Binary: build both, with
# cargo build --release -p ductus -p ductus-service.
# -OfficialLicense: the official build's license (ductus-enterprise's LICENSE), installed beside
# ductus.exe as LICENSE-OFFICIAL, next to the core's LICENSE (ci.yml's `windows` job, on a release
# with the official workspace).
# Needs WiX v5 (dotnet tool install --global wix --version 5.0.2) and its Util extension
# (wix extension add --global WixToolset.Util.wixext/5.0.2).
param(
    [Parameter(Mandatory)] [string] $Binary,
    [Parameter(Mandatory)] [string] $TypeScript,
    # Semver, as in the Linux packages. A development suffix is dropped: MSI versions are three
    # numbers, and builds of one version replace each other.
    [Parameter(Mandatory)] [string] $Version,
    [string] $Out = "dist",
    [string] $OfficialLicense = ""
)
$ErrorActionPreference = "Stop"
$here = Split-Path -Parent $MyInvocation.MyCommand.Path
if ($Version -notmatch '^(\d+\.\d+\.\d+)') { throw "Version must start with major.minor.patch, got '$Version'" }
$msiVersion = $Matches[1]
if (-not (Test-Path (Join-Path $TypeScript "tsc.exe"))) { throw "no tsc.exe in $TypeScript (bash scripts/dev/tsc.sh win32-x64 DIR)" }
$service = Join-Path (Split-Path -Parent (Resolve-Path $Binary)) "ductus-service.exe"
if (-not (Test-Path $service)) { throw "no ductus-service.exe beside $Binary (cargo build --release -p ductus-service)" }
# The launcher's own version: an upgrade stops the service only when this one changed.
$launcherVersion = (Get-Item $service).VersionInfo.FileVersion
if ($launcherVersion -notmatch '^\d+\.\d+\.\d+$') { throw "$service has no version ('$launcherVersion')" }
# The service's engine goes in a folder of its own for each build, two builds of one version too.
$engineFolder = "$Version-" + (Get-FileHash -Algorithm SHA256 $Binary).Hash.Substring(0, 8).ToLower()
New-Item -ItemType Directory -Force $Out | Out-Null
$msi = Join-Path $Out "ductus-$Version-x64.msi"
$licenses = @("-d", "License=$(Resolve-Path (Join-Path $here "..\..\LICENSE"))")
if ($OfficialLicense) { $licenses += @("-d", "OfficialLicense=$(Resolve-Path $OfficialLicense)") }
wix build -arch x64 -ext WixToolset.Util.wixext -d "Version=$msiVersion" -d "Binary=$(Resolve-Path $Binary)" `
    -d "Service=$(Resolve-Path $service)" -d "LauncherVersion=$launcherVersion" -d "EngineFolder=$engineFolder" @licenses `
    -bindpath "TypeScript=$(Resolve-Path $TypeScript)" -b $here -o $msi (Join-Path $here "ductus.wxs")
if ($LASTEXITCODE -ne 0) { throw "wix build failed" }
$edition = if ($OfficialLicense) { "official" } else { "community" }
Write-Host "built $msi (ProductVersion $msiVersion, engine $engineFolder, launcher $launcherVersion, the $edition edition's licenses)"

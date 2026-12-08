# Windows against Linux on one machine, measured (0.8.5): `ductus bench` run natively on Windows
# against a Postgres of its own on Windows, to put beside the same bench in WSL (Linux) on the same
# hardware, for operate/sizing.md ("not faster unless measured").
#
#   powershell -File scripts\bench-pgwindows.ps1 -Ductus E:\target-win\release\ductus.exe -Work E:\ductus-pgwindows
#   ... -WalSyncMethod fsync      # commits flushed past the drive's cache, as Linux's are
#
# The Postgres is the one `ductus dev` downloads (its cached binaries, %LOCALAPPDATA%\ductus\postgres\<version>),
# started here with its own initdb and with fsync on (`ductus dev` runs it with fsync off, which a
# bench mustn't). Put -Work on the same disk as the Linux side's data to compare the systems, not
# the disks. Writes <Work>\results\windows.json (the bench's --json); compare it with a Linux run's:
#   ductus bench compare linux.json windows.json
# Not a pass/fail demo. The cluster is stopped at the end.
param(
    [Parameter(Mandatory)] [string] $Ductus,
    [string] $Work = "$env:LOCALAPPDATA\ductus-pgwindows",
    [int] $Port = 55480,
    [string] $PgVersion = "",
    [string] $BenchArgs = "",
    # Postgres's `wal_sync_method`; empty: its default on Windows, `open_datasync`, which doesn't
    # flush a drive's own write cache (Postgres's docs: "WAL reliability"). `fsync` (FlushFileBuffers)
    # does, so a commit is on the disk as on Linux (`ductus dev`'s Postgres build has no
    # `fsync_writethrough`). The run's JSON is named after it.
    [string] $WalSyncMethod = ""
)
$ErrorActionPreference = "Stop"
$cache = Join-Path $env:LOCALAPPDATA "ductus\postgres"
if (-not $PgVersion) {
    $PgVersion = (Get-ChildItem $cache -Directory | Sort-Object { [version]$_.Name } | Select-Object -Last 1).Name
}
$bin = Join-Path $cache "$PgVersion\bin"
if (-not (Test-Path (Join-Path $bin "initdb.exe"))) { throw "no Postgres binaries in ${bin}: run ``ductus dev --database-only`` once to download them" }
if (-not (Test-Path $Ductus)) { throw "no ductus at $Ductus" }

$data = Join-Path $Work "data"
$results = Join-Path $Work "results"
New-Item -ItemType Directory -Force $Work, $results | Out-Null

# A native program, its output and errors in files (Windows PowerShell would turn its stderr into
# errors), waited for; its exit code. Not `-Wait`: that waits for every process it started too,
# and `pg_ctl start` leaves the server running.
function Invoke-Logged([string] $exe, [string[]] $arguments, [string] $name) {
    $p = Start-Process -FilePath $exe -ArgumentList $arguments -NoNewWindow -PassThru `
        -RedirectStandardOutput (Join-Path $Work "$name.out") -RedirectStandardError (Join-Path $Work "$name.err")
    $null = $p.Handle # read now, or ExitCode comes back empty once it has exited
    $p.WaitForExit()
    return $p.ExitCode
}

if (Test-Path (Join-Path $data "postmaster.pid")) { Invoke-Logged "$bin\pg_ctl.exe" @("-D", "`"$data`"", "-m", "fast", "-w", "stop") "stop-old" | Out-Null }
if (Test-Path $data) { Remove-Item -Recurse -Force $data }
$pw = Join-Path $Work "password"
Set-Content -Path $pw -Value "ductus" -Encoding ascii
if ((Invoke-Logged "$bin\initdb.exe" @("-D", "`"$data`"", "-U", "ductus", "--pwfile=`"$pw`"", "--auth=scram-sha-256", "-E", "UTF8", "--no-instructions") "initdb") -ne 0) {
    throw "initdb failed: see $Work\initdb.err"
}
Add-Content -Path (Join-Path $data "postgresql.conf") -Encoding ascii -Value @"
listen_addresses = '127.0.0.1'
port = $Port
fsync = on
"@
if ($WalSyncMethod) { Add-Content -Path (Join-Path $data "postgresql.conf") -Encoding ascii -Value "wal_sync_method = $WalSyncMethod" }
if ((Invoke-Logged "$bin\pg_ctl.exe" @("-D", "`"$data`"", "-l", "`"$Work\postgres.log`"", "-w", "-t", "60", "start") "start") -ne 0) {
    throw "Postgres didn't start: see $Work\postgres.log"
}
try {
    # initdb's own `postgres` database: the cache has no psql to make another, and the bench works
    # in a schema of its own anyway.
    $env:DUCTUS_DATABASE_URL = "postgres://ductus:ductus@127.0.0.1:$Port/postgres"
    $benchArgs = @("bench", "--json") + ($BenchArgs -split ' ' | Where-Object { $_ })
    $code = Invoke-Logged $Ductus $benchArgs "bench"
    $name = if ($WalSyncMethod) { "windows-$WalSyncMethod" } else { "windows" }
    $json = Join-Path $results "$name.json"
    Copy-Item (Join-Path $Work "bench.out") $json -Force
    Copy-Item (Join-Path $Work "bench.err") (Join-Path $results "$name.log") -Force
    Write-Output "bench exit $code; results in $json"
} finally {
    Invoke-Logged "$bin\pg_ctl.exe" @("-D", "`"$data`"", "-m", "fast", "-w", "stop") "stop" | Out-Null
}

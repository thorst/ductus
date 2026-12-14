# The soak's senders and receiver on a Windows machine, as a program of their own in the background
# (scripts/soak/README.md):
#
#   .\scripts\soak\sender.ps1 allow  -Engine 10.0.0.20          once: let the engine's server in (asks for administrator)
#   .\scripts\soak\sender.ps1 start  -Engine 10.0.0.20 -Dir E:\soak\run1 -For 24h [-Load '--feeds','200']
#   .\scripts\soak\sender.ps1 status -Dir E:\soak\run1
#   .\scripts\soak\sender.ps1 stop   -Dir E:\soak\run1
#
# `start` again, with the same options, goes on with the run in -Dir: after a reboot, say. Build
# the program first: cargo build --release -p ductus-mllp --example soak
param(
    [Parameter(Mandatory, Position = 0)] [ValidateSet("allow", "start", "status", "stop")] [string] $Do,
    [string] $Engine,
    [string] $Dir,
    [string] $For = "24h",
    [string[]] $Load = @(),
    # The receiver's first port (it has three); with another, pass --receive-port in -Load too.
    [int] $Port = 30000,
    [string] $Program = (Join-Path $(if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { "target" }) "release\examples\soak.exe")
)
$ErrorActionPreference = "Stop"

function Need([string] $name, [string] $value) { if (-not $value) { throw "-$name is needed for '$Do'" } }

# The run's own process: the program, with this folder on its command line.
function Find-Run {
    Get-CimInstance Win32_Process -Filter "Name = 'soak.exe'" |
        Where-Object { $_.CommandLine -like "* run *`"$Dir`"*" }
}

switch ($Do) {
    "allow" {
        Need Engine $Engine
        # Only the engine's server, only these ports. Before the first start: otherwise Windows asks
        # about the program, and an answer of "no" there blocks it whatever this rule says.
        $ports = "$Port-$($Port + 2)"
        $rule = "New-NetFirewallRule -DisplayName 'Ductus soak receiver' -Direction Inbound -Action Allow -Protocol TCP -LocalPort $ports -RemoteAddress $Engine -Profile Any"
        Start-Process powershell -Verb RunAs -Wait -ArgumentList "-NoProfile", "-Command", "`"Remove-NetFirewallRule -DisplayName 'Ductus soak receiver' -ErrorAction SilentlyContinue; $rule`""
        Get-NetFirewallRule -DisplayName "Ductus soak receiver" | Format-Table DisplayName, Enabled, Action
    }
    "start" {
        Need Engine $Engine; Need Dir $Dir
        if (Find-Run) { throw "the run in $Dir is going on already" }
        $exe = (Resolve-Path $Program).Path
        New-Item -ItemType Directory -Force $Dir | Out-Null
        # A copy of its own: a new build then doesn't fail on a program in use, nor change the run.
        $copy = Join-Path $Dir "soak.exe"
        if (-not (Test-Path $copy)) { Copy-Item $exe $copy }
        $log = Join-Path $Dir "run.log"
        $options = (@("--engine", $Engine, "--for", $For) + $Load) -join " "
        # Through WMI, so it belongs to no window, session or tool that could take it along.
        $line = "cmd /c `"`"$copy`" run --dir `"$Dir`" $options >>`"$log`" 2>&1`""
        $made = Invoke-CimMethod Win32_Process -MethodName Create -Arguments @{ CommandLine = $line; CurrentDirectory = $Dir }
        if ($made.ReturnValue -ne 0) { throw "couldn't start it (Win32_Process.Create: $($made.ReturnValue))" }
        Start-Sleep -Seconds 3
        if (-not (Find-Run)) { Get-Content $log -Tail 5; throw "it ended at once" }
        Get-Content $log -Tail 3
    }
    "status" {
        Need Dir $Dir
        if (Find-Run) { "running" } else { "not running" }
        Get-Content (Join-Path $Dir "run.log") -Tail 5
    }
    "stop" {
        Need Dir $Dir
        # Nothing is lost by it: what's in the journal is written before it's answered.
        Find-Run | ForEach-Object { Stop-Process -Id $_.ProcessId -Force }
    }
}

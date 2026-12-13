# OpenSSH for Windows as an SFTP server for `files::tests::works_with_other_servers`, natively on
# Windows: the portable build, run as you, on 127.0.0.1 only, nothing installed. (The Docker ones:
# scripts/dev/sftp-servers.sh.)
#   .\scripts\dev\sftp-windows.ps1 -Dir E:\ductus-sftp         # get it (once) and start it; then
#       $env:DUCTUS_TEST_SFTP = 'E:\ductus-sftp'; cargo test -p ductus-runtime --lib works_with_other
#   .\scripts\dev\sftp-windows.ps1 -Dir E:\ductus-sftp -Stop
# Keys only: an sshd that isn't the system's service can't check Windows passwords.
param([Parameter(Mandatory)] [string] $Dir, [int] $Port = 10026, [switch] $Stop)
$ErrorActionPreference = 'Stop'
$release = '10.4.0.0p1-Preview'
$sha256 = 'b67ff8becd203502190ec42ac7787c24c2cd3325ed7700485fe7a1c83d2a7957'
$bin = Join-Path $Dir 'OpenSSH-Win64'
Get-Process sshd -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq "$bin\sshd.exe" } | Stop-Process -Force
if ($Stop) { 'stopped'; return }

New-Item -ItemType Directory -Force "$Dir\data\in" | Out-Null
if (-not (Test-Path "$bin\sshd.exe")) {
    $zip = Join-Path $Dir 'openssh.zip'
    $ProgressPreference = 'SilentlyContinue'
    Invoke-WebRequest "https://github.com/PowerShell/Win32-OpenSSH/releases/download/$release/OpenSSH-Win64.zip" -OutFile $zip -UseBasicParsing
    if ((Get-FileHash $zip -Algorithm SHA256).Hash -ne $sha256) { throw "$zip isn't the release that was checked" }
    Expand-Archive $zip $Dir -Force
}
# Windows PowerShell drops an empty argument: cmd passes the empty passphrase.
foreach ($key in @('host', 'ed25519'), @('lab', 'rsa')) {
    $file = Join-Path $Dir $key[0]
    if (-not (Test-Path $file)) { cmd /c "`"$bin\ssh-keygen.exe`" -q -t $($key[1]) -N `"`" -C ductus-test -f `"$file`"" }
}
$d = $Dir -replace '\\', '/'
@"
ListenAddress 127.0.0.1
Port $Port
HostKey $d/host
PidFile $d/sshd.pid
AuthorizedKeysFile $d/lab.pub
StrictModes no
PasswordAuthentication no
Subsystem sftp $d/OpenSSH-Win64/sftp-server.exe -d $d/data
"@ | Set-Content "$Dir\sshd_config" -Encoding ascii
Start-Process "$bin\sshd.exe" -ArgumentList '-D', '-f', "$d/sshd_config", '-E', "$d/sshd.log" -WindowStyle Hidden
"windows 127.0.0.1:$Port in key-only user=$($env:USERNAME.ToLower()) local=$d/data/in" | Set-Content "$Dir\servers" -Encoding ascii
foreach ($try in 1..30) {
    try { (New-Object Net.Sockets.TcpClient('127.0.0.1', $Port)).Dispose(); $Dir; return } catch { Start-Sleep -Milliseconds 300 }
}
throw "sshd doesn't listen; see $Dir\sshd.log"

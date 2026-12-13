# The test signature, and the check every signature gets.
#
#   .\packaging\windows\sign.ps1 -Test -Files a.exe, b.msi     sign with a throwaway certificate
#   .\packaging\windows\sign.ps1 -Files a.exe, b.msi           check the files are signed for real
#
# A release is signed by Microsoft's Artifact Signing (ci.yml's `windows` job; setting it up:
# packaging/README.md "Signing the Windows files"). -Test stands in for it in a dry run while
# there's no account, so a rehearsal goes through the same steps: a self-signed certificate made on
# the spot, named so nobody takes it for a release's (release-files.sh refuses it on a tag).
# Both check each file: signed, unchanged since, and timestamped, because a signature without a
# timestamp stops being valid with its certificate (Artifact Signing's last three days).
param(
    [Parameter(Mandatory)] [string[]] $Files,
    [switch] $Test
)
$ErrorActionPreference = "Stop"
$paths = $Files | ForEach-Object { (Resolve-Path $_).Path }
if ($Test) {
    $certificate = New-SelfSignedCertificate -Type CodeSigningCert -Subject "CN=Ductus dry run (not a release)" `
        -CertStoreLocation Cert:\CurrentUser\My -NotAfter (Get-Date).AddDays(2)
    try {
        foreach ($path in $paths) {
            # The timestamp comes from a public server: one failed answer shouldn't fail the run.
            # DigiCert's, not Microsoft's: this command asks in the older protocol, which
            # timestamp.acs.microsoft.com answers with "ASN1 bad tag value met".
            for ($try = 1; ; $try++) {
                $signed = Set-AuthenticodeSignature -FilePath $path -Certificate $certificate -HashAlgorithm SHA256 `
                    -TimestampServer "http://timestamp.digicert.com"
                if ($signed.TimeStamperCertificate) { break }
                if ($try -eq 5) { throw "couldn't sign ${path}: $($signed.Status) $($signed.StatusMessage)" }
                Start-Sleep (5 * $try)
            }
        }
    } finally {
        # Windows also puts a copy among the intermediate authorities.
        foreach ($store in "My", "CA") {
            Remove-Item "Cert:\CurrentUser\$store\$($certificate.Thumbprint)" -Confirm:$false -ErrorAction SilentlyContinue
        }
    }
}
foreach ($path in $paths) {
    $signature = Get-AuthenticodeSignature $path
    $signer = $signature.SignerCertificate.Subject
    # A test certificate leads to no root Windows trusts, which is all that may be wrong with it.
    $expected = if ($Test) { @("UnknownError", "NotTrusted") } else { @("Valid") }
    if ($signature.Status -notin $expected) { throw "${path}: $($signature.Status), $($signature.StatusMessage)" }
    if (-not $signature.TimeStamperCertificate) { throw "${path}: signed without a timestamp" }
    Write-Host "signed: $path by $signer$(if ($Test) { ' (a test signature)' })"
}

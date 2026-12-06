param([Parameter(Mandatory, Position=0)][string]$Path)
$ErrorActionPreference = 'Stop'
if (!$env:AZURE_SIGNING_ENDPOINT -or !$env:AZURE_SIGNING_PUBLISHER) {
    throw 'Configure AZURE_SIGNING_ENDPOINT and AZURE_SIGNING_PUBLISHER on windows-signing.'
}
Import-Module ArtifactSigning -RequiredVersion 0.1.8

# Never fall back to interactive or developer-tool sign-in: on a runner nobody can finish it, and
# signtool would wait until the job times out.
$credential = @{
    ExcludeEnvironmentCredential = $true
    ExcludeManagedIdentityCredential = $true
    ExcludeSharedTokenCacheCredential = $true
    ExcludeVisualStudioCredential = $true
    ExcludeVisualStudioCodeCredential = $true
    ExcludeAzurePowerShellCredential = $true
    ExcludeAzureDeveloperCliCredential = $true
    ExcludeInteractiveBrowserCredential = $true
}
$tokenFile = $null
if ($env:ACTIONS_ID_TOKEN_REQUEST_URL -and $env:ACTIONS_ID_TOKEN_REQUEST_TOKEN) {
    # The GitHub OIDC token that azure/login exchanged expires within minutes, but the first signing
    # call comes only after the Rust release build. Give Workload Identity a fresh token on each call
    # instead of depending on that Azure CLI login, which remains the fallback.
    if (!$env:DIAL_AZURE_CLIENT_ID -or !$env:DIAL_AZURE_TENANT_ID) {
        throw 'Configure AZURE_CLIENT_ID and AZURE_TENANT_ID on windows-signing.'
    }
    $request = "$($env:ACTIONS_ID_TOKEN_REQUEST_URL)&audience=api://AzureADTokenExchange"
    $token = (Invoke-RestMethod -Uri $request -TimeoutSec 30 -Headers @{
        Authorization = "Bearer $($env:ACTIONS_ID_TOKEN_REQUEST_TOKEN)"
    }).value
    if (!$token) { throw 'GitHub returned no OIDC token for Artifact Signing.' }
    $tokenFile = Join-Path ([IO.Path]::GetTempPath()) "dial-artifact-signing-$PID.jwt"
    [IO.File]::WriteAllText($tokenFile, $token)
    $env:AZURE_FEDERATED_TOKEN_FILE = $tokenFile
    $env:AZURE_CLIENT_ID = $env:DIAL_AZURE_CLIENT_ID
    $env:AZURE_TENANT_ID = $env:DIAL_AZURE_TENANT_ID
} else {
    # Local signing uses the developer's `az login`.
    $credential.ExcludeWorkloadIdentityCredential = $true
}
try {
    Invoke-ArtifactSigning -Endpoint $env:AZURE_SIGNING_ENDPOINT -CodeSigningAccountName rootatlas `
        -CertificateProfileName dial-desktop -Files (Resolve-Path -LiteralPath $Path).Path `
        -FileDigest SHA256 -TimestampRfc3161 'http://timestamp.acs.microsoft.com' -TimestampDigest SHA256 `
        @credential
} finally {
    if ($tokenFile) { Remove-Item -LiteralPath $tokenFile -Force -ErrorAction SilentlyContinue }
}
$sig = Get-AuthenticodeSignature -LiteralPath $Path
if ($sig.Status -ne 'Valid' -or !$sig.TimeStamperCertificate -or
    $sig.SignerCertificate.GetNameInfo('SimpleName', $false) -ne $env:AZURE_SIGNING_PUBLISHER) {
    throw "Expected a valid, timestamped release publisher signature on $Path."
}

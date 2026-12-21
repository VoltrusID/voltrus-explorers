# Authenticode-signs Windows files (exe, the NSIS installer and uninstaller) for the direct downloads. Every Windows build
# script calls it; the Tauri builds call it through bundle.windows.signCommand (scripts/sign-windows.ps1 -TauriConfig).
#
#   pwsh scripts/sign-windows.ps1 <file> [<file> ...]   # signs in place, then checks the signature
#   pwsh scripts/sign-windows.ps1 -Enabled               # prints true/false: is signing configured?
#   pwsh scripts/sign-windows.ps1 -TauriConfig <json>    # writes a --config file that makes `tauri build` sign through
#                                                        # this script (app exe, uninstaller, installer); when signing is
#                                                        # off it writes nothing (and removes an old file), so pass
#                                                        # `--config <json>` only if the file exists
#
# The switch is WINDOWS_SIGN_PROVIDER (release.yml sets it from the repository variable of the same name). Unset or
# empty: nothing is signed and the script says so once (a GitHub notice), so builds without a certificate still work.
#
#   azure      Microsoft Artifact Signing (formerly Trusted Signing) through signtool and its dlib. Needs
#              AZURE_ARTIFACT_SIGNING_ENDPOINT (e.g. https://eus.codesigning.azure.net), AZURE_ARTIFACT_SIGNING_ACCOUNT,
#              AZURE_ARTIFACT_SIGNING_PROFILE and an Azure login the dlib can use: `az login` (release.yml signs in with
#              azure/login over OIDC) or AZURE_TENANT_ID + AZURE_CLIENT_ID + AZURE_CLIENT_SECRET.
#   certstore  a certificate already in Cert:\CurrentUser\My, picked by WINDOWS_SIGN_CERT_SHA1 (thumbprint): a cloud
#              HSM's virtual smart card (Certum SimplySign, SSL.com eSigner CKA) logged in by an earlier CI step, or a
#              hardware token on a local machine. WINDOWS_SIGN_TIMESTAMP_URL overrides the timestamp server.
#
# Setup and the account side: docs/release.md ("Windows code signing").
[CmdletBinding(DefaultParameterSetName = 'Sign')]
param(
  [Parameter(ParameterSetName = 'Sign', Position = 0, ValueFromRemainingArguments = $true)][string[]]$Path,
  [Parameter(ParameterSetName = 'Enabled')][switch]$Enabled,
  [Parameter(ParameterSetName = 'Tauri')][string]$TauriConfig
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

$provider = "$env:WINDOWS_SIGN_PROVIDER".Trim().ToLowerInvariant()
if ($provider -and $provider -notin 'azure', 'certstore') {
  throw "WINDOWS_SIGN_PROVIDER='$provider' is not azure or certstore"
}

function Write-SigningOff([string]$what) {
  if ($env:GITHUB_ACTIONS -eq 'true') {
    Write-Host "::notice title=Windows signing off::Not signed ($what): WINDOWS_SIGN_PROVIDER is not set (docs/release.md, Windows code signing)."
  } else {
    Write-Host "Windows signing off (WINDOWS_SIGN_PROVIDER not set): $what left unsigned."
  }
}

if ($PSCmdlet.ParameterSetName -eq 'Enabled') {
  if ($provider) { 'true' } else { 'false' }
  exit 0
}

if ($PSCmdlet.ParameterSetName -eq 'Tauri') {
  Remove-Item -LiteralPath $TauriConfig -ErrorAction SilentlyContinue
  if (-not $provider) { Write-SigningOff 'Tauri bundle'; exit 0 }
  # Tauri runs the command for the app exe, the NSIS uninstaller and the installer, replacing %1 with the file.
  $config = @{
    bundle = @{
      windows = @{
        signCommand = @{
          cmd  = (Get-Process -Id $PID).Path
          args = @('-NoProfile', '-NonInteractive', '-File', $PSCommandPath, '%1')
        }
      }
    }
  }
  $config | ConvertTo-Json -Depth 6 | Set-Content -Encoding utf8 $TauriConfig
  Write-Host "Tauri signs through scripts/sign-windows.ps1 ($provider): $TauriConfig"
  exit 0
}

if (-not $Path) { throw 'no files to sign' }
$files = foreach ($p in $Path) {
  if (-not (Test-Path -LiteralPath $p -PathType Leaf)) { throw "not a file: $p" }
  (Resolve-Path -LiteralPath $p).Path
}

if (-not $provider) { Write-SigningOff (($files | ForEach-Object { Split-Path $_ -Leaf }) -join ', '); exit 0 }

function Need([string]$name) {
  $value = [Environment]::GetEnvironmentVariable($name)
  if (-not $value) { throw "WINDOWS_SIGN_PROVIDER=$provider needs $name" }
  $value
}

# signtool from the newest Windows SDK, x64 (the dlib is x64; ARM64 files are signed on the x64 runner).
function Find-SignTool {
  $kits = Join-Path ${env:ProgramFiles(x86)} 'Windows Kits/10/bin'
  $tool = Get-ChildItem $kits -Directory -ErrorAction SilentlyContinue |
    Where-Object { $_.Name -match '^\d+\.\d+\.\d+\.\d+$' } |
    Sort-Object { [version]$_.Name } -Descending |
    ForEach-Object { Join-Path $_.FullName 'x64/signtool.exe' } |
    Where-Object { Test-Path $_ } | Select-Object -First 1
  if (-not $tool) { $tool = (Get-Command signtool.exe -ErrorAction SilentlyContinue)?.Source }
  if (-not $tool) { throw 'signtool.exe not found (install the Windows SDK)' }
  $tool
}

$signtool = Find-SignTool
$cache = if ($env:RUNNER_TEMP) { $env:RUNNER_TEMP } else { [IO.Path]::GetTempPath() }

switch ($provider) {
  'azure' {
    $endpoint = Need 'AZURE_ARTIFACT_SIGNING_ENDPOINT'
    $account = Need 'AZURE_ARTIFACT_SIGNING_ACCOUNT'
    $profileName = Need 'AZURE_ARTIFACT_SIGNING_PROFILE'
    # The dlib from NuGet, pinned. 1.0.146 is the last build on .NET 8 (preinstalled on the runners); 1.0.147+ need .NET 10.
    $dlibVersion = '1.0.146'
    $dlibDir = Join-Path $cache "artifact-signing-client-$dlibVersion"
    $dlib = Join-Path $dlibDir 'bin/x64/Azure.CodeSigning.Dlib.dll'
    if (-not (Test-Path $dlib)) {
      $nupkg = Join-Path $cache "artifact-signing-client-$dlibVersion.zip"
      Invoke-WebRequest -UseBasicParsing -OutFile $nupkg `
        "https://api.nuget.org/v3-flatcontainer/microsoft.artifactsigning.client/$dlibVersion/microsoft.artifactsigning.client.$dlibVersion.nupkg"
      Expand-Archive -Force $nupkg $dlibDir
      if (-not (Test-Path $dlib)) { throw "no Azure.CodeSigning.Dlib.dll in Microsoft.ArtifactSigning.Client $dlibVersion" }
    }
    # Only the credentials CI can have: environment (client secret) and the az login azure/login leaves behind.
    $metadata = Join-Path $cache 'artifact-signing-metadata.json'
    @{
      Endpoint               = $endpoint
      CodeSigningAccountName = $account
      CertificateProfileName = $profileName
      ExcludeCredentials     = @('ManagedIdentityCredential', 'WorkloadIdentityCredential', 'SharedTokenCacheCredential',
        'VisualStudioCredential', 'VisualStudioCodeCredential', 'AzurePowerShellCredential',
        'AzureDeveloperCliCredential', 'InteractiveBrowserCredential')
    } | ConvertTo-Json | Set-Content -Encoding utf8 $metadata
    $signArgs = @('/fd', 'SHA256', '/tr', 'http://timestamp.acs.microsoft.com', '/td', 'SHA256',
      '/dlib', $dlib, '/dmdf', $metadata)
  }
  'certstore' {
    $thumb = (Need 'WINDOWS_SIGN_CERT_SHA1') -replace '\s', ''
    $tsa = if ($env:WINDOWS_SIGN_TIMESTAMP_URL) { $env:WINDOWS_SIGN_TIMESTAMP_URL } else { 'http://time.certum.pl' }
    $signArgs = @('/fd', 'SHA256', '/tr', $tsa, '/td', 'SHA256', '/sha1', $thumb)
  }
}

foreach ($file in $files) {
  $name = Split-Path $file -Leaf
  # Timestamp servers and the signing service fail now and then; retry before failing the build.
  $ok = $false
  for ($try = 1; $try -le 3 -and -not $ok; $try++) {
    & $signtool sign /v @signArgs $file | Out-Host
    $ok = $LASTEXITCODE -eq 0
    if (-not $ok -and $try -lt 3) { Write-Host "signtool failed for $name (try $try), retrying"; Start-Sleep -Seconds (10 * $try) }
  }
  if (-not $ok) { throw "signing $name failed" }
  & $signtool verify /pa /q $file | Out-Host
  if ($LASTEXITCODE -ne 0) { throw "signature of $name does not verify" }
  $sig = Get-AuthenticodeSignature -LiteralPath $file
  Write-Host ("signed {0}: {1} ({2})" -f $name, $sig.SignerCertificate.Subject, $sig.Status)
}

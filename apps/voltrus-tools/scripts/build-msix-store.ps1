# The Microsoft Store upload of Voltrus Tools: one .msixbundle holding an x64
# and an ARM64 MSIX, unsigned (the Store signs what it publishes).
#
#   pwsh apps/voltrus-tools/scripts/build-msix-store.ps1 [-Out build/voltrus-tools-msstore] [-TestSign]
#
# Both exes are built with the `msstore` feature: the direct download's
# licence (14-day trial, then Pro from the Voltrus account or a licence key;
# Store policy 10.8 lets non-game PC apps sell through their own checkout)
# without the daily update check, since the Store installs updates. x64 is
# built natively and ARM64 cross-compiled, as in build-windows.ps1.
#
# The package identity comes from Partner Center, as for build-msix.ps1:
# MSIX_IDENTITY_NAME, MSIX_PUBLISHER, MSIX_PUBLISHER_DISPLAY_NAME (the release
# workflow passes the repository variables of the same names). Unset, the
# stand-ins make a bundle that sideloads but that Partner Center refuses.
#
# Writes to -Out (from the repository root):
#   Voltrus-Tools-<version>.msixbundle               upload this to Partner Center
#   packages/Voltrus-Tools-<version>-<arch>.msix     the two packages inside it
#   sideload/Voltrus-Tools-<version>.msixbundle      with -TestSign: signed with a throwaway certificate
#   sideload/voltrus-tools-test.cer                  that certificate (Local Machine, Trusted People)
param(
  [string]$Out,
  [switch]$TestSign
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

$app = Resolve-Path (Join-Path $PSScriptRoot '..')
$root = Resolve-Path (Join-Path $app '../..')
if (-not $Out) { $Out = Join-Path $root 'build/voltrus-tools-msstore' }

$cargo = Get-Content (Join-Path $app 'Cargo.toml') -Raw
if ($cargo -notmatch '(?m)^version\s*=\s*"(\d+\.\d+\.\d+)"') { throw 'no workspace version in Cargo.toml' }
$version = $Matches[1]
$name = "Voltrus-Tools-$version"

Remove-Item $Out -Recurse -Force -ErrorAction SilentlyContinue
$packages = New-Item -ItemType Directory -Path (Join-Path $Out 'packages') -Force
$Out = (Resolve-Path $Out).Path

$targetDir = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $app 'target' }
foreach ($arch in 'x64', 'arm64') {
  $triple = if ($arch -eq 'arm64') { 'aarch64-pc-windows-msvc' } else { 'x86_64-pc-windows-msvc' }
  Push-Location $app
  try {
    rustup target add $triple
    if ($LASTEXITCODE -ne 0) { throw 'rustup target add failed' }
    cargo build --locked --release --target $triple -p vt-app -p vt-cli --features vt-app/msstore,vt-cli/msstore
    if ($LASTEXITCODE -ne 0) { throw "cargo build failed for $arch ($LASTEXITCODE)" }
  } finally { Pop-Location }
  $release = Join-Path $targetDir "$triple/release"
  & (Join-Path $PSScriptRoot 'build-msix.ps1') -Exe (Join-Path $release 'voltrus-tools.exe') `
    -Cli (Join-Path $release 'voltrus.exe') -Arch $arch -Name "$name-$arch" -Out $packages.FullName
}

# The newest Windows SDK's x64 tools (as in build-msix.ps1).
$kits = Join-Path ${env:ProgramFiles(x86)} 'Windows Kits\10\bin'
$sdk = Get-ChildItem $kits -Directory |
  Where-Object { $_.Name -match '^10\.' -and (Test-Path (Join-Path $_.FullName 'x64\makeappx.exe')) } |
  Sort-Object { [version]$_.Name } -Descending | Select-Object -First 1
if (-not $sdk) { throw "no Windows SDK with makeappx.exe under $kits" }
$tools = Join-Path $sdk.FullName 'x64'
function Invoke-Tool([string]$tool) {
  & (Join-Path $tools $tool) @args
  if ($LASTEXITCODE -ne 0) { throw "$tool failed with exit code $LASTEXITCODE" }
}

# makeappx bundles every package in the folder, so only the two .msix files go in it.
$bundleIn = New-Item -ItemType Directory -Path (Join-Path $Out 'bundle-in') -Force
Copy-Item (Join-Path $packages.FullName '*.msix') $bundleIn.FullName
$bundle = Join-Path $Out "$name.msixbundle"
Invoke-Tool makeappx.exe bundle /d $bundleIn.FullName /p $bundle /bv "$version.0" /o
Remove-Item -Recurse -Force $bundleIn
Write-Host "Bundled $bundle ($([math]::Round((Get-Item $bundle).Length / 1MB, 1)) MB)"

if ($TestSign) {
  # As in build-msix.ps1: a throwaway certificate whose subject is the publisher. Only the bundle is signed.
  $publisher = [Environment]::GetEnvironmentVariable('MSIX_PUBLISHER')
  if ([string]::IsNullOrWhiteSpace($publisher)) { $publisher = 'CN=PARTNER-CENTER-PUBLISHER-ID' }
  $sideload = New-Item -ItemType Directory -Force (Join-Path $Out 'sideload')
  $cert = New-SelfSignedCertificate -Type Custom -Subject $publisher.Trim() `
    -KeyUsage DigitalSignature -FriendlyName 'Voltrus Tools MSIX test signing' `
    -CertStoreLocation 'Cert:\CurrentUser\My' -NotAfter (Get-Date).AddDays(30) `
    -TextExtension @('2.5.29.37={text}1.3.6.1.5.5.7.3.3', '2.5.29.19={text}')
  $password = ConvertTo-SecureString -String ([guid]::NewGuid().ToString()) -Force -AsPlainText
  $pfx = Join-Path $Out 'test-signing.pfx'
  Export-PfxCertificate -Cert $cert -FilePath $pfx -Password $password | Out-Null
  Export-Certificate -Cert $cert -FilePath (Join-Path $sideload 'voltrus-tools-test.cer') | Out-Null
  $signed = Join-Path $sideload "$name.msixbundle"
  Copy-Item $bundle $signed
  $plain = [Runtime.InteropServices.Marshal]::PtrToStringBSTR([Runtime.InteropServices.Marshal]::SecureStringToBSTR($password))
  Invoke-Tool signtool.exe sign /fd SHA256 /f $pfx /p $plain $signed
  Remove-Item $pfx
  Remove-Item "Cert:\CurrentUser\My\$($cert.Thumbprint)"
  Write-Host "Test-signed $signed"
}

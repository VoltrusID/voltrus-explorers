# The Microsoft Store upload of Modbus Poll ("Voltrus Modbus Poll"): one .msixbundle holding an x64 and an ARM64
# MSIX, unsigned (the Store signs what it publishes).
#
#   pwsh scripts/build-msix-modbus-poll.ps1 [-Out build/modbus-poll-msstore] [-TestSign]
#
# Both exes are built with the `msstore` feature: the app is paid upfront in the Store (like the Mac App Store
# build), so every install is Pro; no licence key, no checkout link, no updater (the Store installs updates). The
# usage ping says build=ms-store. x64 is built natively and ARM64 cross-compiled (MSVC ARM64 tools), as in
# build-windows.ps1. The version is the Windows version (src-tauri/tauri.windows.conf.json) plus ".0".
#
# The package identity comes from Partner Center (the app -> Product identity), passed as environment variables
# (the release workflow passes the repository variables of the same names):
#   MSIX_IDENTITY_NAME_MODBUS_POLL   Package/Identity/Name
#   MSIX_PUBLISHER                   Package/Identity/Publisher ("CN=..."), shared with Voltrus Tools
#   MSIX_PUBLISHER_DISPLAY_NAME      Package/Properties/PublisherDisplayName, shared with Voltrus Tools
# Unset, they fall back to stand-ins: the bundle sideloads, but Partner Center refuses it.
#
# Writes to -Out (from the repository root):
#   Modbus-Poll-<version>.msixbundle               upload this to Partner Center
#   packages/Modbus-Poll-<version>-<arch>.msix     the two packages inside it
#   store/StoreLogo-300x300.png                    the listing logo (uploaded by hand)
#   sideload/Modbus-Poll-<version>.msixbundle      with -TestSign: signed with a throwaway certificate
#   sideload/modbus-poll-test.cer                  that certificate (trust it in Local Machine, Trusted People)
# Needs bun, the stable Rust toolchain, the MSVC build tools (x64 and ARM64) and the Windows 10/11 SDK (makeappx,
# makepri, signtool), as on GitHub's windows-latest runners.
param(
  [string]$Out,
  [switch]$TestSign
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

$root = Resolve-Path (Join-Path $PSScriptRoot '..')
$appDir = Join-Path $root 'apps/modbus-poll'
$tauriDir = Join-Path $appDir 'src-tauri'
$windows = Join-Path $appDir 'packaging/windows'
if (-not $Out) { $Out = Join-Path $root 'build/modbus-poll-msstore' }

function Get-Setting([string]$name, [string]$fallback) {
  $value = [Environment]::GetEnvironmentVariable($name)
  if ([string]::IsNullOrWhiteSpace($value)) { return $fallback }
  return $value.Trim()
}
$identityName = Get-Setting 'MSIX_IDENTITY_NAME_MODBUS_POLL' 'PartnerCenter.IdentityName.VoltrusModbusPoll'
$publisher = Get-Setting 'MSIX_PUBLISHER' 'CN=PARTNER-CENTER-PUBLISHER-ID'
$publisherDisplay = Get-Setting 'MSIX_PUBLISHER_DISPLAY_NAME' 'PT Joyo Digitama Solusi'

# The Windows build's own version (tauri.windows.conf.json), else the app's.
$version = (Get-Content (Join-Path $tauriDir 'tauri.conf.json') -Raw | ConvertFrom-Json).version
$overlay = Get-Content (Join-Path $tauriDir 'tauri.windows.conf.json') -Raw | ConvertFrom-Json
if ($overlay.PSObject.Properties['version']) { $version = $overlay.version }
if ($version -notmatch '^\d+\.\d+\.\d+$') { throw "version '$version' is not major.minor.patch" }
$name = "Modbus-Poll-$version"

# The newest Windows SDK's x64 tools.
$kits = Join-Path ${env:ProgramFiles(x86)} 'Windows Kits\10\bin'
$sdk = Get-ChildItem $kits -Directory |
  Where-Object { $_.Name -match '^10\.' -and (Test-Path (Join-Path $_.FullName 'x64\makeappx.exe')) } |
  Sort-Object { [version]$_.Name } -Descending | Select-Object -First 1
if (-not $sdk) { throw "no Windows SDK with makeappx.exe under $kits" }
$tools = Join-Path $sdk.FullName 'x64'
Write-Host "Windows SDK $($sdk.Name); package $identityName $version.0, publisher $publisher"
function Invoke-Tool([string]$tool) {
  & (Join-Path $tools $tool) @args
  if ($LASTEXITCODE -ne 0) { throw "$tool failed with exit code $LASTEXITCODE" }
}

Remove-Item $Out -Recurse -Force -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Path $Out -Force | Out-Null
$Out = (Resolve-Path $Out).Path
$packages = New-Item -ItemType Directory -Path (Join-Path $Out 'packages') -Force

# ---- Logos, rendered from the 1024 px app icon (full-bleed square, so no crop). Tiles keep an inset like the
# Start menu's own icons, centred on a transparent canvas (BackgroundColor="transparent").
Add-Type -AssemblyName System.Drawing
$icon = [System.Drawing.Image]::FromFile((Join-Path $tauriDir 'icons/icon-1024.png'))
function Save-Logo([int]$width, [int]$height, [int]$size, [string]$path) {
  $bmp = New-Object System.Drawing.Bitmap $width, $height
  $g = [System.Drawing.Graphics]::FromImage($bmp)
  $g.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
  $g.PixelOffsetMode = [System.Drawing.Drawing2D.PixelOffsetMode]::HighQuality
  $g.Clear([System.Drawing.Color]::Transparent)
  $g.DrawImage($icon, [int](($width - $size) / 2), [int](($height - $size) / 2), $size, $size)
  $g.Dispose()
  $bmp.Save($path, [System.Drawing.Imaging.ImageFormat]::Png)
  $bmp.Dispose()
}
$assets = New-Item -ItemType Directory -Path (Join-Path $Out 'assets/Assets') -Force
foreach ($scale in 100, 125, 150, 200, 400) {
  function Px([int]$n) { [int][math]::Round($n * $scale / 100) }
  Save-Logo (Px 44) (Px 44) (Px 44) (Join-Path $assets "Square44x44Logo.scale-$scale.png")
  Save-Logo (Px 50) (Px 50) (Px 50) (Join-Path $assets "StoreLogo.scale-$scale.png")
  Save-Logo (Px 150) (Px 150) (Px 96) (Join-Path $assets "Square150x150Logo.scale-$scale.png")
  Save-Logo (Px 71) (Px 71) (Px 48) (Join-Path $assets "SmallTile.scale-$scale.png")
  Save-Logo (Px 310) (Px 310) (Px 192) (Join-Path $assets "LargeTile.scale-$scale.png")
  Save-Logo (Px 310) (Px 150) (Px 96) (Join-Path $assets "Wide310x150Logo.scale-$scale.png")
}
foreach ($size in 16, 20, 24, 30, 32, 36, 40, 48, 60, 64, 72, 80, 96, 256) {
  $file = Join-Path $assets "Square44x44Logo.targetsize-$size.png"
  Save-Logo $size $size $size $file
  Copy-Item $file (Join-Path $assets "Square44x44Logo.targetsize-${size}_altform-unplated.png")
  Copy-Item $file (Join-Path $assets "Square44x44Logo.targetsize-${size}_altform-lightunplated.png")
}
$storeDir = New-Item -ItemType Directory -Path (Join-Path $Out 'store') -Force
Save-Logo 300 300 300 (Join-Path $storeDir 'StoreLogo-300x300.png')
$icon.Dispose()

# ---- One MSIX per architecture.
$targetDir = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $root 'target' }
foreach ($arch in 'x64', 'arm64') {
  $triple = if ($arch -eq 'arm64') { 'aarch64-pc-windows-msvc' } else { 'x86_64-pc-windows-msvc' }
  rustup target add $triple
  if ($LASTEXITCODE -ne 0) { throw 'rustup target add failed' }
  Push-Location $appDir
  try {
    # The exe only: the MSIX replaces the NSIS installer.
    bun run tauri build --features msstore --target $triple --no-bundle
    if ($LASTEXITCODE -ne 0) { throw "tauri build failed for $arch ($LASTEXITCODE)" }
  } finally { Pop-Location }
  $exe = Join-Path $targetDir "$triple/release/modbus_poll.exe"
  if (-not (Test-Path $exe)) { throw "no $exe" }

  $layout = Join-Path $Out "layout-$arch"
  Remove-Item $layout -Recurse -Force -ErrorAction SilentlyContinue
  New-Item -ItemType Directory $layout | Out-Null
  Copy-Item $exe (Join-Path $layout 'ModbusPoll.exe')
  Copy-Item -Recurse $assets.FullName (Join-Path $layout 'Assets')
  $licenses = New-Item -ItemType Directory (Join-Path $layout 'Licenses')
  Copy-Item (Join-Path $root 'LICENSE') (Join-Path $licenses 'LICENSE.txt')

  $manifest = (Get-Content (Join-Path $windows 'AppxManifest.xml') -Raw).
    Replace('@IDENTITY_NAME@', [Security.SecurityElement]::Escape($identityName)).
    Replace('@PUBLISHER_DISPLAY_NAME@', [Security.SecurityElement]::Escape($publisherDisplay)).
    Replace('@PUBLISHER@', [Security.SecurityElement]::Escape($publisher)).
    Replace('@VERSION@', "$version.0").
    Replace('ProcessorArchitecture="x64"', "ProcessorArchitecture=`"$arch`"")
  if ($manifest -notmatch "ProcessorArchitecture=`"$arch`"") { throw "AppxManifest.xml: no ProcessorArchitecture to set to $arch" }
  if ($manifest -match '@[A-Z_]+@') { throw "unfilled placeholder $($Matches[0]) in AppxManifest.xml" }
  [IO.File]::WriteAllText((Join-Path $layout 'AppxManifest.xml'), $manifest, [Text.UTF8Encoding]::new($false))

  # resources.pri: how Windows picks the scaled and target-size logos for the plain names in the manifest.
  $priconfig = Join-Path $Out "priconfig-$arch.xml"
  Invoke-Tool makepri.exe createconfig /cf $priconfig /dq en-US /pv 10.0.0 /o
  Invoke-Tool makepri.exe new /pr $layout /cf $priconfig /mn (Join-Path $layout 'AppxManifest.xml') /of (Join-Path $layout 'resources.pri') /o
  Remove-Item $priconfig

  # makeappx checks the manifest against the schema and the files it names.
  $package = Join-Path $packages.FullName "$name-$arch.msix"
  Invoke-Tool makeappx.exe pack /d $layout /p $package /o
  Write-Host "Packed $package ($([math]::Round((Get-Item $package).Length / 1MB, 1)) MB)"
  Remove-Item -Recurse -Force $layout
}
Remove-Item -Recurse -Force (Join-Path $Out 'assets')

# ---- The bundle. makeappx bundles every package in the folder, so only the two .msix files go in it.
$bundleIn = New-Item -ItemType Directory -Path (Join-Path $Out 'bundle-in') -Force
Copy-Item (Join-Path $packages.FullName '*.msix') $bundleIn.FullName
$bundle = Join-Path $Out "$name.msixbundle"
Invoke-Tool makeappx.exe bundle /d $bundleIn.FullName /p $bundle /bv "$version.0" /o
Remove-Item -Recurse -Force $bundleIn
Write-Host "Bundled $bundle ($([math]::Round((Get-Item $bundle).Length / 1MB, 1)) MB)"

if ($TestSign) {
  # A throwaway code-signing certificate whose subject is the package's publisher, as signing requires. Trust the
  # .cer (Local Machine, Trusted People) to install the signed copy; never ship it.
  $sideload = New-Item -ItemType Directory -Force (Join-Path $Out 'sideload')
  $cert = New-SelfSignedCertificate -Type Custom -Subject $publisher `
    -KeyUsage DigitalSignature -FriendlyName 'Modbus Poll MSIX test signing' `
    -CertStoreLocation 'Cert:\CurrentUser\My' -NotAfter (Get-Date).AddDays(30) `
    -TextExtension @('2.5.29.37={text}1.3.6.1.5.5.7.3.3', '2.5.29.19={text}')
  $password = ConvertTo-SecureString -String ([guid]::NewGuid().ToString()) -Force -AsPlainText
  $pfx = Join-Path $Out 'test-signing.pfx'
  Export-PfxCertificate -Cert $cert -FilePath $pfx -Password $password | Out-Null
  Export-Certificate -Cert $cert -FilePath (Join-Path $sideload 'modbus-poll-test.cer') | Out-Null
  $signed = Join-Path $sideload "$name.msixbundle"
  Copy-Item $bundle $signed
  $plain = [Runtime.InteropServices.Marshal]::PtrToStringBSTR([Runtime.InteropServices.Marshal]::SecureStringToBSTR($password))
  Invoke-Tool signtool.exe sign /fd SHA256 /f $pfx /p $plain $signed
  Remove-Item $pfx
  Remove-Item "Cert:\CurrentUser\My\$($cert.Thumbprint)"
  Write-Host "Test-signed $signed"
}

Get-ChildItem $Out -Recurse -File | ForEach-Object { '{0}  {1:N1} MB' -f $_.FullName.Substring($Out.Length + 1), ($_.Length / 1MB) }

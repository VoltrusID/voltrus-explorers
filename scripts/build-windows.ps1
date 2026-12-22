# Windows build of an explorer app for direct download: an NSIS installer and a portable zip.
#
#   pwsh scripts/build-windows.ps1 -Arch x64                          # Modbus Poll (the default app)
#   pwsh scripts/build-windows.ps1 -App mqtt-explorer -Arch arm64     # cross-compiled on an x64 runner (MSVC ARM64 tools)
#
# Output (in build\<app>-windows\<arch>\):
#   <Product>-<version>-windows-<arch>-setup.exe      NSIS installer (per-user, no admin rights)
#   <Product>-<version>-windows-<arch>-portable.zip   <Product>.exe + README.txt + LICENSE, no install
# <Product> is the productName with spaces as dashes (MQTT-Explorer, Modbus-Poll).
#
# An app has a Windows build when it has src-tauri/tauri.windows.conf.json (the NSIS settings and, for Modbus Poll,
# its own Windows version). Pro unlocks with a licence key: Modbus Poll uses the `keys` feature (crates/mt-store
# `key`, its own Windows product), every other app the `license` feature, the same licence as its Mac DMG
# (crates/mt-store `license`, activated against dl-<app>.voltrus.id). Signing goes through scripts/sign-windows.ps1
# (Tauri's bundle.windows.signCommand: the app exe, the uninstaller and the installer) and is off until
# WINDOWS_SIGN_PROVIDER is set (docs/release.md, Windows code signing). Run it from the repository root; needs bun,
# the stable Rust toolchain and the MSVC build tools.
param(
  [string]$App = 'modbus-poll',
  [ValidateSet('x64', 'arm64')][string]$Arch = 'x64'
)
$ErrorActionPreference = 'Stop'
$root = Resolve-Path (Join-Path $PSScriptRoot '..')
Set-Location $root

$appDir = Join-Path $root "apps/$App"
$tauriDir = Join-Path $appDir 'src-tauri'
$winConf = Join-Path $tauriDir 'tauri.windows.conf.json'
if (-not (Test-Path $winConf)) { throw "$App has no Windows build (no apps/$App/src-tauri/tauri.windows.conf.json)" }

$triple = if ($Arch -eq 'arm64') { 'aarch64-pc-windows-msvc' } else { 'x86_64-pc-windows-msvc' }
$conf = Get-Content (Join-Path $tauriDir 'tauri.conf.json') -Raw | ConvertFrom-Json
# tauri.windows.conf.json may set its own version (Modbus Poll); Tauri merges it into the config of a Windows build.
$version = $conf.version
$overlay = Get-Content $winConf -Raw | ConvertFrom-Json
if ($overlay.version) { $version = $overlay.version }
$product = $conf.productName
$fileStem = ($product -replace '[^A-Za-z0-9]+', '-').Trim('-')

# The exe cargo builds: [[bin]] name, else the package name.
$cargoToml = Get-Content (Join-Path $tauriDir 'Cargo.toml') -Raw
if ($cargoToml -notmatch '(?ms)^\[package\][^\[]*?^name\s*=\s*"([^"]+)"') { throw "no package name in apps/$App/src-tauri/Cargo.toml" }
$binName = $Matches[1]
if ($cargoToml -match '(?ms)^\[\[bin\]\][^\[]*?^name\s*=\s*"([^"]+)"') { $binName = $Matches[1] }
$feature = if ($cargoToml -match '(?m)^keys\s*=') { 'keys' } else { 'license' }
if ($cargoToml -notmatch "(?m)^$feature\s*=") { throw "apps/$App/src-tauri/Cargo.toml has no '$feature' feature" }

$out = Join-Path $root "build/$App-windows/$Arch"
Remove-Item $out -Recurse -Force -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Path $out | Out-Null

rustup target add $triple
if ($LASTEXITCODE -ne 0) { throw 'rustup target add failed' }

# Signed builds: a --config overlay that makes Tauri call scripts/sign-windows.ps1 for every file it signs.
$signScript = Join-Path $root 'scripts/sign-windows.ps1'
$signConfig = Join-Path $out 'tauri-sign.json'
pwsh -NoProfile -File $signScript -TauriConfig $signConfig
if ($LASTEXITCODE -ne 0) { throw 'sign-windows.ps1 -TauriConfig failed' }
$tauriArgs = @('--features', $feature, '--target', $triple, '--bundles', 'nsis')
$signed = Test-Path $signConfig
if ($signed) { $tauriArgs += @('--config', $signConfig) }

$targetDir = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $root 'target' }
$release = Join-Path $targetDir "$triple/release"
# The target dir is shared by every app and cached between runs, so bundle/nsis may hold another app's installer of
# the same version (S7 and OPC UA Explorer were both 1.6.1): empty it, and pick the installer by product name below.
Remove-Item (Join-Path $release 'bundle/nsis') -Recurse -Force -ErrorAction SilentlyContinue

Push-Location $appDir
try {
  bun run tauri build @tauriArgs
  if ($LASTEXITCODE -ne 0) { throw "tauri build failed ($LASTEXITCODE)" }
} finally { Pop-Location }

$exe = Join-Path $release "$binName.exe"
if (-not (Test-Path $exe)) { throw "no $exe" }
$setup = Get-ChildItem (Join-Path $release 'bundle/nsis') -Filter "${product}_${version}_*-setup.exe" | Select-Object -First 1
if (-not $setup) { throw "no $product $version NSIS installer under $release\bundle\nsis" }

$setupName = "$fileStem-$version-windows-$Arch-setup.exe"
$zipName = "$fileStem-$version-windows-$Arch-portable.zip"
Copy-Item $setup.FullName (Join-Path $out $setupName)
Remove-Item $signConfig -ErrorAction SilentlyContinue
if ($signed -and (Get-AuthenticodeSignature (Join-Path $out $setupName)).Status -ne 'Valid') {
  throw 'signing is on but the installer has no valid signature'
}

# Portable: the same exe the installer ships, renamed to the product name, with a short README.
$stage = Join-Path $out "stage/$product"
New-Item -ItemType Directory -Path $stage -Force | Out-Null
Copy-Item $exe (Join-Path $stage "$product.exe")
# Tauri signs the exe in target\ before bundling; sign the copy if it is not.
if ($signed -and (Get-AuthenticodeSignature (Join-Path $stage "$product.exe")).Status -ne 'Valid') {
  pwsh -NoProfile -File $signScript (Join-Path $stage "$product.exe")
  if ($LASTEXITCODE -ne 0) { throw 'signing the portable exe failed' }
}
$signNote = if ($signed) {
  'The app is code-signed by PT Joyo Digitama Solusi. You can check the download:'
} else {
  @'
Windows SmartScreen: this build is not code-signed, so Windows may show "Windows protected your PC" the first
time. Choose "More info", then "Run anyway". You can check the download first:
'@
}
Copy-Item (Join-Path $root 'LICENSE') (Join-Path $stage 'LICENSE')
$buy = if ($App -eq 'modbus-poll') { "https://voltrus.id/modbus-poll/windows/" } else { "https://voltrus.id/$App/" }
@"
$product $version for Windows ($Arch), portable

Run "$product.exe". Nothing is installed; delete the folder to remove it.

$signNote
  certutil -hashfile "$zipName" SHA256

Needs the Microsoft Edge WebView2 runtime (preinstalled on Windows 11 and current Windows 10;
https://developer.microsoft.com/microsoft-edge/webview2/ otherwise).

The app is free with limits; Pro unlocks with a licence key bought at $buy
(your keys are on the Licenses page at https://console.voltrus.id). Source code (GPL-3.0-or-later):
https://github.com/VoltrusID/voltrus-explorers
"@ | Set-Content -Encoding utf8 (Join-Path $stage 'README.txt')
Compress-Archive -Path $stage -DestinationPath (Join-Path $out $zipName)
Remove-Item (Join-Path $out 'stage') -Recurse -Force

Get-ChildItem $out | ForEach-Object { '{0}  {1:N1} MB' -f $_.Name, ($_.Length / 1MB) }

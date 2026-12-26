# The direct download of Voltrus Tools for Windows: an NSIS installer and a portable zip.
#
#   pwsh apps/voltrus-tools/scripts/build-windows.ps1 -Arch x64     # build\voltrus-tools-windows\x64\
#   pwsh apps/voltrus-tools/scripts/build-windows.ps1 -Arch arm64   # cross-compiled on an x64 runner (MSVC ARM64 build tools)
#
# Output (in build\voltrus-tools-windows\<arch>\, from the repository root):
#   Voltrus-Tools-<version>-windows-<arch>-setup.exe      installer (packaging/windows/installer.nsi): per user, no admin
#                                                          rights, Start menu shortcut, the link schemes, an uninstaller
#   Voltrus-Tools-<version>-windows-<arch>-portable.zip   "Voltrus Tools\" with voltrus-tools.exe, voltrus.exe, README.txt
#                                                          and the licences; nothing is installed
#
# The build has the `license` feature, like the Mac DMG: the 14-day trial, then Pro from the Voltrus account or a
# licence key. scripts/sign-windows.ps1 signs voltrus-tools.exe, voltrus.exe, the uninstaller (NSIS !uninstfinalize)
# and the installer when WINDOWS_SIGN_PROVIDER is set (docs/release.md, Windows code signing); otherwise nothing is
# signed and SmartScreen warns once ("More info", "Run anyway").
# Needs the Rust toolchain of apps/voltrus-tools, the MSVC build tools, Python 3 and NSIS (makensis; installed with Chocolatey
# when missing). Publish with scripts/publish-direct.sh voltrus-tools (apps/voltrus-tools/docs/release.md).
param(
  [ValidateSet('x64', 'arm64')][string]$Arch = 'x64',
  [string]$Out
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

$app = Resolve-Path (Join-Path $PSScriptRoot '..')
$root = Resolve-Path (Join-Path $app '../..')
if (-not $Out) { $Out = Join-Path $root "build/voltrus-tools-windows/$Arch" }

$cargo = Get-Content (Join-Path $app 'Cargo.toml') -Raw
if ($cargo -notmatch '(?m)^version\s*=\s*"(\d+\.\d+\.\d+)"') { throw 'no workspace version in Cargo.toml' }
$version = $Matches[1]
$triple = if ($Arch -eq 'arm64') { 'aarch64-pc-windows-msvc' } else { 'x86_64-pc-windows-msvc' }
$name = "Voltrus-Tools-$version-windows-$Arch"

Remove-Item $Out -Recurse -Force -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Path $Out | Out-Null
$Out = (Resolve-Path $Out).Path

Push-Location $app
try {
  rustup target add $triple
  if ($LASTEXITCODE -ne 0) { throw 'rustup target add failed' }
  cargo build --locked --release --target $triple -p vt-app -p vt-cli --features vt-app/license,vt-cli/license
  if ($LASTEXITCODE -ne 0) { throw "cargo build failed ($LASTEXITCODE)" }
} finally { Pop-Location }

$targetDir = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $app 'target' }
$release = Join-Path $targetDir "$triple/release"

# What both the installer and the zip hold.
$stage = Join-Path $Out 'stage/Voltrus Tools'
New-Item -ItemType Directory -Path (Join-Path $stage 'licenses') -Force | Out-Null
Copy-Item (Join-Path $release 'voltrus-tools.exe') $stage
Copy-Item (Join-Path $release 'voltrus.exe') $stage
Copy-Item (Join-Path $app 'packaging/windows/voltrus-tools.ico') $stage
Copy-Item (Join-Path $root 'LICENSE') (Join-Path $stage 'LICENSE.txt')
Copy-Item (Join-Path $app 'NOTICE.md') $stage
Copy-Item (Join-Path $app 'packaging/licenses/*.txt') (Join-Path $stage 'licenses')

# A clean Windows has no Visual C++ runtime: neither program may need it (.cargo/config.toml links it statically).
python (Join-Path $PSScriptRoot 'check-windows-imports.py') (Join-Path $stage 'voltrus-tools.exe') (Join-Path $stage 'voltrus.exe')
if ($LASTEXITCODE -ne 0) { throw 'the programs would not start on a clean Windows (check-windows-imports.py)' }

# Code signing (a no-op with a notice when WINDOWS_SIGN_PROVIDER is unset). The exes are signed before they go into the
# installer and the zip.
$signScript = Join-Path $root 'scripts/sign-windows.ps1'
$signed = (pwsh -NoProfile -File $signScript -Enabled) -eq 'true'
pwsh -NoProfile -File $signScript (Join-Path $stage 'voltrus-tools.exe') (Join-Path $stage 'voltrus.exe')
if ($LASTEXITCODE -ne 0) { throw 'signing the exes failed' }

# Installer.
$makensis = (Get-Command makensis -ErrorAction SilentlyContinue)?.Source
if (-not $makensis) {
  foreach ($candidate in "${env:ProgramFiles(x86)}\NSIS\makensis.exe", "$env:ProgramFiles\NSIS\makensis.exe") {
    if (Test-Path $candidate) { $makensis = $candidate; break }
  }
}
if (-not $makensis) {
  choco install nsis -y --no-progress | Out-Host
  $makensis = "${env:ProgramFiles(x86)}\NSIS\makensis.exe"
  if (-not (Test-Path $makensis)) { throw 'NSIS (makensis) is not installed' }
}
$setup = Join-Path $Out "$name-setup.exe"
$nsisArgs = @('/V2', "/DVERSION=$version", "/DARCH=$Arch", "/DSTAGE=$stage", "/DOUT=$setup")
if ($signed) { $nsisArgs += "/DSIGN_SCRIPT=$signScript" } # signs the uninstaller it writes
& $makensis @nsisArgs (Join-Path $app 'packaging/windows/installer.nsi')
if ($LASTEXITCODE -ne 0) { throw "makensis failed ($LASTEXITCODE)" }
pwsh -NoProfile -File $signScript $setup
if ($LASTEXITCODE -ne 0) { throw 'signing the installer failed' }

# Portable zip.
$signNote = if ($signed) { 'The programs are code-signed by PT Joyo Digitama Solusi.' } else {
  @'
Windows SmartScreen: this build is not code-signed, so Windows may show "Windows protected your PC"
the first time. Choose "More info", then "Run anyway".
'@
}
@"
Voltrus Tools $version for Windows ($Arch), portable

Run "voltrus-tools.exe". Nothing is installed; delete the folder to remove it. The installer
($name-setup.exe) adds a Start menu shortcut and the links the Voltrus sign-in
in the browser needs; with this zip, sign in from an installed copy or use a licence key.

"voltrus.exe" is the command-line tool (voltrus --help).

$signNote

Free for 14 days with everything, then Community (the Modbus, MQTT and OPC UA clients) for good.
Voltrus Tools Pro: https://voltrus.id/voltrus-tools/ (sign in with your Voltrus account, or enter
a licence key). Source code (GPL-3.0-or-later): https://github.com/VoltrusID/voltrus-explorers
"@ | Set-Content -Encoding utf8 (Join-Path $stage 'README.txt')
Compress-Archive -Path $stage -DestinationPath (Join-Path $Out "$name-portable.zip")
Remove-Item (Join-Path $Out 'stage') -Recurse -Force

Get-ChildItem $Out | ForEach-Object { '{0}  {1:N1} MB' -f $_.Name, ($_.Length / 1MB) }

# Checks the Windows build of an explorer app the way a customer meets it. Run on a Windows machine.
#
#   pwsh scripts/smoke-windows.ps1 -Dir build\modbus-poll-windows\x64 -Arch x64 [-LicenseServer]
#   pwsh scripts/smoke-windows.ps1 -App mqtt-explorer -Dir build\mqtt-explorer-windows\x64 -Arch x64 -LicenseServer
#
# 1. portable zip: unpack, run `--smoke` (the app's headless self-test, e.g. Modbus Poll's TCP master and slave on
#    loopback and serial listing, MQTT Explorer's embedded broker and client)
# 2. installer: silent install, run the installed exe with `--smoke`, start the real app and wait for its window
#    (the WebView2 frontend loading proves the bundle), take a screenshot, stop it, silent uninstall
# 3. -LicenseServer: `--smoke-license` asks the live licence server about a made-up key (no real licence is used)
#
# Exits non-zero on the first failed check. Screenshots and logs go to <Dir>\smoke\.
param(
  [string]$App = 'modbus-poll',
  [Parameter(Mandatory)][string]$Dir,
  [ValidateSet('x64', 'arm64')][string]$Arch = 'x64',
  [switch]$LicenseServer
)
$ErrorActionPreference = 'Stop'
$Dir = (Resolve-Path $Dir).Path
$root = Resolve-Path (Join-Path $PSScriptRoot '..')
$tauriDir = Join-Path $root "apps/$App/src-tauri"
$product = (Get-Content (Join-Path $tauriDir 'tauri.conf.json') -Raw | ConvertFrom-Json).productName
# The installer keeps the cargo binary name (modbus_poll.exe); the product name is the shortcut and window title.
$cargoToml = Get-Content (Join-Path $tauriDir 'Cargo.toml') -Raw
if ($cargoToml -notmatch '(?ms)^\[package\][^\[]*?^name\s*=\s*"([^"]+)"') { throw "no package name in apps/$App/src-tauri/Cargo.toml" }
$binName = $Matches[1]
if ($cargoToml -match '(?ms)^\[\[bin\]\][^\[]*?^name\s*=\s*"([^"]+)"') { $binName = $Matches[1] }
$evidence = Join-Path $Dir 'smoke'
New-Item -ItemType Directory -Path $evidence -Force | Out-Null

function Fail($msg) { Write-Host "SMOKE FAILED: $msg"; exit 1 }

function Invoke-Smoke($exe, $flag, $name) {
  $report = Join-Path $evidence "$name.txt"
  Remove-Item $report -ErrorAction SilentlyContinue
  $p = Start-Process -FilePath $exe -ArgumentList $flag, "`"$report`"" -Wait -PassThru
  $text = if (Test-Path $report) { (Get-Content $report -Raw).Trim() } else { '' }
  Write-Host "$name -> exit $($p.ExitCode): $text"
  if ($p.ExitCode -ne 0 -or $text -notmatch 'smoke ok') { Fail "$name ($exe $flag)" }
}

function Save-Screenshot($path) {
  try {
    Add-Type -AssemblyName System.Windows.Forms, System.Drawing
    $bounds = [System.Windows.Forms.SystemInformation]::VirtualScreen
    $bmp = New-Object System.Drawing.Bitmap $bounds.Width, $bounds.Height
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.CopyFromScreen($bounds.Location, [System.Drawing.Point]::Empty, $bounds.Size)
    $bmp.Save($path, [System.Drawing.Imaging.ImageFormat]::Png)
    $g.Dispose(); $bmp.Dispose()
  } catch { Write-Host "no screenshot: $_" }
}

$zip = Get-ChildItem $Dir -Filter "*-windows-$Arch-portable.zip" | Select-Object -First 1
$setup = Get-ChildItem $Dir -Filter "*-windows-$Arch-setup.exe" | Select-Object -First 1
if (-not $zip) { Fail "no portable zip in $Dir" }
if (-not $setup) { Fail "no installer in $Dir" }

# 1. Portable
$unpacked = Join-Path $env:RUNNER_TEMP "$App-portable-$Arch"
if (-not $env:RUNNER_TEMP) { $unpacked = Join-Path $env:TEMP "$App-portable-$Arch" }
Remove-Item $unpacked -Recurse -Force -ErrorAction SilentlyContinue
Expand-Archive $zip.FullName -DestinationPath $unpacked
$portableExe = Join-Path $unpacked "$product/$product.exe"
if (-not (Test-Path $portableExe)) { Fail "portable zip has no '$product/$product.exe'" }
foreach ($f in 'README.txt', 'LICENSE') { if (-not (Test-Path (Join-Path $unpacked "$product/$f"))) { Fail "portable zip has no $f" } }
Invoke-Smoke $portableExe '--smoke' 'portable-smoke'
Write-Host ("portable exe version: " + (Get-Item $portableExe).VersionInfo.ProductVersion)

# 2. Installer
$install = Start-Process -FilePath $setup.FullName -ArgumentList '/S' -Wait -PassThru
if ($install.ExitCode -ne 0) { Fail "installer exit code $($install.ExitCode)" }
# The per-user NSIS installer goes to %LOCALAPPDATA%\Programs\<product>; fall back to the uninstall registry entry.
$installDir = $null
foreach ($candidate in @((Join-Path $env:LOCALAPPDATA "Programs\$product"), (Join-Path $env:LOCALAPPDATA $product))) {
  if (Test-Path $candidate) { $installDir = $candidate; break }
}
if (-not $installDir) {
  $entry = Get-ChildItem 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall' -ErrorAction SilentlyContinue |
    ForEach-Object { Get-ItemProperty $_.PSPath } | Where-Object { $_.DisplayName -like "$product*" } | Select-Object -First 1
  if ($entry -and $entry.InstallLocation) { $installDir = $entry.InstallLocation.Trim('"') }
}
if (-not $installDir) {
  Get-ChildItem $env:LOCALAPPDATA -Directory | ForEach-Object { Write-Host "LOCALAPPDATA: $($_.Name)" }
  Fail "could not find where the installer put $product"
}
Write-Host "install dir: $installDir"
Get-ChildItem $installDir | ForEach-Object { Write-Host "installed: $($_.Name)" }
$installed = Join-Path $installDir "$binName.exe"
if (-not (Test-Path $installed)) { Fail "installer did not create $installed" }
Invoke-Smoke $installed '--smoke' 'installed-smoke'
if ($LicenseServer) { Invoke-Smoke $installed '--smoke-license' 'installed-license-smoke' }

# $proc, not $app: PowerShell names ignore case, so $app would be the [string] -App parameter.
$proc = Start-Process -FilePath $installed -PassThru
$window = $null
for ($i = 0; $i -lt 40 -and -not $window; $i++) {
  Start-Sleep -Seconds 1
  $proc.Refresh()
  if ($proc.HasExited) { Fail "the app exited with code $($proc.ExitCode) before showing a window" }
  if ($proc.MainWindowHandle -ne 0 -and $proc.MainWindowTitle) { $window = $proc.MainWindowTitle }
}
if (-not $window) { Fail 'the app showed no window within 40 s' }
Write-Host "window title: $window"
Start-Sleep -Seconds 8   # let WebView2 load the frontend
$proc.Refresh()
if ($proc.HasExited) { Fail "the app exited with code $($proc.ExitCode) while loading" }
$webview = @(Get-Process msedgewebview2 -ErrorAction SilentlyContinue).Count
Write-Host "msedgewebview2 processes: $webview"
if ($webview -lt 1) { Fail 'WebView2 never started' }
Save-Screenshot (Join-Path $evidence "app-$Arch.png")
Stop-Process -Id $proc.Id -Force

$uninstaller = Get-ChildItem $installDir -Filter 'uninstall*.exe' | Select-Object -First 1
if (-not $uninstaller) { Fail 'no uninstaller was installed' }
$un = Start-Process -FilePath $uninstaller.FullName -ArgumentList '/S' -Wait -PassThru
Start-Sleep -Seconds 3
if (Test-Path $installed) { Fail "uninstaller left $binName.exe behind" }
Write-Host 'SMOKE OK'

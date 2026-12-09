# Checks the Windows download of Voltrus Tools the way a customer meets it, on a Windows machine (CI: release.yml
# windows smoke jobs, and the voltrus-tools.yml windows job on full runs).
#
#   pwsh apps/voltrus-tools/scripts/smoke-windows.ps1 -Dir build\voltrus-tools-windows\x64 -Arch x64
#
# 1. Portable zip: unpack; `voltrus-tools.exe --version` and `voltrus.exe --version` say this version.
# 2. Installer, silent (/S): files, Start menu shortcut, "Installed apps" entry and both link schemes in the registry.
# 3. The installed app starts and shows its window (a fresh user: the licence-key build's first screen); a
#    `voltrus-voltrus-tools:` link opened through Windows reaches that instance instead of starting a second one.
# 4. "Try demo" in the app (`--demo try-demo`: the demo line's simulators and clients on this computer, its watch
#    list), and headless through the command-line tool (`voltrus demo`): all 9 watched points turn good.
# 5. Silent uninstall: files, shortcut, registry entries gone.
#
# Exits non-zero on the first failed check. Screenshots and logs go to <Dir>\smoke\.
param(
  [Parameter(Mandatory)][string]$Dir,
  [ValidateSet('x64', 'arm64')][string]$Arch = 'x64'
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$Dir = (Resolve-Path $Dir).Path
$evidence = Join-Path $Dir 'smoke'
New-Item -ItemType Directory -Path $evidence -Force | Out-Null

function Fail($msg) { Write-Host "SMOKE FAILED: $msg"; exit 1 }

Add-Type -AssemblyName System.Drawing, System.Windows.Forms
Add-Type @'
using System;
using System.Runtime.InteropServices;
public static class VtSmokeWindow {
    [StructLayout(LayoutKind.Sequential)]
    public struct Rect { public int Left, Top, Right, Bottom; }
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr hwnd, out Rect rect);
    [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr hwnd, IntPtr hdc, uint flags);
}
'@
try { Set-DisplayResolution -Width 1920 -Height 1080 -Force -ErrorAction Stop } catch { Write-Host "display resolution unchanged: $_" }

function Save-Window([IntPtr]$hwnd, [string]$path) {
  $rect = New-Object VtSmokeWindow+Rect
  [void][VtSmokeWindow]::GetWindowRect($hwnd, [ref]$rect)
  $width = [Math]::Max(1, $rect.Right - $rect.Left)
  $height = [Math]::Max(1, $rect.Bottom - $rect.Top)
  $bitmap = New-Object System.Drawing.Bitmap $width, $height
  $graphics = [System.Drawing.Graphics]::FromImage($bitmap)
  $hdc = $graphics.GetHdc()
  # PW_RENDERFULLCONTENT: includes the DirectComposition content gpui draws.
  [void][VtSmokeWindow]::PrintWindow($hwnd, $hdc, 2)
  $graphics.ReleaseHdc($hdc)
  $graphics.Dispose()
  $bitmap.Save($path, [System.Drawing.Imaging.ImageFormat]::Png)
  $bitmap.Dispose()
  Write-Host "screenshot $path (${width}x${height})"
}

# Runs `exe args`, returns its standard output (a GUI exe writes there when it is redirected).
function Get-Output([string]$exe, [string[]]$arguments, [string]$name, [int]$timeoutSec = 60) {
  $out = Join-Path $evidence "$name.out.txt"
  $err = Join-Path $evidence "$name.err.txt"
  $p = Start-Process -FilePath $exe -ArgumentList $arguments -PassThru -NoNewWindow `
    -RedirectStandardOutput $out -RedirectStandardError $err
  if (-not $p.WaitForExit($timeoutSec * 1000)) { Stop-Process -Id $p.Id -Force; Fail "$name did not finish in $timeoutSec s" }
  $text = (Get-Content $out -Raw -ErrorAction SilentlyContinue) + ''
  Write-Host "$name -> exit $($p.ExitCode): $($text.Trim())"
  if ($p.ExitCode -ne 0) { Fail "$name exited with $($p.ExitCode): $(Get-Content $err -Raw -ErrorAction SilentlyContinue)" }
  return $text
}

function Get-AppProcesses { @(Get-Process voltrus-tools -ErrorAction SilentlyContinue) }

function Wait-Window([System.Diagnostics.Process]$p, [string]$what) {
  for ($i = 0; $i -lt 60; $i++) {
    Start-Sleep -Seconds 1
    $p.Refresh()
    if ($p.HasExited) { Fail "$what exited with code $($p.ExitCode) before showing a window" }
    if ($p.MainWindowHandle -ne [IntPtr]::Zero -and $p.MainWindowTitle) { return $p.MainWindowHandle }
  }
  Fail "$what showed no window within 60 s"
}

$zip = Get-ChildItem $Dir -Filter "Voltrus-Tools-*-windows-$Arch-portable.zip" | Select-Object -First 1
$setup = Get-ChildItem $Dir -Filter "Voltrus-Tools-*-windows-$Arch-setup.exe" | Select-Object -First 1
if (-not $zip) { Fail "no portable zip in $Dir" }
if (-not $setup) { Fail "no installer in $Dir" }
if ($setup.Name -notmatch '^Voltrus-Tools-(\d+\.\d+\.\d+)-windows-') { Fail "no version in $($setup.Name)" }
$version = $Matches[1]
$expected = "Voltrus Tools $version"

# 1. Portable
$temp = if ($env:RUNNER_TEMP) { $env:RUNNER_TEMP } else { $env:TEMP }
$unpacked = Join-Path $temp "voltrus-tools-portable-$Arch"
Remove-Item $unpacked -Recurse -Force -ErrorAction SilentlyContinue
Expand-Archive $zip.FullName -DestinationPath $unpacked
$portable = Join-Path $unpacked 'Voltrus Tools'
foreach ($f in 'voltrus-tools.exe', 'voltrus.exe', 'README.txt', 'LICENSE.txt', 'NOTICE.md', 'licenses') {
  if (-not (Test-Path (Join-Path $portable $f))) { Fail "portable zip has no 'Voltrus Tools\$f'" }
}
$text = Get-Output (Join-Path $portable 'voltrus-tools.exe') @('--version') 'portable-version'
if ($text.Trim() -ne $expected) { Fail "portable voltrus-tools.exe --version said '$($text.Trim())', not '$expected'" }
$text = Get-Output (Join-Path $portable 'voltrus.exe') @('--version') 'portable-cli-version'
if ($text -notmatch [regex]::Escape($version)) { Fail "portable voltrus.exe --version said '$($text.Trim())'" }

# 2. Installer
$install = Start-Process -FilePath $setup.FullName -ArgumentList '/S' -Wait -PassThru
if ($install.ExitCode -ne 0) { Fail "installer exit code $($install.ExitCode)" }
$installDir = Join-Path $env:LOCALAPPDATA 'Programs\Voltrus Tools'
$installed = Join-Path $installDir 'voltrus-tools.exe'
foreach ($f in 'voltrus-tools.exe', 'voltrus.exe', 'uninstall.exe', 'LICENSE.txt', 'NOTICE.md', 'licenses') {
  if (-not (Test-Path (Join-Path $installDir $f))) { Fail "the installer did not create $installDir\$f" }
}
$shortcut = Join-Path ([Environment]::GetFolderPath('Programs')) 'Voltrus Tools.lnk'
if (-not (Test-Path $shortcut)) { Fail "no Start menu shortcut at $shortcut" }
$entry = Get-ItemProperty 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\id.voltrus.tools' -ErrorAction SilentlyContinue
if (-not $entry -or $entry.DisplayVersion -ne $version) { Fail "no Installed apps entry for $version" }
foreach ($scheme in 'voltrus-voltrus-tools', 'voltrus-tools') {
  $command = (Get-ItemProperty "HKCU:\Software\Classes\$scheme\shell\open\command" -ErrorAction SilentlyContinue).'(default)'
  if ($command -ne "`"$installed`" `"%1`"") { Fail "${scheme}: is registered as '$command'" }
}
Write-Host "installed in $installDir; shortcut, uninstall entry and link schemes present"
$text = Get-Output $installed @('--version') 'installed-version'
if ($text.Trim() -ne $expected) { Fail "installed --version said '$($text.Trim())'" }

# 3. The installed app, as a new user meets it, and a link to it.
$app = Start-Process -FilePath $installed -PassThru
$hwnd = Wait-Window $app 'the installed app'
Start-Sleep -Seconds 6
$app.Refresh()
if ($app.HasExited) { Fail "the app exited with code $($app.ExitCode) after its window opened" }
Write-Host "window: $($app.MainWindowTitle)"
Save-Window $app.MainWindowHandle (Join-Path $evidence "app-$Arch.png")
Start-Process 'voltrus-voltrus-tools://connect?check=nsis'
Start-Sleep -Seconds 5
$running = @(Get-AppProcesses)
if ($running.Count -ne 1) { Fail "after a link: $($running.Count) voltrus-tools processes, expected the one running" }
Write-Host 'a voltrus-voltrus-tools: link went to the running instance'
Stop-Process -Id $app.Id -Force
Start-Sleep -Seconds 1

# 4. Try demo: in the app, then headless.
$demo = Start-Process -FilePath $installed -ArgumentList '--demo', 'try-demo' -PassThru
$null = Wait-Window $demo 'Try demo'
Start-Sleep -Seconds 12
$demo.Refresh()
if ($demo.HasExited) { Fail "Try demo exited with code $($demo.ExitCode)" }
Save-Window $demo.MainWindowHandle (Join-Path $evidence "try-demo-$Arch.png")
Stop-Process -Id $demo.Id -Force
Start-Sleep -Seconds 1
# Headless: every watched point of the demo line turns good (`--until-live` stops it then).
$text = Get-Output (Join-Path $installDir 'voltrus.exe') @('demo', '--seconds', '120', '--until-live', '--refresh', '500', '-o', 'ndjson') 'cli-demo' 180
$last = ($text -split "`n" | Where-Object { $_.StartsWith('{') } | Select-Object -Last 1)
if (-not $last) { Fail 'voltrus demo printed no watch list' }
$rows = @(($last | ConvertFrom-Json).rows)
$good = @($rows | Where-Object { $_.quality -eq 'Good' }).Count
Write-Host "voltrus demo: $good of $($rows.Count) watched points good"
if ($rows.Count -ne 9 -or $good -ne 9) { Fail "voltrus demo: $good of $($rows.Count) points good, expected 9 of 9" }

# 5. Uninstaller
$un = Start-Process -FilePath (Join-Path $installDir 'uninstall.exe') -ArgumentList '/S' -Wait -PassThru
if ($un.ExitCode -ne 0) { Fail "uninstaller exit code $($un.ExitCode)" }
# The NSIS uninstaller copies itself to the temporary folder and returns before that copy is done.
for ($i = 0; $i -lt 30 -and (Test-Path $installed); $i++) { Start-Sleep -Seconds 1 }
if (Test-Path $installed) { Fail 'the uninstaller left voltrus-tools.exe behind' }
if (Test-Path $shortcut) { Fail 'the uninstaller left the Start menu shortcut' }
if (Test-Path 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\id.voltrus.tools') { Fail 'the uninstall entry is still there' }
foreach ($scheme in 'voltrus-voltrus-tools', 'voltrus-tools') {
  if (Test-Path "HKCU:\Software\Classes\$scheme") { Fail "the ${scheme} scheme is still registered" }
}
Write-Host 'SMOKE OK'

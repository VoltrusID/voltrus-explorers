# Checks the test-signed Microsoft Store bundle of Modbus Poll the way a Store customer meets it, and takes the Store
# screenshots. Run on a Windows machine (GitHub's windows-latest and windows-11-arm runners) with the `sideload`
# folder of scripts/build-msix-modbus-poll.ps1 -TestSign.
#
#   pwsh scripts/smoke-msix-modbus-poll.ps1 -Dir sideload -Arch x64 [-Screenshots build/modbus-poll-msstore/screenshots]
#
# 1. trusts the throwaway certificate and installs the bundle (Windows picks the package for this machine)
# 2. runs `modbus-poll --smoke` through the package's app execution alias (TCP master and slave on loopback,
#    serial port listing) inside the package
# 3. starts the app from its Start menu entry (shell:AppsFolder), waits for its window and WebView2, stops it
# 4. -Screenshots: starts `modbus-poll --demo <scenario>` (a simulated power meter on loopback, the master polling
#    it) for each Store screenshot and captures the window; at least 3 must be 1366 x 768 or larger
# 5. uninstalls it
#
# Exits non-zero on the first failed check. Logs and a desktop capture of step 3 go to <Dir>\smoke\.
param(
  [Parameter(Mandatory)][string]$Dir,
  [ValidateSet('x64', 'arm64')][string]$Arch = 'x64',
  [string]$Screenshots
)
$ErrorActionPreference = 'Stop'
$Dir = (Resolve-Path $Dir).Path
$evidence = New-Item -ItemType Directory -Path (Join-Path $Dir 'smoke') -Force
function Fail($msg) { Write-Host "SMOKE FAILED: $msg"; exit 1 }

Add-Type -AssemblyName System.Drawing, System.Windows.Forms
Add-Type @'
using System;
using System.Runtime.InteropServices;
public static class MpWindow {
    [StructLayout(LayoutKind.Sequential)]
    public struct Rect { public int Left, Top, Right, Bottom; }
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr hwnd, out Rect rect);
    [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr hwnd, IntPtr hdc, uint flags);
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr hwnd);
}
'@

function Save-Screen([string]$path) {
  $bounds = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
  $bmp = New-Object System.Drawing.Bitmap $bounds.Width, $bounds.Height
  $g = [System.Drawing.Graphics]::FromImage($bmp)
  $g.CopyFromScreen($bounds.Location, [System.Drawing.Point]::Empty, $bounds.Size)
  $g.Dispose()
  $bmp.Save($path, [System.Drawing.Imaging.ImageFormat]::Png)
  $bmp.Dispose()
}

# The window as Windows composes it (PW_RENDERFULLCONTENT includes WebView2's DirectComposition content).
function Save-Window([IntPtr]$hwnd, [string]$path) {
  $rect = New-Object MpWindow+Rect
  [void][MpWindow]::GetWindowRect($hwnd, [ref]$rect)
  $width = $rect.Right - $rect.Left
  $height = $rect.Bottom - $rect.Top
  $bmp = New-Object System.Drawing.Bitmap $width, $height
  $g = [System.Drawing.Graphics]::FromImage($bmp)
  $hdc = $g.GetHdc()
  $ok = [MpWindow]::PrintWindow($hwnd, $hdc, 2)
  $g.ReleaseHdc($hdc)
  $g.Dispose()
  $bmp.Save($path, [System.Drawing.Imaging.ImageFormat]::Png)
  $bmp.Dispose()
  return @{ Width = $width; Height = $height; Ok = $ok }
}

# The package's process with a window, started by $start; $null if none appeared within 40 s.
function Wait-AppWindow {
  for ($i = 0; $i -lt 80; $i++) {
    Start-Sleep -Milliseconds 500
    $p = Get-Process ModbusPoll -ErrorAction SilentlyContinue | Where-Object { $_.MainWindowHandle -ne 0 } | Select-Object -First 1
    if ($p) { return $p }
  }
  return $null
}

function Stop-App {
  Get-Process ModbusPoll -ErrorAction SilentlyContinue | Stop-Process -Force
  for ($i = 0; $i -lt 20 -and (Get-Process ModbusPoll -ErrorAction SilentlyContinue); $i++) { Start-Sleep -Milliseconds 500 }
}

# 1. Install
$cer = Get-ChildItem $Dir -Filter '*.cer' | Select-Object -First 1
$bundle = Get-ChildItem $Dir -Filter '*.msixbundle' | Select-Object -First 1
if (-not $cer) { Fail "no .cer in $Dir" }
if (-not $bundle) { Fail "no .msixbundle in $Dir" }
Import-Certificate -FilePath $cer.FullName -CertStoreLocation Cert:\LocalMachine\TrustedPeople | Out-Null
Add-AppxPackage -Path $bundle.FullName
$identity = if ($env:MSIX_IDENTITY_NAME_MODBUS_POLL) { $env:MSIX_IDENTITY_NAME_MODBUS_POLL } else { 'PartnerCenter.IdentityName.VoltrusModbusPoll' }
$package = Get-AppxPackage -Name $identity
if (-not $package) { Fail "package $identity did not install" }
$want = if ($Arch -eq 'arm64') { 'Arm64' } else { 'X64' }
if ("$($package.Architecture)" -ne $want) { Fail "installed $($package.Architecture), expected $want" }
Write-Host "installed $($package.PackageFullName) at $($package.InstallLocation)"

# 2. Self-test inside the package, through the alias
$alias = Join-Path $env:LOCALAPPDATA 'Microsoft\WindowsApps\modbus-poll.exe'
if (-not (Test-Path $alias)) { Fail "no app execution alias $alias" }
$report = Join-Path $evidence 'msix-smoke.txt'
$p = Start-Process -FilePath $alias -ArgumentList '--smoke', "`"$report`"" -Wait -PassThru
$text = if (Test-Path $report) { (Get-Content $report -Raw).Trim() } else { '' }
Write-Host "msix --smoke -> exit $($p.ExitCode): $text"
if ($p.ExitCode -ne 0 -or $text -notmatch 'smoke ok') { Fail 'modbus-poll --smoke' }

# 3. Start it the way the Start menu does
Start-Process "shell:AppsFolder\$($package.PackageFamilyName)!ModbusPoll"
$proc = Wait-AppWindow
if (-not $proc) { Fail 'the app showed no window within 40 s' }
if ($proc.Path -notlike "$($package.InstallLocation)*") { Fail "the running app is $($proc.Path), not the package's" }
Write-Host "window title: $($proc.MainWindowTitle)"
Start-Sleep -Seconds 8   # let WebView2 load the frontend
$proc.Refresh()
if ($proc.HasExited) { Fail "the app exited with code $($proc.ExitCode) while loading" }
$webview = @(Get-Process msedgewebview2 -ErrorAction SilentlyContinue).Count
Write-Host "msedgewebview2 processes: $webview"
if ($webview -lt 1) { Fail 'WebView2 never started' }
Save-Screen (Join-Path $evidence "msix-$Arch.png")
Stop-App

# 4. Store screenshots
if ($Screenshots) {
  New-Item -ItemType Directory -Force $Screenshots | Out-Null
  $Screenshots = (Resolve-Path $Screenshots).Path
  # The runner's desktop is small; the 1440 x 900 demo window needs a bigger one.
  try { Set-DisplayResolution -Width 1920 -Height 1080 -Force -ErrorAction Stop } catch { Write-Host "display resolution unchanged: $_" }
  $screen = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
  Write-Host "screen $($screen.Width)x$($screen.Height)"
  $good = 0
  $n = 0
  foreach ($scenario in 'polling', 'trend', 'traffic', 'slave') {
    $n++
    Start-Process -FilePath $alias -ArgumentList '--demo', $scenario
    $proc = Wait-AppWindow
    if (-not $proc) { Write-Host "::warning::${scenario}: no window"; Stop-App; continue }
    [void][MpWindow]::SetForegroundWindow($proc.MainWindowHandle)
    # Let the slave start, the master connect and values (or the trend) build up.
    Start-Sleep -Seconds $(if ($scenario -eq 'trend') { 25 } else { 10 })
    $file = Join-Path $Screenshots ("{0:D2}-{1}.png" -f $n, $scenario)
    $shot = Save-Window $proc.MainWindowHandle $file
    Save-Screen (Join-Path $Screenshots ("desktop-{0:D2}-{1}.png" -f $n, $scenario))
    $size = "$($shot.Width)x$($shot.Height)"
    Write-Host "captured $scenario ($size, PrintWindow $($shot.Ok))"
    if ($shot.Width -ge 1366 -and $shot.Height -ge 768) { $good++ } else { Write-Host "::warning::${scenario}: $size is below the Store's 1366x768" }
    Stop-App
  }
  if ($good -lt 3) { Fail "only $good screenshots of 1366x768 or larger" }
}

# 5. Uninstall
Remove-AppxPackage -Package $package.PackageFullName
if (Get-AppxPackage -Name $identity) { Fail 'the package is still installed after Remove-AppxPackage' }
Write-Host 'SMOKE OK: installs, self-tests, starts from the Start menu entry, uninstalls'

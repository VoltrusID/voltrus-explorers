# Launch the app once per demo scenario and capture its window, so the
# Windows build's fonts, title bar and layout can be reviewed without a
# Windows machine. Run it on a build without `license` or `store` (the
# demos and licence previews are source-build tools). Usage: scripts/screenshots-windows.ps1 <exe> <output dir>
param(
    [Parameter(Mandatory = $true)][string]$Exe,
    [Parameter(Mandatory = $true)][string]$Out
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

Add-Type -AssemblyName System.Drawing
Add-Type @'
using System;
using System.Runtime.InteropServices;
public static class VtWindow {
    [StructLayout(LayoutKind.Sequential)]
    public struct Rect { public int Left, Top, Right, Bottom; }
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr hwnd, out Rect rect);
    [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr hwnd, IntPtr hdc, uint flags);
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr hwnd);
    [DllImport("user32.dll")] public static extern uint GetDpiForWindow(IntPtr hwnd);
}
'@

New-Item -ItemType Directory -Force $Out | Out-Null
$Out = (Resolve-Path $Out).Path

# The runner's desktop is small; a bigger one fits the 1440x900 window.
try { Set-DisplayResolution -Width 1920 -Height 1080 -Force -ErrorAction Stop } catch { Write-Host "display resolution unchanged: $_" }
Add-Type -AssemblyName System.Windows.Forms
$bounds = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
Write-Host "screen $($bounds.Width)x$($bounds.Height)"

function Save-Window([IntPtr]$hwnd, [string]$path) {
    $rect = New-Object VtWindow+Rect
    [void][VtWindow]::GetWindowRect($hwnd, [ref]$rect)
    $width = $rect.Right - $rect.Left
    $height = $rect.Bottom - $rect.Top
    $bitmap = New-Object System.Drawing.Bitmap $width, $height
    $graphics = [System.Drawing.Graphics]::FromImage($bitmap)
    $hdc = $graphics.GetHdc()
    # PW_RENDERFULLCONTENT: includes DirectComposition content, as gpui draws.
    $ok = [VtWindow]::PrintWindow($hwnd, $hdc, 2)
    $graphics.ReleaseHdc($hdc)
    $graphics.Dispose()
    $bitmap.Save($path, [System.Drawing.Imaging.ImageFormat]::Png)
    $bitmap.Dispose()
    return "${width}x${height}, dpi $([VtWindow]::GetDpiForWindow($hwnd)), PrintWindow $ok"
}

function Save-Screen([string]$path) {
    $bitmap = New-Object System.Drawing.Bitmap $bounds.Width, $bounds.Height
    $graphics = [System.Drawing.Graphics]::FromImage($bitmap)
    $graphics.CopyFromScreen($bounds.Location, [System.Drawing.Point]::Empty, $bounds.Size)
    $graphics.Dispose()
    $bitmap.Save($path, [System.Drawing.Imaging.ImageFormat]::Png)
    $bitmap.Dispose()
}

$failed = 0
$runs = @(
    @('welcome', '--demo', 'welcome'),
    @('points', '--demo', 'points'),
    @('trend', '--demo', 'trend'),
    @('traffic', '--demo', 'traffic'),
    @('editor', '--demo', 'editor'),
    @('palette', '--demo', 'palette'),
    @('light', '--demo', 'light'),
    @('mqtt-points', '--demo', 'mqtt-points'),
    @('new-simulator-small', '--demo', 'new-simulator-small'),
    @('toast-long', '--demo', 'toast-long'),
    @('settings', '--demo', 'settings'),
    @('palette-ai', '--demo', 'palette-ai'),
    @('licence-trial', '--licence-preview', 'trial')
)
foreach ($run in $runs) {
    $name = $run[0]
    $process = Start-Process -FilePath $Exe -ArgumentList $run[1], $run[2] -PassThru
    $hwnd = [IntPtr]::Zero
    for ($i = 0; $i -lt 60 -and $hwnd -eq [IntPtr]::Zero; $i++) {
        Start-Sleep -Milliseconds 500
        $process.Refresh()
        if ($process.HasExited) { break }
        $hwnd = $process.MainWindowHandle
    }
    if ($hwnd -eq [IntPtr]::Zero) {
        Write-Host "::warning::${name}: no window appeared (exited: $($process.HasExited))"
        $failed++
    } else {
        [void][VtWindow]::SetForegroundWindow($hwnd)
        # Let sessions connect and data flow.
        if ($name -eq 'trend') { Start-Sleep -Seconds 20 } else { Start-Sleep -Seconds 6 }
        $info = Save-Window $hwnd (Join-Path $Out "$name.png")
        Write-Host "captured $name ($info)"
        if ($name -eq 'points') { Save-Screen (Join-Path $Out 'points-desktop.png') }
    }
    if (-not $process.HasExited) { Stop-Process -Id $process.Id -Force }
}
if ($failed -gt 0) { exit 1 }

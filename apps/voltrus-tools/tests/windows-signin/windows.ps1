# Signs in to Voltrus Tools Pro on Windows the way a customer does, on a GitHub-hosted runner
# (.github/workflows/voltrus-tools-windows-signin.yml). Each step passes or fails on its own and leaves a screenshot:
#
#   1 install   the latest NSIS installer from dl-voltrus-tools.voltrus.id, silently
#   2 launch    the first launch is Community ("Community · Try Pro free"), with no Voltrus session stored
#   3 sign-in   Sign in in the Pro sheet opens the console's authorize page (caught instead of a browser); the
#               console part (console.mjs) signs in and presses Allow; the voltrus-voltrus-tools://connect redirect
#               is handed to the running app as `voltrus-tools.exe <url>` (the named pipe); the sheet then says
#               "Signed in as <email>" and the session is in Credential Manager
#   4 pro       the Pro-only S7 demo starts its simulator (a port in 1102-1199 listening)
#   5 restart   quit, start again: still signed in and Pro
#   6 sign-out  back to Community; the session's Credential Manager items and app-data account files are gone
#
# The app is driven with the keyboard (Ctrl+K palette) and, for the two buttons that have no shortcut (Sign in,
# Sign out), a mouse click where the Windows OCR engine reads the button's label. The password never reaches this
# script's screen: the browser is a headless Chromium in console.mjs. Before it returns, the script deletes the
# app's account items from Credential Manager and its account files, and kills the app processes it started.
#
#   pwsh windows.ps1 -Evidence <dir> -Work <dir> -Arch x64|arm64 -ConsoleScript <dir>\console.mjs [-Probe]
#
# -Probe stops after the authorize URL is caught (no credentials needed). Exits 1 when a step failed.
param(
  [Parameter(Mandatory)][string]$Evidence,
  [Parameter(Mandatory)][string]$Work,
  [ValidateSet('x64', 'arm64')][string]$Arch = 'x64',
  [string]$ConsoleScript,
  [switch]$Probe
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
New-Item -ItemType Directory -Force $Evidence, $Work | Out-Null
$Evidence = (Resolve-Path $Evidence).Path
$Work = (Resolve-Path $Work).Path
$here = $PSScriptRoot

$Service = 'com.joyodigitama.voltrus-tools.connect'
$InstallDir = Join-Path $env:LOCALAPPDATA 'Programs\Voltrus Tools'
$Exe = Join-Path $InstallDir 'voltrus-tools.exe'
$DataDir = Join-Path $env:APPDATA 'Voltrus Tools'
$Email = $env:APPREVIEW_EMAIL

Add-Type -AssemblyName System.Drawing, System.Windows.Forms
Add-Type @'
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
public static class VtWin {
    [StructLayout(LayoutKind.Sequential)]
    public struct Rect { public int Left, Top, Right, Bottom; }
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr hwnd, out Rect rect);
    [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr hwnd, IntPtr hdc, uint flags);
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr hwnd);
    [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr hwnd, int cmd);
    [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr hwnd, IntPtr after, int x, int y, int cx, int cy, uint flags);
    [DllImport("user32.dll")] public static extern uint GetDpiForWindow(IntPtr hwnd);
    [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
    [DllImport("user32.dll")] public static extern void mouse_event(uint flags, int dx, int dy, uint data, UIntPtr extra);
    [DllImport("user32.dll")] public static extern void keybd_event(byte vk, byte scan, uint flags, UIntPtr extra);
    [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
    [DllImport("user32.dll")] public static extern bool BringWindowToTop(IntPtr hwnd);
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr hwnd, IntPtr pid);
    [DllImport("kernel32.dll")] public static extern uint GetCurrentThreadId();
    [DllImport("user32.dll")] public static extern bool AttachThreadInput(uint from, uint to, bool attach);
    [DllImport("user32.dll")] public static extern bool PostMessageW(IntPtr hwnd, uint msg, IntPtr wparam, IntPtr lparam);
    [StructLayout(LayoutKind.Sequential)] public struct Pt { public int X, Y; }
    [DllImport("user32.dll")] public static extern bool ScreenToClient(IntPtr hwnd, ref Pt point);

    // A left click at a screen point, as the window's own mouse messages.
    public static void PostClick(IntPtr hwnd, int x, int y) {
        var p = new Pt { X = x, Y = y };
        ScreenToClient(hwnd, ref p);
        IntPtr l = (IntPtr)(((p.Y & 0xFFFF) << 16) | (p.X & 0xFFFF));
        PostMessageW(hwnd, 0x0200, IntPtr.Zero, l);
        System.Threading.Thread.Sleep(60);
        PostMessageW(hwnd, 0x0201, (IntPtr)1, l);
        System.Threading.Thread.Sleep(60);
        PostMessageW(hwnd, 0x0202, IntPtr.Zero, l);
    }
    // A key without modifiers (Enter, Escape) as WM_KEYDOWN / WM_KEYUP.
    public static void PostKey(IntPtr hwnd, int vk, int scan) {
        PostMessageW(hwnd, 0x0100, (IntPtr)vk, (IntPtr)(1 | (scan << 16)));
        System.Threading.Thread.Sleep(40);
        PostMessageW(hwnd, 0x0101, (IntPtr)vk, (IntPtr)unchecked((int)(1 | (scan << 16) | 0xC0000000)));
    }
    public static void PostText(IntPtr hwnd, string text) {
        foreach (char c in text) { PostMessageW(hwnd, 0x0102, (IntPtr)c, (IntPtr)1); System.Threading.Thread.Sleep(30); }
    }

    // Brings `hwnd` to the front by sharing input with the thread that has the foreground.
    public static bool Front(IntPtr hwnd) {
        IntPtr fg = GetForegroundWindow();
        uint me = GetCurrentThreadId();
        uint other = fg == IntPtr.Zero ? 0 : GetWindowThreadProcessId(fg, IntPtr.Zero);
        uint target = GetWindowThreadProcessId(hwnd, IntPtr.Zero);
        if (other != 0 && other != me) AttachThreadInput(me, other, true);
        if (target != me) AttachThreadInput(me, target, true);
        ShowWindow(hwnd, 9);
        BringWindowToTop(hwnd);
        SetForegroundWindow(hwnd);
        if (other != 0 && other != me) AttachThreadInput(me, other, false);
        if (target != me) AttachThreadInput(me, target, false);
        return GetForegroundWindow() == hwnd;
    }

    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    struct DevMode {
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 32)] public string dmDeviceName;
        public short dmSpecVersion, dmDriverVersion, dmSize, dmDriverExtra;
        public int dmFields, dmPositionX, dmPositionY, dmDisplayOrientation, dmDisplayFixedOutput;
        public short dmColor, dmDuplex, dmYResolution, dmTTOption, dmCollate;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 32)] public string dmFormName;
        public short dmLogPixels;
        public int dmBitsPerPel, dmPelsWidth, dmPelsHeight, dmDisplayFlags, dmDisplayFrequency;
        public int dmICMMethod, dmICMIntent, dmMediaType, dmDitherType, dmReserved1, dmReserved2, dmPanningWidth, dmPanningHeight;
    }
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern bool EnumDisplaySettings(string device, int mode, ref DevMode dm);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int ChangeDisplaySettings(ref DevMode dm, int flags);

    // Sets the primary display to width x height; returns ChangeDisplaySettings' answer (0: done).
    public static int Resolution(int width, int height) {
        var dm = new DevMode();
        dm.dmSize = (short)Marshal.SizeOf(typeof(DevMode));
        if (!EnumDisplaySettings(null, -1, ref dm)) return -100;
        if (dm.dmPelsWidth == width && dm.dmPelsHeight == height) return 0;
        dm.dmPelsWidth = width; dm.dmPelsHeight = height;
        dm.dmFields = 0x80000 | 0x100000;
        return ChangeDisplaySettings(ref dm, 0);
    }

    [DllImport("advapi32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    static extern bool CredEnumerateW(string filter, int flags, out int count, out IntPtr creds);
    [DllImport("advapi32.dll")] static extern void CredFree(IntPtr buffer);
    [DllImport("advapi32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    public static extern bool CredDeleteW(string target, int type, int flags);

    // Target names (and types) of the generic credentials matching `filter`: names only, never the secrets.
    public static List<KeyValuePair<string, int>> Credentials(string filter) {
        var found = new List<KeyValuePair<string, int>>();
        int count; IntPtr list;
        if (!CredEnumerateW(filter, 0, out count, out list)) return found;
        try {
            for (int i = 0; i < count; i++) {
                IntPtr cred = Marshal.ReadIntPtr(list, i * IntPtr.Size);
                int type = Marshal.ReadInt32(cred, 4);
                string target = Marshal.PtrToStringUni(Marshal.ReadIntPtr(cred, 8));
                found.Add(new KeyValuePair<string, int>(target, type));
            }
        } finally { CredFree(list); }
        return found;
    }
}
'@
[void][VtWin]::SetProcessDPIAware()
# The window and the Pro sheet need room: GitHub's ARM64 runners start at 1024x768.
$res = [VtWin]::Resolution(1920, 1080)
$screen = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
Write-Host "display: $($screen.Width)x$($screen.Height) (ChangeDisplaySettings $res)"

$started = [System.Collections.Generic.List[int]]::new()
$script:version = $null
$script:caughtUrl = $null
$script:s7port = $null
$results = [ordered]@{}

function Note([string]$msg) { Write-Host "  $msg" }

function Step([string]$name, [scriptblock]$body) {
  Write-Host "::group::$name"
  try {
    & $body | Out-Null
    $results[$name] = 'pass'
    Write-Host "PASS $name"
  } catch {
    $results[$name] = "fail: $($_.Exception.Message)"
    Write-Host "::error::$name failed: $($_.Exception.Message)"
  } finally {
    Write-Host '::endgroup::'
  }
  return ($results[$name] -eq 'pass')
}

function Skip([string]$name, [string]$why) {
  $results[$name] = "skipped: $why"
  Write-Host "SKIP $name ($why)"
}

function Session-Items { @([VtWin]::Credentials("$Service/*") | ForEach-Object { $_.Key.Substring($Service.Length + 1) }) }

function App-Processes { @(Get-Process voltrus-tools -ErrorAction SilentlyContinue) }

# Every voltrus-tools process: pid, start time, whether it is the one the test started, and its command line.
function Describe-Processes([string]$label) {
  $procs = @(App-Processes)
  if (-not $procs.Count) { Note "$label`: no voltrus-tools process"; return }
  foreach ($p in $procs) {
    $cmd = (Get-CimInstance Win32_Process -Filter "ProcessId = $($p.Id)" -ErrorAction SilentlyContinue).CommandLine
    $ours = if ($script:app -and $p.Id -eq $script:app.Id) { 'the test''s app' } else { 'other' }
    $start = try { $p.StartTime.ToString('HH:mm:ss.fff') } catch { '?' }
    Note "$label`: pid $($p.Id) ($ours), started $start, windows $($p.MainWindowHandle -ne [IntPtr]::Zero): $cmd"
  }
}

function Start-App([string[]]$arguments = @()) {
  $p = if ($arguments.Count) { Start-Process -FilePath $Exe -ArgumentList $arguments -PassThru } else { Start-Process -FilePath $Exe -PassThru }
  $started.Add($p.Id)
  return $p
}

function Wait-Window([System.Diagnostics.Process]$p) {
  for ($i = 0; $i -lt 60; $i++) {
    Start-Sleep -Seconds 1
    $p.Refresh()
    if ($p.HasExited) { throw "the app exited with code $($p.ExitCode) before showing a window" }
    if ($p.MainWindowHandle -ne [IntPtr]::Zero -and $p.MainWindowTitle) {
      $hwnd = $p.MainWindowHandle
      # Same place every run (SWP_NOSIZE | SWP_NOZORDER): the window keeps the size the app gives it.
      [void][VtWin]::SetWindowPos($hwnd, [IntPtr]::Zero, 40, 40, 0, 0, 0x0001 -bor 0x0004)
      Note "window '$($p.MainWindowTitle)', dpi $([VtWin]::GetDpiForWindow($hwnd))"
      return $hwnd
    }
  }
  throw 'the app showed no window within 60 s'
}

function Focus([IntPtr]$hwnd) {
  for ($i = 0; $i -lt 4; $i++) {
    # A key press first lets this process move another window to the front.
    [VtWin]::keybd_event(0x12, 0, 0, [UIntPtr]::Zero); [VtWin]::keybd_event(0x12, 0, 2, [UIntPtr]::Zero)
    if ([VtWin]::Front($hwnd)) { return $true }
    Start-Sleep -Milliseconds 300
    if ([VtWin]::GetForegroundWindow() -eq $hwnd) { return $true }
  }
  # A click on the empty title-bar strip right of the tab strip's "+".
  $rect = New-Object VtWin+Rect
  [void][VtWin]::GetWindowRect($hwnd, [ref]$rect)
  [void][VtWin]::SetCursorPos([int](($rect.Left + $rect.Right) / 2), $rect.Top + 18)
  [VtWin]::mouse_event(0x0002, 0, 0, 0, [UIntPtr]::Zero); [VtWin]::mouse_event(0x0004, 0, 0, 0, [UIntPtr]::Zero)
  Start-Sleep -Milliseconds 400
  return ([VtWin]::GetForegroundWindow() -eq $hwnd)
}

# Real input (SendInput) needs the window in the foreground. Where the runner's desktop never gives it that
# (seen on windows-11-arm), input goes to the window as its own messages instead: clicks, Enter, Escape and typed
# characters, all gpui reads from the message; Ctrl shortcuts are replaced by clicks and palette entries.
$script:post = $false
function Use-Post([IntPtr]$hwnd) {
  if (-not $script:post -and -not (Focus $hwnd)) {
    $script:post = $true
    Note "the window can't take the foreground on this runner (foreground: $([VtWin]::GetForegroundWindow())): input goes in as window messages"
  }
  return $script:post
}

function Key([IntPtr]$hwnd, [ValidateSet('esc', 'enter')][string]$name) {
  if (Use-Post $hwnd) {
    if ($name -eq 'esc') { [VtWin]::PostKey($hwnd, 0x1B, 0x01) } else { [VtWin]::PostKey($hwnd, 0x0D, 0x1C) }
  } else {
    [System.Windows.Forms.SendKeys]::SendWait($(if ($name -eq 'esc') { '{ESC}' } else { '{ENTER}' }))
  }
  Start-Sleep -Milliseconds 400
}

function Type-Text([IntPtr]$hwnd, [string]$text) {
  if (Use-Post $hwnd) { [VtWin]::PostText($hwnd, $text) }
  else { [System.Windows.Forms.SendKeys]::SendWait(($text -replace '([+^%~(){}\[\]])', '{$1}')) }
  Start-Sleep -Milliseconds 400
}

function Click([IntPtr]$hwnd, $point) {
  if (Use-Post $hwnd) {
    [VtWin]::PostClick($hwnd, $point.X, $point.Y)
    Start-Sleep -Milliseconds 500
    return
  }
  [void][VtWin]::SetCursorPos($point.X, $point.Y)
  Start-Sleep -Milliseconds 250
  [VtWin]::mouse_event(0x0002, 0, 0, 0, [UIntPtr]::Zero)
  Start-Sleep -Milliseconds 80
  [VtWin]::mouse_event(0x0004, 0, 0, 0, [UIntPtr]::Zero)
  Start-Sleep -Milliseconds 500
  # Out of the way, so no tooltip covers the next screenshot.
  [void][VtWin]::SetCursorPos(5, 1075)
}

# The palette: Ctrl+K (or a click on the sidebar's "Search and commands"), the entry's title, Enter.
function Palette([IntPtr]$hwnd, [string]$title) {
  Key $hwnd 'esc'
  if (Use-Post $hwnd) {
    $lines = Read-Window $hwnd 'palette-open' -NoKeep
    $box = Find-Label $lines 'Search and commands' -Loose
    if (-not $box) { throw 'no "Search and commands" box to open the palette with' }
    Click $hwnd $box
  } else {
    [System.Windows.Forms.SendKeys]::SendWait('^k')
  }
  Start-Sleep -Milliseconds 800
  Type-Text $hwnd $title
  Start-Sleep -Milliseconds 600
  Key $hwnd 'enter'
  Start-Sleep -Seconds 2
}

function Shot([IntPtr]$hwnd, [string]$name, [switch]$NoKeep) {
  $rect = New-Object VtWin+Rect
  [void][VtWin]::GetWindowRect($hwnd, [ref]$rect)
  $w = [Math]::Max(1, $rect.Right - $rect.Left); $h = [Math]::Max(1, $rect.Bottom - $rect.Top)
  $bitmap = New-Object System.Drawing.Bitmap $w, $h
  $g = [System.Drawing.Graphics]::FromImage($bitmap)
  $hdc = $g.GetHdc()
  # PW_RENDERFULLCONTENT: includes the DirectComposition content gpui draws.
  [void][VtWin]::PrintWindow($hwnd, $hdc, 2)
  $g.ReleaseHdc($hdc); $g.Dispose()
  $path = Join-Path $(if ($NoKeep) { $Work } else { $Evidence }) "$name-$Arch.png"
  $bitmap.Save($path, [System.Drawing.Imaging.ImageFormat]::Png)
  $bitmap.Dispose()
  Note "screenshot $name-$Arch.png (${w}x$h)"
  return [pscustomobject]@{ Path = $path; Left = $rect.Left; Top = $rect.Top }
}

$script:ocrMissing = $false
# The window's text, read by Windows OCR from a 2x copy of a screenshot: lines with word boxes in screen pixels.
function Read-Window([IntPtr]$hwnd, [string]$name, [switch]$NoKeep) {
  $shot = Shot $hwnd $name -NoKeep:$NoKeep
  if ($script:ocrMissing) { return @() }
  $src = [System.Drawing.Image]::FromFile($shot.Path)
  $big = New-Object System.Drawing.Bitmap ($src.Width * 2), ($src.Height * 2)
  $g = [System.Drawing.Graphics]::FromImage($big)
  $g.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
  $g.DrawImage($src, 0, 0, $big.Width, $big.Height)
  $g.Dispose(); $src.Dispose()
  $scaled = Join-Path $Work "ocr-$name.png"
  $big.Save($scaled, [System.Drawing.Imaging.ImageFormat]::Png); $big.Dispose()
  $out = & powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -File (Join-Path $here 'ocr.ps1') $scaled 2>&1
  if ($LASTEXITCODE -eq 2) { $script:ocrMissing = $true; Note 'no Windows OCR engine: text checks fall back to state checks'; return @() }
  if ($LASTEXITCODE -ne 0) { throw "OCR failed: $out" }
  $lines = @($out | Where-Object { "$_".StartsWith('{') } | ForEach-Object {
      $l = "$_" | ConvertFrom-Json
      foreach ($w in $l.words) { $w.x = $shot.Left + $w.x / 2; $w.y = $shot.Top + $w.y / 2; $w.w = $w.w / 2; $w.h = $w.h / 2 }
      $l
    })
  Set-Content -Path (Join-Path $Work "ocr-$name.txt") -Value ($lines | ForEach-Object { $_.text })
  Note "OCR $name`: $((@($lines | ForEach-Object { $_.text }) -join ' | ').Substring(0, [Math]::Min(1500, (@($lines | ForEach-Object { $_.text }) -join ' | ').Length)))"
  return $lines
}

function Has-Text($lines, [string]$pattern) { [bool](@($lines | Where-Object { $_.text -match $pattern }).Count) }

# The screen centre of the words `label` (exact, case-sensitive) standing alone: a button's label.
function Find-Label($lines, [string]$label, [switch]$Loose) {
  $want = $label -split ' '
  foreach ($l in $lines) {
    $ws = @($l.words)
    for ($i = 0; $i + $want.Count -le $ws.Count; $i++) {
      $match = $true
      for ($j = 0; $j -lt $want.Count; $j++) { if ($ws[$i + $j].t -cne $want[$j]) { $match = $false; break } }
      if (-not $match) { continue }
      $first = $ws[$i]; $last = $ws[$i + $want.Count - 1]
      $before = if ($i -gt 0) { $ws[$i - 1] } else { $null }
      $after = if ($i + $want.Count -lt $ws.Count) { $ws[$i + $want.Count] } else { $null }
      # Part of a sentence ("… sign in here"): a neighbour word close by.
      if (-not $Loose -and $before -and ($first.x - ($before.x + $before.w)) -lt 18) { continue }
      if (-not $Loose -and $after -and ($after.x - ($last.x + $last.w)) -lt 18) { continue }
      return [pscustomobject]@{ X = [int](($first.x + $last.x + $last.w) / 2); Y = [int]($first.y + $first.h / 2) }
    }
  }
  return $null
}

function Open-ProSheet([IntPtr]$hwnd, [string]$name) {
  Palette $hwnd 'Voltrus Tools Pro'
  Start-Sleep -Seconds 2
  return Read-Window $hwnd $name
}

function Wait-For([scriptblock]$cond, [int]$seconds, [string]$what) {
  for ($i = 0; $i -lt $seconds; $i++) { if (& $cond) { return }; Start-Sleep -Seconds 1 }
  throw "$what (waited $seconds s)"
}

# Quits the app and reports how long it took: from the quit command until its process exited, and until no
# voltrus-tools process was left (polled every 100 ms, up to 20 s each).
function Stop-App([System.Diagnostics.Process]$p, [IntPtr]$hwnd) {
  Describe-Processes 'before quitting'
  if ($p.HasExited) { Note "the test's app (pid $($p.Id)) had already exited (code $($p.ExitCode)) before the quit" }
  if ($hwnd -ne [IntPtr]::Zero -and -not $p.HasExited) {
    if (Use-Post $hwnd) { Palette $hwnd 'Quit Voltrus Tools' }
    else { Key $hwnd 'esc'; [System.Windows.Forms.SendKeys]::SendWait('^q') }
    $clock = [System.Diagnostics.Stopwatch]::StartNew()
    while (-not $p.HasExited -and $clock.ElapsedMilliseconds -lt 20000) { Start-Sleep -Milliseconds 100; $p.Refresh() }
    if ($p.HasExited) { Note "exit timing: pid $($p.Id) exited $($clock.ElapsedMilliseconds) ms after the quit (code $($p.ExitCode))" }
    while (@(App-Processes).Count -and $clock.ElapsedMilliseconds -lt 20000) { Start-Sleep -Milliseconds 100 }
    $left = @(App-Processes).Count
    Note "exit timing: $(if ($left) { "$left voltrus-tools process(es) still listed" } else { 'no voltrus-tools process listed' }) $($clock.ElapsedMilliseconds) ms after the quit"
    if ($left) { Describe-Processes 'still running' }
  }
  if (-not $p.HasExited) { Note "quitting left pid $($p.Id) running: killing it"; Stop-Process -Id $p.Id -Force; Start-Sleep -Seconds 1 }
}

# Catches the URL the app opens in "the browser": http(s) opens this stub instead of a browser, and any browser
# Windows starts anyway is found by its command line.
$urlFile = Join-Path $Work 'opened-url.txt'
function Install-UrlCatcher {
  $stub = Join-Path $Work 'url-stub.ps1'
  Set-Content -Path $stub -Value "param([string]`$Url) Add-Content -LiteralPath '$urlFile' -Value `$Url"
  $pwsh = (Get-Process -Id $PID).Path
  foreach ($scheme in 'http', 'https') {
    & reg.exe delete "HKCU\Software\Microsoft\Windows\Shell\Associations\UrlAssociations\$scheme\UserChoice" /f 2>$null | Out-Null
    & reg.exe delete "HKCU\Software\Microsoft\Windows\Shell\Associations\UrlAssociations\$scheme\UserChoiceLatest" /f 2>$null | Out-Null
    $key = "HKCU:\Software\Classes\$scheme"
    New-Item -Path "$key\shell\open\command" -Force | Out-Null
    Set-ItemProperty -Path $key -Name '(default)' -Value "URL:$scheme"
    Set-ItemProperty -Path $key -Name 'URL Protocol' -Value ''
    Set-ItemProperty -Path "$key\shell\open\command" -Name '(default)' -Value "`"$pwsh`" -NoProfile -NonInteractive -WindowStyle Hidden -File `"$stub`" `"%1`""
  }
}

function Caught-Url {
  if (Test-Path $urlFile) {
    $u = @(Get-Content $urlFile | Where-Object { $_ -match '/connect/authorize\?' }) | Select-Object -Last 1
    if ($u) { return @{ Url = $u.Trim(); How = 'the http(s) handler stub' } }
  }
  foreach ($proc in @(Get-CimInstance Win32_Process -Filter "CommandLine LIKE '%connect/authorize%'" -ErrorAction SilentlyContinue)) {
    if ($proc.ProcessId -eq $PID -or $proc.CommandLine -match 'url-stub\.ps1') { continue }
    if ($proc.CommandLine -match '(https://[^\s"]+/connect/authorize\?[^\s"]+)') {
      $u = $Matches[1]
      Note "a browser started anyway ($($proc.Name), pid $($proc.ProcessId)): stopping it"
      Stop-Process -Id $proc.ProcessId -Force -ErrorAction SilentlyContinue
      return @{ Url = $u; How = "the command line of $($proc.Name)" }
    }
  }
  return $null
}

function Scrub {
  foreach ($id in $started) { Stop-Process -Id $id -Force -ErrorAction SilentlyContinue }
  foreach ($p in App-Processes) { if ($started.Contains($p.Id)) { Stop-Process -Id $p.Id -Force -ErrorAction SilentlyContinue } }
  Start-Sleep -Seconds 1
  foreach ($c in [VtWin]::Credentials("$Service/*")) { [void][VtWin]::CredDeleteW($c.Key, $c.Value, 0) }
  foreach ($c in [VtWin]::Credentials('com.joyodigitama.voltrus-tools*')) { [void][VtWin]::CredDeleteW($c.Key, $c.Value, 0) }
  Remove-Item (Join-Path $DataDir 'account') -Recurse -Force -ErrorAction SilentlyContinue
  Remove-Item (Join-Path $DataDir 'licence-key') -Recurse -Force -ErrorAction SilentlyContinue
  foreach ($f in 'opened-url.txt', 'callback.txt', 'authorize-url.txt') { Remove-Item (Join-Path $Work $f) -Force -ErrorAction SilentlyContinue }
  # Only screenshots leave the runner.
  Get-ChildItem $Evidence -File | Where-Object { $_.Extension -ne '.png' } | Remove-Item -Force
}

$app = $null; $hwnd = [IntPtr]::Zero
try {
  # 1. Install
  $ok1 = Step '1 install' {
    $platform = if ($Arch -eq 'arm64') { 'windows-arm64' } else { 'windows' }
    $setup = Join-Path $Work 'voltrus-tools-setup.exe'
    $res = Invoke-WebRequest -Uri "https://dl-voltrus-tools.voltrus.id/latest?platform=$platform" -OutFile $setup -PassThru -UseBasicParsing
    $final = "$($res.BaseResponse.RequestMessage.RequestUri)"
    Note "downloaded $final ($((Get-Item $setup).Length) bytes)"
    $sig = Get-AuthenticodeSignature $setup
    Note "installer signature: $($sig.Status)"
    $install = Start-Process -FilePath $setup -ArgumentList '/S' -Wait -PassThru
    if ($install.ExitCode -ne 0) { throw "installer exit code $($install.ExitCode)" }
    if (-not (Test-Path $Exe)) { throw "no $Exe after installing" }
    $out = Join-Path $Work 'version.txt'
    $v = Start-Process -FilePath $Exe -ArgumentList '--version' -PassThru -NoNewWindow -RedirectStandardOutput $out -Wait
    $script:version = (Get-Content $out -Raw).Trim()
    Note "installed: $script:version"
    if ($script:version -notmatch '^Voltrus Tools \d+\.\d+\.\d+') { throw "--version said '$script:version'" }
  }

  # 2. First launch: Community
  $ok2 = $ok1 -and (Step '2 first launch is Community' {
      $items = @(Session-Items)
      if ($items.Count) { throw "a Voltrus session is already stored: $($items -join ', ')" }
      $script:app = Start-App
      $script:hwnd = Wait-Window $script:app
      Start-Sleep -Seconds 6
      $lines = Read-Window $script:hwnd '02-first-launch'
      if (-not $script:ocrMissing -and -not (Has-Text $lines 'Community')) { throw 'the status bar does not say Community' }
      if (-not $script:ocrMissing -and -not (Has-Text $lines 'Try Pro free')) { throw 'no "Try Pro free"' }
    })
  if (-not $ok1) { Skip '2 first launch is Community' 'not installed' }

  # 3. Sign in
  $ok3 = $false
  if ($ok2) {
    $ok3 = Step '3 sign in' {
      Install-UrlCatcher
      $lines = Open-ProSheet $script:hwnd '03-pro-sheet'
      if ($script:ocrMissing) { throw 'Sign in is found by OCR, and this runner has no OCR engine' }
      if (Has-Text $lines 'Signed in as') { throw 'the sheet already says Signed in' }
      $button = Find-Label $lines 'Sign in'
      if (-not $button) { throw 'no "Sign in" button in the Pro sheet' }
      Note "Sign in at $($button.X),$($button.Y)"
      Click $script:hwnd $button
      Wait-For { $script:caughtUrl = Caught-Url; [bool]$script:caughtUrl } 30 'the app opened no authorize URL'
      $u = [Uri]$script:caughtUrl.Url
      Note "the app opened $($u.Scheme)://$($u.Host)$($u.AbsolutePath) (caught through $($script:caughtUrl.How))"
      $null = Read-Window $script:hwnd '03-waiting-for-browser'
      if ($Probe) { Note 'probe: stopping before the console'; return }
      $authFile = Join-Path $Work 'authorize-url.txt'
      $cbFile = Join-Path $Work 'callback.txt'
      Set-Content -Path $authFile -Value $script:caughtUrl.Url -NoNewline
      & node $ConsoleScript authorize $authFile $cbFile $Evidence
      if ($LASTEXITCODE -ne 0) { throw "the console part failed ($LASTEXITCODE)" }
      $callback = (Get-Content $cbFile -Raw).Trim()
      # Handed to the running app the way Windows starts the link handler: the exe with the URL.
      $hand = Start-App @("`"$callback`"")
      if (-not $hand.WaitForExit(30000)) { throw 'the second launch with the callback did not exit (no hand-over)' }
      Remove-Item $cbFile, $authFile -Force
      $running = @(App-Processes)
      if ($running.Count -ne 1) { throw "$($running.Count) app processes after the hand-over, expected 1" }
      Wait-For { (Session-Items) -contains 'tokens' } 45 'no session tokens in Credential Manager after the hand-over'
      Note "Credential Manager items: $((Session-Items) -join ', ')"
      Describe-Processes 'after the sign-in callback'
      Start-Sleep -Seconds 4
      $lines = Open-ProSheet $script:hwnd '03-signed-in'
      if (-not (Has-Text $lines 'Signed in as')) { throw 'the Pro sheet does not say "Signed in as"' }
      $user = (($Email -split '@')[0]) -replace '\+.*', ''
      if ($Email -and -not (Has-Text $lines ([regex]::Escape($user)))) {
        throw "the Pro sheet does not name $Email"
      }
      Key $script:hwnd 'esc'
      $lines = Read-Window $script:hwnd '03-workspace-pro'
      if (Has-Text $lines 'Community') { throw 'the status bar still says Community' }
    }
  } else { Skip '3 sign in' 'the first launch failed' }
  if ($Probe) { Note 'probe: steps 4-6 not run' }
  if ($Probe) { $ok3 = $false }

  # 4. Pro unlock: the S7 demo's simulator
  $ok4 = $ok3 -and (Step '4 Pro-only S7 simulator starts' {
      Palette $script:hwnd 'Start the S7 demo'
      $script:s7port = $null
      Wait-For {
        $l = @(Get-NetTCPConnection -State Listen -OwningProcess $script:app.Id -ErrorAction SilentlyContinue |
            Where-Object { $_.LocalPort -ge 1102 -and $_.LocalPort -lt 1200 })
        if ($l.Count) { $script:s7port = $l[0].LocalPort }
        [bool]$l.Count
      } 30 'no S7 simulator listening on 1102-1199'
      Note "S7 simulator listening on port $script:s7port"
      Start-Sleep -Seconds 6
      $lines = Read-Window $script:hwnd '04-s7-demo'
      if (Has-Text $lines 'part of Voltrus Tools Pro') { throw 'the Pro upsell sheet is showing' }
      # Time for the saved connections to sync before the app quits.
      Start-Sleep -Seconds 10
    })
  if (-not $ok3) { Skip '4 Pro-only S7 simulator starts' 'not signed in' }

  # 5. Restart: still Pro and signed in
  $ok5 = $ok3 -and (Step '5 still signed in after a restart' {
      Stop-App $script:app $script:hwnd
      # The process list can still show the old process for a moment after it exited: give it up to 20 s.
      for ($i = 0; $i -lt 20 -and @(App-Processes).Count; $i++) { Start-Sleep -Seconds 1 }
      $left = @(App-Processes)
      if ($left.Count) { throw "$($left.Count) app processes still running 20 s after quitting (pid $(($left | ForEach-Object Id) -join ', '))" }
      if (-not ((Session-Items) -contains 'tokens')) { throw 'the session tokens are gone after quitting' }
      $script:app = Start-App
      $script:hwnd = Wait-Window $script:app
      Start-Sleep -Seconds 8
      $lines = Read-Window $script:hwnd '05-relaunch'
      if (Has-Text $lines 'Community') { throw 'the status bar says Community after the restart' }
      $lines = Open-ProSheet $script:hwnd '05-pro-sheet'
      if (-not (Has-Text $lines 'Signed in as')) { throw 'the Pro sheet does not say "Signed in as" after the restart' }
    })
  if (-not $ok3) { Skip '5 still signed in after a restart' 'not signed in' }

  # 6. Sign out
  if ($ok3) {
    $null = Step '6 sign out' {
      $lines = Open-ProSheet $script:hwnd '06-before-sign-out'
      $button = Find-Label $lines 'Sign out'
      if (-not $button) { throw 'no "Sign out" button in the Pro sheet' }
      Click $script:hwnd $button
      Wait-For { -not ((Session-Items) -contains 'tokens') } 30 'the session tokens are still in Credential Manager'
      Start-Sleep -Seconds 3
      $items = @(Session-Items)
      # The signed fallback outlives a sign-out on purpose (vt-store account.rs FALLBACK_ITEM).
      $session = @($items | Where-Object { $_ -notmatch '^fallback(#\d+)?$' })
      if ($session.Count) { throw "Credential Manager still holds $($session -join ', ')" }
      Note "Credential Manager after sign-out: $(if ($items.Count) { $items -join ', ' } else { 'nothing' })"
      if (Test-Path (Join-Path $DataDir 'account')) { throw "$DataDir\account is still there" }
      $lines = Read-Window $script:hwnd '06-signed-out'
      if (Has-Text $lines 'Signed in as') { throw 'the Pro sheet still says Signed in' }
      if (-not (Find-Label $lines 'Sign in')) { throw 'no "Sign in" button after signing out' }
      Key $script:hwnd 'esc'
      $lines = Read-Window $script:hwnd '06-community'
      if (-not (Has-Text $lines 'Community')) { throw 'the status bar does not say Community after signing out' }
    }
  } else { Skip '6 sign out' 'not signed in' }
} finally {
  Scrub
  $summary = ($results.GetEnumerator() | ForEach-Object { "| $($_.Key) | $($_.Value) |" }) -join "`n"
  Write-Host "`nResults ($Arch, $script:version):`n$summary"
  if ($env:GITHUB_STEP_SUMMARY) {
    Add-Content $env:GITHUB_STEP_SUMMARY "### Windows $Arch sign-in ($(if ($script:version) { $script:version } else { 'not installed' }))`n`n| Step | Result |`n|---|---|`n$summary`n"
  }
}
if (-not $results.Count -or @($results.Values | Where-Object { $_ -ne 'pass' }).Count) { exit 1 }

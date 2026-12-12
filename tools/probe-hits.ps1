param(
  [int]$From = 1700,
  [int]$To = 1840,
  [int]$Step = 6,
  [int]$Y = 1056
)
# Clicks along a horizontal line and prints the bar's hit test for each point,
# read back from the trace log. Used to find the overflow chevron and the tray
# button positions without a screenshot.
Add-Type @'
using System;
using System.Runtime.InteropServices;
public class ProbeNative {
  [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr value);
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
  [DllImport("user32.dll")] public static extern void mouse_event(uint flags, uint dx, uint dy, uint data, IntPtr extra);
}
'@
[void][ProbeNative]::SetProcessDpiAwarenessContext([IntPtr](-4))
$log = Join-Path $env:TEMP 'rustshell.log'
for ($x = $From; $x -le $To; $x += $Step) {
  $before = (Get-Content $log -ErrorAction SilentlyContinue | Measure-Object).Count
  [void][ProbeNative]::SetCursorPos($x, $Y)
  Start-Sleep -Milliseconds 60
  [ProbeNative]::mouse_event(0x0002, 0, 0, 0, [IntPtr]::Zero)
  Start-Sleep -Milliseconds 40
  [ProbeNative]::mouse_event(0x0004, 0, 0, 0, [IntPtr]::Zero)
  Start-Sleep -Milliseconds 160
  $lines = Get-Content $log -ErrorAction SilentlyContinue
  $after = ($lines | Measure-Object).Count
  $hit = ($lines | Select-Object -Skip $before | Where-Object { $_ -match '^click ' } | Select-Object -Last 1)
  "{0,5} {1}" -f $x, ($(if ($hit) { $hit } else { 'no hit logged' }))
  # Close any flyout the click opened so the next probe starts from the bar.
  [ProbeNative]::mouse_event(0x0008, 0, 0, 0, [IntPtr]::Zero)
  Start-Sleep -Milliseconds 30
  [ProbeNative]::mouse_event(0x0010, 0, 0, 0, [IntPtr]::Zero)
  Start-Sleep -Milliseconds 120
}

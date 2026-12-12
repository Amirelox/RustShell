param(
  [Parameter(Mandatory = $true)][int]$X,
  [Parameter(Mandatory = $true)][int]$Y,
  [switch]$Right,
  [switch]$Double,
  [int]$SettleMs = 350
)
# Clicks a physical screen position. The process is made per-monitor DPI aware
# first, so X/Y are physical pixels even on a scaled monitor (a non-aware
# process would have its numbers virtualised and hit the wrong place).
Add-Type @'
using System;
using System.Runtime.InteropServices;
public class ClickNative {
  [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr value);
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
  [DllImport("user32.dll")] public static extern bool GetCursorPos(out POINT p);
  [DllImport("user32.dll")] public static extern void mouse_event(uint flags, uint dx, uint dy, uint data, IntPtr extra);
  [StructLayout(LayoutKind.Sequential)] public struct POINT { public int X, Y; }
}
'@
[void][ClickNative]::SetProcessDpiAwarenessContext([IntPtr](-4))

$down = if ($Right) { 0x0008 } else { 0x0002 }
$up = if ($Right) { 0x0010 } else { 0x0004 }

[void][ClickNative]::SetCursorPos($X, $Y)
Start-Sleep -Milliseconds $SettleMs
$point = New-Object ClickNative+POINT
[void][ClickNative]::GetCursorPos([ref]$point)
if ($point.X -ne $X -or $point.Y -ne $Y) {
  Write-Output "warning: cursor landed on $($point.X),$($point.Y) instead of ${X},${Y}"
}

$clicks = if ($Double) { 2 } else { 1 }
for ($i = 0; $i -lt $clicks; $i++) {
  [ClickNative]::mouse_event($down, 0, 0, 0, [IntPtr]::Zero)
  Start-Sleep -Milliseconds 60
  [ClickNative]::mouse_event($up, 0, 0, 0, [IntPtr]::Zero)
  if ($i -lt $clicks - 1) { Start-Sleep -Milliseconds 80 }
}
Write-Output "clicked $X,$Y"

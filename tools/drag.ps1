param(
  [Parameter(Mandatory = $true)][int]$FromX,
  [Parameter(Mandatory = $true)][int]$FromY,
  [Parameter(Mandatory = $true)][int]$ToX,
  [Parameter(Mandatory = $true)][int]$ToY,
  [int]$Steps = 12
)
# Presses the left button at From, moves to To in Steps increments, releases.
# Used for drag and drop checks (tray icons, taskbar buttons, Start tiles).
Add-Type @'
using System;
using System.Runtime.InteropServices;
public class DragNative {
  [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr value);
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
  [DllImport("user32.dll")] public static extern void mouse_event(uint flags, uint dx, uint dy, uint data, IntPtr extra);
}
'@
[void][DragNative]::SetProcessDpiAwarenessContext([IntPtr](-4))
[void][DragNative]::SetCursorPos($FromX, $FromY)
Start-Sleep -Milliseconds 220
[DragNative]::mouse_event(0x0002, 0, 0, 0, [IntPtr]::Zero)
Start-Sleep -Milliseconds 90
for ($i = 1; $i -le $Steps; $i++) {
  $x = [int]($FromX + ($ToX - $FromX) * $i / $Steps)
  $y = [int]($FromY + ($ToY - $FromY) * $i / $Steps)
  [void][DragNative]::SetCursorPos($x, $y)
  Start-Sleep -Milliseconds 35
}
Start-Sleep -Milliseconds 120
[DragNative]::mouse_event(0x0004, 0, 0, 0, [IntPtr]::Zero)
Write-Output "dragged $FromX,$FromY -> $ToX,$ToY"

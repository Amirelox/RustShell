param([int]$ProcessId = 0)
# Lists top-level windows of the RustShell process with their screen rects.
# The process is made per-monitor DPI aware first, so the rects are physical
# pixels (a non-aware script sees them halved on a 200% monitor).
Add-Type @'
using System;
using System.Text;
using System.Runtime.InteropServices;
public class BarWin {
  [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr value);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
  [DllImport("user32.dll")] public static extern int GetClassName(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc cb, IntPtr p);
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  public delegate bool EnumProc(IntPtr h, IntPtr p);
  public struct RECT { public int Left, Top, Right, Bottom; }
}
'@
[void][BarWin]::SetProcessDpiAwarenessContext([IntPtr](-4))
if ($ProcessId -eq 0) {
  $ProcessId = (Get-Process rustshell -ErrorAction SilentlyContinue | Select-Object -First 1).Id
}
$lines = New-Object System.Collections.ArrayList
$cb = [BarWin+EnumProc] {
  param($h, $p)
  $owner = 0
  [void][BarWin]::GetWindowThreadProcessId($h, [ref]$owner)
  if ($owner -eq $ProcessId) {
    $name = New-Object System.Text.StringBuilder 256
    [void][BarWin]::GetClassName($h, $name, 256)
    $rect = New-Object BarWin+RECT
    [void][BarWin]::GetWindowRect($h, [ref]$rect)
    $shown = [BarWin]::IsWindowVisible($h)
    [void]$lines.Add(("{0} {1} {2},{3}-{4},{5} vis={6}" -f $h, $name.ToString(), $rect.Left, $rect.Top, $rect.Right, $rect.Bottom, $shown))
  }
  return $true
}
[void][BarWin]::EnumWindows($cb, [IntPtr]::Zero)
$lines

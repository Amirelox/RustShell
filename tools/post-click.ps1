param(
  [string]$Class = "RustShellFiles",
  [int]$X = 0,
  [int]$Y = 0,
  [int]$Action = 0,
  [int]$WaitMs = 900
)
# Drives the file manager without stealing focus: clicks are posted straight to
# the window in physical client pixels, then a WM_APP_ACTION is posted (the same
# message the context menu uses). Safe to run while a game is in the foreground.
Add-Type @'
using System;
using System.Text;
using System.Runtime.InteropServices;
public class RsPost {
  [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr value);
  [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc cb, IntPtr p);
  [DllImport("user32.dll")] public static extern int GetClassName(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll")] public static extern bool ClientToScreen(IntPtr h, ref POINT p);
  [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr h, uint msg, IntPtr w, IntPtr l);
  public delegate bool EnumProc(IntPtr h, IntPtr p);
  [StructLayout(LayoutKind.Sequential)] public struct POINT { public int X, Y; }
}
'@
[void][RsPost]::SetProcessDpiAwarenessContext([IntPtr](-4))
$script:target = [IntPtr]::Zero
$script:wanted = $Class
$cb = [RsPost+EnumProc] {
  param($h, $p)
  $name = New-Object System.Text.StringBuilder 256
  [void][RsPost]::GetClassName($h, $name, 256)
  if ($name.ToString() -eq $script:wanted) {
    $script:target = $h
    return $false
  }
  return $true
}
[void][RsPost]::EnumWindows($cb, [IntPtr]::Zero)
if ($target -eq [IntPtr]::Zero) { Write-Output "window $Class not found"; exit 1 }

$origin = New-Object RsPost+POINT
[void][RsPost]::ClientToScreen($target, [ref]$origin)

if ($Action -ne 0) {
  [void][RsPost]::PostMessage($target, 0x8000 + 41, [IntPtr]$Action, [IntPtr]::Zero)
  Start-Sleep -Milliseconds $WaitMs
  Write-Output "action $Action posted to $target"
  exit 0
}

$packed = [IntPtr](($Y -shl 16) -bor ($X -band 0xFFFF))
[void][RsPost]::PostMessage($target, 0x0201, [IntPtr]1, $packed)
Start-Sleep -Milliseconds 40
[void][RsPost]::PostMessage($target, 0x0202, [IntPtr]0, $packed)
Start-Sleep -Milliseconds 200
Write-Output "clicked client $X,$Y on $target (screen origin $($origin.X),$($origin.Y))"

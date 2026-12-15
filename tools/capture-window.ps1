param(
  [int]$ProcessId = 0,
  [string]$Class = "RustShellFiles",
  [string]$Out = "$env:TEMP\rustshell-window.png"
)
# Captures a window with PrintWindow, so it works while the window is behind
# another app (a game) and without bringing it to the foreground.
Add-Type -AssemblyName System.Drawing
Add-Type @'
using System;
using System.Text;
using System.Drawing;
using System.Runtime.InteropServices;
public class WinCap {
  [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr value);
  [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc cb, IntPtr p);
  [DllImport("user32.dll")] public static extern int GetClassName(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
  [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr h, IntPtr hdc, uint flags);
  [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr h, uint msg, IntPtr w, IntPtr l);
  public delegate bool EnumProc(IntPtr h, IntPtr p);
  [StructLayout(LayoutKind.Sequential)] public struct RECT { public int Left, Top, Right, Bottom; }
}
'@
if ($ProcessId -eq 0) {
  $ProcessId = (Get-Process rustshell -ErrorAction SilentlyContinue | Select-Object -First 1).Id
}
[void][WinCap]::SetProcessDpiAwarenessContext([IntPtr](-4))
$found = [IntPtr]::Zero
$cb = [WinCap+EnumProc] {
  param($h, $p)
  $owner = [uint32]0
  [void][WinCap]::GetWindowThreadProcessId($h, [ref]$owner)
  if ($owner -eq $ProcessId) {
    $name = New-Object System.Text.StringBuilder 256
    [void][WinCap]::GetClassName($h, $name, 256)
    if ($name.ToString() -eq $Class) {
      $script:found = $h
      return $false
    }
  }
  return $true
}
[void][WinCap]::EnumWindows($cb, [IntPtr]::Zero)
if ($found -eq [IntPtr]::Zero) {
  Write-Output "window of class $Class not found"
  exit 1
}
$rect = New-Object WinCap+RECT
[void][WinCap]::GetWindowRect($found, [ref]$rect)
$width = $rect.Right - $rect.Left
$height = $rect.Bottom - $rect.Top
$bmp = New-Object System.Drawing.Bitmap $width, $height
$gfx = [System.Drawing.Graphics]::FromImage($bmp)
$hdc = $gfx.GetHdc()
[void][WinCap]::PrintWindow($found, $hdc, 2)
$gfx.ReleaseHdc($hdc)
$gfx.Dispose()
$bmp.Save($Out, [System.Drawing.Imaging.ImageFormat]::Png)
$bmp.Dispose()
Write-Output "$Out ${width}x${height} hwnd=$found"

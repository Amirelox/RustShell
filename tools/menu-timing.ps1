param(
  [int]$X = 172,
  [int]$Y = 1046,
  [string]$Shot = ''
)
# Right-clicks X,Y and reports how long the RustShellMenu window took to appear,
# optionally saving a screenshot of the primary monitor while it is open.
Add-Type @'
using System;
using System.Text;
using System.Runtime.InteropServices;
public class MenuProbe {
  public delegate bool Proc(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] public static extern bool EnumWindows(Proc p, IntPtr l);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetClassName(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
  [DllImport("user32.dll")] public static extern void mouse_event(uint f, uint dx, uint dy, uint d, IntPtr e);
  [DllImport("user32.dll")] public static extern void keybd_event(byte vk, byte scan, uint flags, IntPtr extra);
  [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr v);
  public static bool MenuVisible() {
    bool found = false;
    EnumWindows((h, l) => {
      if (IsWindowVisible(h)) {
        var sb = new StringBuilder(256);
        GetClassName(h, sb, 256);
        if (sb.ToString() == "RustShellMenu") { found = true; return false; }
      }
      return true;
    }, IntPtr.Zero);
    return found;
  }
}
'@
Add-Type -AssemblyName System.Drawing
Add-Type -AssemblyName System.Windows.Forms
[void][MenuProbe]::SetProcessDpiAwarenessContext([IntPtr](-4))
[void][MenuProbe]::SetCursorPos($X, $Y)
Start-Sleep -Milliseconds 250
[MenuProbe]::mouse_event(0x0008, 0, 0, 0, [IntPtr]::Zero)
Start-Sleep -Milliseconds 30
[MenuProbe]::mouse_event(0x0010, 0, 0, 0, [IntPtr]::Zero)
$clock = [Diagnostics.Stopwatch]::StartNew()
$seen = $false
while ($clock.ElapsedMilliseconds -lt 3000) {
  if ([MenuProbe]::MenuVisible()) { $seen = $true; break }
  Start-Sleep -Milliseconds 2
}
if ($seen) { "menu visible after $($clock.ElapsedMilliseconds) ms" } else { 'menu did not appear' }
if ($Shot -and $seen) {
  Start-Sleep -Milliseconds 150
  $bounds = [Windows.Forms.Screen]::PrimaryScreen.Bounds
  $bmp = New-Object Drawing.Bitmap $bounds.Width, $bounds.Height
  $g = [Drawing.Graphics]::FromImage($bmp)
  $g.CopyFromScreen($bounds.Location, [Drawing.Point]::Empty, $bounds.Size)
  $bmp.Save($Shot, [Drawing.Imaging.ImageFormat]::Png)
  $g.Dispose(); $bmp.Dispose()
  "saved $Shot"
}
# Dismiss the menu with Esc so the bar returns to idle.
[MenuProbe]::keybd_event(0x1B, 0, 0, [IntPtr]::Zero)
Start-Sleep -Milliseconds 40
[MenuProbe]::keybd_event(0x1B, 0, 2, [IntPtr]::Zero)

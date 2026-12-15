# Reports the RustShell taskbar windows (rect, visibility, DPI) and which window
# sits under a few probe points, for diagnosing a bar that stopped painting.
Add-Type @'
using System;
using System.Text;
using System.Runtime.InteropServices;
public class BarDiag {
  public delegate bool Proc(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] public static extern bool EnumWindows(Proc p, IntPtr l);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetClassName(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
  [DllImport("user32.dll")] public static extern IntPtr WindowFromPoint(POINT p);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] public static extern uint GetDpiForWindow(IntPtr h);
  [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr v);
  [StructLayout(LayoutKind.Sequential)] public struct RECT { public int L, T, R, B; }
  [StructLayout(LayoutKind.Sequential)] public struct POINT { public int X, Y; }
  public static string List() {
    var sb = new StringBuilder();
    EnumWindows((h, l) => {
      var c = new StringBuilder(256);
      GetClassName(h, c, 256);
      if (c.ToString() == "RustShellTaskbar") {
        RECT r;
        GetWindowRect(h, out r);
        sb.AppendLine("hwnd=" + h + " rect=" + r.L + "," + r.T + "," + r.R + "," + r.B +
                      " vis=" + IsWindowVisible(h) + " dpi=" + GetDpiForWindow(h));
      }
      return true;
    }, IntPtr.Zero);
    return sb.ToString();
  }
  public static string AtPoint(int x, int y) {
    IntPtr h = WindowFromPoint(new POINT { X = x, Y = y });
    var c = new StringBuilder(256);
    GetClassName(h, c, 256);
    RECT r;
    GetWindowRect(h, out r);
    return "point " + x + "," + y + " -> hwnd=" + h + " class=" + c +
           " rect=" + r.L + "," + r.T + "," + r.R + "," + r.B;
  }
}
'@
[void][BarDiag]::SetProcessDpiAwarenessContext([IntPtr](-4))
[BarDiag]::List()
[BarDiag]::AtPoint(25, 1056)
[BarDiag]::AtPoint(1900, 1060)
[BarDiag]::AtPoint(1975, 2112)
[BarDiag]::AtPoint(5000, 2112)

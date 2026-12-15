param([int]$X = 25, [int]$Y = 1056, [int]$Ms = 1200)
# Clicks X,Y and samples, every ~15 ms, whether RustShellLauncher is visible and
# what the foreground window is. For diagnosing a flyout that closes itself.
Add-Type @'
using System;
using System.Text;
using System.Collections.Generic;
using System.Runtime.InteropServices;
public class Probe {
  public delegate bool Proc(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] public static extern bool EnumWindows(Proc p, IntPtr l);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetClassName(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetWindowText(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
  [DllImport("user32.dll")] public static extern void mouse_event(uint f, uint dx, uint dy, uint d, IntPtr e);
  [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr v);
  static string ClassOf(IntPtr h) { var sb = new StringBuilder(256); GetClassName(h, sb, 256); return sb.ToString(); }
  public static bool LauncherVisible() {
    bool v = false;
    EnumWindows((h, l) => {
      if (ClassOf(h) == "RustShellLauncher") { v = IsWindowVisible(h); return false; }
      return true;
    }, IntPtr.Zero);
    return v;
  }
  public static string Foreground() {
    IntPtr h = GetForegroundWindow();
    var t = new StringBuilder(256); GetWindowText(h, t, 256);
    return ClassOf(h) + " | " + t;
  }
  public static string Sample(int x, int y, int ms) {
    SetProcessDpiAwarenessContext(new IntPtr(-4));
    SetCursorPos(x, y);
    System.Threading.Thread.Sleep(250);
    mouse_event(0x0002, 0, 0, 0, IntPtr.Zero);
    System.Threading.Thread.Sleep(40);
    mouse_event(0x0004, 0, 0, 0, IntPtr.Zero);
    var sb = new StringBuilder();
    var clock = System.Diagnostics.Stopwatch.StartNew();
    bool lastVisible = false;
    string lastFg = "";
    while (clock.ElapsedMilliseconds < ms) {
      bool vis = LauncherVisible();
      string fg = Foreground();
      if (vis != lastVisible || fg != lastFg) {
        sb.AppendLine(clock.ElapsedMilliseconds + "ms visible=" + vis + " fg=" + fg);
        lastVisible = vis; lastFg = fg;
      }
      System.Threading.Thread.Sleep(12);
    }
    return sb.ToString();
  }
}
'@
[Probe]::Sample($X, $Y, $Ms)

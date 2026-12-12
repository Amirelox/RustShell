param(
  [switch]$Restore,
  [switch]$Status
)
# Switches between Explorer's taskbar and RustShell's bar.
#
#   -Status   report which bars are visible right now
#   -Restore  bring Explorer's taskbar back and stop RustShell
#   (default) stop RustShell, start it in replace mode: Explorer's bar hidden
#
# Replace mode hides Shell_TrayWnd / Shell_SecondaryTrayWnd but leaves Explorer
# running, so the desktop, wallpaper and File Explorer keep working and the
# 48 px work-area reservation stays in place (measured: 0,0-1920,1032).
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$exe = Join-Path $root 'target\release\rustshell.exe'

Add-Type @'
using System;
using System.Runtime.InteropServices;
public class Bars {
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern IntPtr FindWindow(string cls, string title);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern IntPtr FindWindowEx(IntPtr parent, IntPtr after, string cls, string title);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int cmd);
  [DllImport("user32.dll")] public static extern bool SystemParametersInfo(uint action, uint param, out RECT rect, uint winini);
  [StructLayout(LayoutKind.Sequential)] public struct RECT { public int Left, Top, Right, Bottom; }
}
'@

function Get-NativeBars {
  $list = New-Object System.Collections.ArrayList
  $primary = [Bars]::FindWindow('Shell_TrayWnd', $null)
  if ($primary -ne [IntPtr]::Zero) { [void]$list.Add($primary) }
  $after = [IntPtr]::Zero
  while ($true) {
    $next = [Bars]::FindWindowEx([IntPtr]::Zero, $after, 'Shell_SecondaryTrayWnd', $null)
    if ($next -eq [IntPtr]::Zero) { break }
    [void]$list.Add($next)
    $after = $next
  }
  $list
}

function Show-State {
  $native = Get-NativeBars
  $visible = @($native | Where-Object { [Bars]::IsWindowVisible($_) }).Count
  $our = @(Get-Process rustshell -ErrorAction SilentlyContinue)
  $rect = New-Object Bars+RECT
  [void][Bars]::SystemParametersInfo(0x0030, 0, [ref]$rect, 0)
  "native bars: $($native.Count) (visible: $visible)"
  "rustshell:   $($our.Count) process(es)"
  "work area:   $($rect.Left),$($rect.Top) - $($rect.Right),$($rect.Bottom)"
}

if ($Status) {
  Show-State
  return
}

if ($Restore) {
  foreach ($bar in Get-NativeBars) { [void][Bars]::ShowWindow($bar, 5) }
  Get-Process rustshell -ErrorAction SilentlyContinue | ForEach-Object { Stop-Process -Id $_.Id }
  Start-Sleep -Milliseconds 800
  'restored the Explorer taskbar and stopped RustShell'
  Show-State
  return
}

if (-not (Test-Path $exe)) {
  throw "build first: cargo build --release ($exe missing)"
}

Get-Process rustshell -ErrorAction SilentlyContinue | ForEach-Object { Stop-Process -Id $_.Id }
Start-Sleep -Milliseconds 800
Start-Process -FilePath $exe -ArgumentList '--replace' -WorkingDirectory $root
Start-Sleep -Seconds 3
Show-State

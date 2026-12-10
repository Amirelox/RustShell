#requires -Version 5.1
<#
Shows the live state of the RustShell taskbar: processes, every shell window
with its rectangle and DPI, monitor work areas, and the last theme/layout lines
from the trace log.

ASCII only on purpose - Windows PowerShell 5.1 parses .ps1 as ANSI when the file
has no BOM.
#>
[CmdletBinding()]
param()

$ErrorActionPreference = 'Stop'
Add-Type @"
using System;
using System.Text;
using System.Collections.Generic;
using System.Runtime.InteropServices;
public static class Inspect {
  public delegate bool EnumProc(IntPtr hwnd, IntPtr lparam);
  [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc callback, IntPtr lparam);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetClassName(IntPtr hwnd, StringBuilder buffer, int size);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr hwnd);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr hwnd, out RECT rect);
  [DllImport("user32.dll")] public static extern uint GetDpiForWindow(IntPtr hwnd);
  [DllImport("user32.dll")] public static extern IntPtr MonitorFromWindow(IntPtr hwnd, uint flags);
  [DllImport("user32.dll")] public static extern bool GetMonitorInfo(IntPtr monitor, IntPtr info);
  [StructLayout(LayoutKind.Sequential)] public struct RECT { public int Left, Top, Right, Bottom; }

  public static List<string> Classes = new List<string> {
    "RustShellTaskbar", "RustShellLauncher", "RustShellMenu", "RustShellCalendar",
    "RustShellNotifications", "RustShellQuickSettings", "RustShellTaskView",
    "RustShellOsd", "RustShellToast", "Shell_TrayWnd"
  };

  public static List<object[]> Windows() {
    var result = new List<object[]>();
    EnumWindows((hwnd, lparam) => {
      var buffer = new StringBuilder(256);
      GetClassName(hwnd, buffer, buffer.Capacity);
      var name = buffer.ToString();
      if (Classes.Contains(name)) {
        RECT rect;
        GetWindowRect(hwnd, out rect);
        result.Add(new object[] {
          name, hwnd, IsWindowVisible(hwnd), rect.Left, rect.Top,
          rect.Right - rect.Left, rect.Bottom - rect.Top, GetDpiForWindow(hwnd)
        });
      }
      return true;
    }, IntPtr.Zero);
    return result;
  }

  public static string MonitorInfo(IntPtr hwnd) {
    var monitor = MonitorFromWindow(hwnd, 2);
    var buffer = Marshal.AllocHGlobal(40);
    try {
      Marshal.WriteInt32(buffer, 0, 40);
      if (!GetMonitorInfo(monitor, buffer)) { return "?"; }
      var work = (RECT)Marshal.PtrToStructure(IntPtr.Add(buffer, 24), typeof(RECT));
      return work.Left + "," + work.Top + " - " + work.Right + "," + work.Bottom;
    } finally { Marshal.FreeHGlobal(buffer); }
  }
}
"@

Write-Host '== Procesy ==' -ForegroundColor Cyan
$processes = @(Get-Process rustshell -ErrorAction SilentlyContinue)
if ($processes.Count -eq 0) {
    Write-Host '  RustShell nie dziala. Uruchom: cargo run --release' -ForegroundColor Yellow
} else {
    foreach ($process in $processes) {
        $process.Refresh()
        Write-Host ("  PID {0}  WS {1} MB  private {2} MB  watki {3}" -f `
            $process.Id, `
            [Math]::Round($process.WorkingSet64 / 1MB, 1), `
            [Math]::Round($process.PrivateMemorySize64 / 1MB, 1), `
            $process.Threads.Count)
    }
}

Write-Host ''
Write-Host '== Okna powloki ==' -ForegroundColor Cyan
Write-Host '  (wartosci w DIP; proces inspektora nie jest DPI-aware, wiec Windows skaluje prostokaty)'
$rows = @([Inspect]::Windows())
if ($rows.Count -eq 0) {
    Write-Host '  brak okien RustShell' -ForegroundColor Yellow
} else {
    Write-Host '  Klasa                     Widoczne  x      y      szer.  wys.  DPI  Obszar roboczy monitora'
    foreach ($row in $rows) {
        $hwnd = [IntPtr]$row[1]
        Write-Host ("  {0,-25} {1,-9} {2,-6} {3,-6} {4,-6} {5,-5} {6,-4} {7}" -f `
            $row[0], $row[2], $row[3], $row[4], $row[5], $row[6], $row[7], ([Inspect]::MonitorInfo($hwnd)))
    }
}

$log = Join-Path $env:TEMP 'rustshell.log'
Write-Host ''
Write-Host '== Log (RUSTSHELL_TRACE=1) ==' -ForegroundColor Cyan
Write-Host "  plik: $log"
if (Test-Path $log) {
    $lines = Get-Content $log
    $logTime = (Get-Item $log).LastWriteTime
    $started = if ($processes.Count -gt 0) { $processes[0].StartTime } else { $null }
    Write-Host ("  linii: {0}, zapisany: {1:HH:mm:ss}" -f $lines.Count, $logTime)
    if ($started -and $logTime -lt $started) {
        Write-Host '  UWAGA: log jest starszy niz proces - ponizsze wpisy moga pochodzic z poprzedniego uruchomienia' -ForegroundColor Yellow
    }
    $theme = $lines | Where-Object { $_ -like 'theme:*' } | Select-Object -Last 1
    if ($theme) { Write-Host "  motyw:  $theme" }
    $click = $lines | Where-Object { $_ -like 'click *' } | Select-Object -Last 3
    foreach ($line in $click) { Write-Host "  klik:   $line" }
} else {
    Write-Host '  brak logu - uruchom z RUSTSHELL_TRACE=1, aby zobaczyc motyw, uklad i klikniecia' -ForegroundColor Yellow
}

Write-Host ''
Write-Host '== Referencja Win11 ==' -ForegroundColor Cyan
$reference = Join-Path (Split-Path -Parent $PSScriptRoot) 'docs\taskbar-reference.md'
if (Test-Path $reference) {
    Write-Host "  $reference"
    Select-String -Path $reference -Pattern '^\| (bar|start|search|app|tray|clock|right)\.' |
        ForEach-Object { Write-Host "  $($_.Line)" }
    Write-Host '  Odswiez pomiar: powershell -File tools\measure-taskbar.ps1 -SampleColors'
} else {
    Write-Host '  brak docs\taskbar-reference.md - uruchom tools\measure-taskbar.ps1' -ForegroundColor Yellow
}

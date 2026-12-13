param(
  [int]$From = 150,
  [int]$To = 700,
  [int]$Step = 8,
  [int]$Y = 1052
)
# Slides the pointer along the bar and prints the first Group hit of each run,
# read back from the trace log. No clicks, so nothing opens.
Add-Type @'
using System;
using System.Runtime.InteropServices;
public class SlideNative {
  [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr value);
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
}
'@
[void][SlideNative]::SetProcessDpiAwarenessContext([IntPtr](-4))
$log = Join-Path $env:TEMP 'rustshell.log'
$last = ''
for ($x = $From; $x -le $To; $x += $Step) {
  [void][SlideNative]::SetCursorPos($x, $Y)
  Start-Sleep -Milliseconds 35
  $line = (Get-Content $log -ErrorAction SilentlyContinue | Select-String -Pattern 'taskbar: hover' | Select-Object -Last 1)
  $text = if ($line) { $line.Line } else { '' }
  if ($text -match 'Group\((\d+)\)') {
    $group = $Matches[1]
    if ($group -ne $last) { "$x -> Group($group)"; $last = $group }
  } elseif ($text -match '-> None' -or $text -match 'Some\((\w+)') {
    $last = ''
  }
}

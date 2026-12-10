#requires -Version 5.1
<#
Measures the real Windows 11 taskbar into docs/taskbar-reference.md.

Two sources:
  1. UI Automation - BoundingRectangle of every taskbar element. The measuring
     process is not DPI aware, so Windows virtualises the rectangles to 96 dpi:
     the numbers are already in DIP.
  2. Optional pixel sampling of the taskbar screen area (-SampleColors).

The script is ASCII only on purpose: Windows PowerShell 5.1 parses .ps1 files as
ANSI when they have no BOM, so non-ASCII literals would break the parser.
#>
[CmdletBinding()]
param(
    [string]$Output = '',
    [switch]$SampleColors
)

$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName UIAutomationClient
Add-Type -AssemblyName UIAutomationTypes
if ($SampleColors) { Add-Type -AssemblyName System.Drawing }
Add-Type @"
using System;
using System.Runtime.InteropServices;
public static class Native {
  [DllImport("user32.dll", CharSet=CharSet.Unicode)]
  public static extern IntPtr FindWindowEx(IntPtr parent, IntPtr after, string cls, string title);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr hwnd);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr hwnd, out RECT rect);
  [DllImport("user32.dll")] public static extern uint GetDpiForWindow(IntPtr hwnd);
  [StructLayout(LayoutKind.Sequential)] public struct RECT { public int Left, Top, Right, Bottom; }
}
"@

if ([string]::IsNullOrWhiteSpace($Output)) {
    $here = if ($PSScriptRoot) { $PSScriptRoot } else { Split-Path -Parent $MyInvocation.MyCommand.Path }
    $Output = Join-Path $here '..\docs\taskbar-reference.md'
}

function Get-Bars {
    $result = @()
    foreach ($class in @('Shell_TrayWnd', 'Shell_SecondaryTrayWnd')) {
        $hwnd = [IntPtr]::Zero
        do {
            $hwnd = [Native]::FindWindowEx([IntPtr]::Zero, $hwnd, $class, $null)
            if ($hwnd -ne [IntPtr]::Zero -and [Native]::IsWindowVisible($hwnd)) {
                $rect = New-Object Native+RECT
                [void][Native]::GetWindowRect($hwnd, [ref]$rect)
                if (($rect.Right - $rect.Left) -gt 100) {
                    $result += [pscustomobject]@{
                        Class = $class; Handle = $hwnd
                        X = $rect.Left; Y = $rect.Top
                        W = $rect.Right - $rect.Left; H = $rect.Bottom - $rect.Top
                        Dpi = [Native]::GetDpiForWindow($hwnd)
                    }
                }
            }
        } while ($hwnd -ne [IntPtr]::Zero)
    }
    $result
}

function Walk {
    param($Element, [int]$Depth, [int]$MaxDepth)
    if ($null -eq $Element) { return }
    $rect = $Element.Current.BoundingRectangle
    $name = $Element.Current.Name
    if ($name.Length -gt 55) { $name = $name.Substring(0, 52) + '...' }
    $name = $name -replace '\|', '/'
    # Keep the report ASCII: the file is written as UTF-8 but console code pages
    # and PowerShell 5.1 string handling mangle non-ASCII names.
    $name = $name -replace '[^\x20-\x7E]', '?'
    [pscustomobject]@{
        Depth = $Depth
        Type = $Element.Current.ControlType.ProgrammaticName -replace 'ControlType\.', ''
        Name = $name
        Class = $Element.Current.ClassName
        Id = $Element.Current.AutomationId
        X = [int]$rect.X; Y = [int]$rect.Y
        W = [int]$rect.Width; H = [int]$rect.Height
    }
    if ($Depth -lt $MaxDepth) {
        $walker = [System.Windows.Automation.TreeWalker]::ControlViewWalker
        $child = $walker.GetFirstChild($Element)
        while ($null -ne $child) {
            Walk -Element $child -Depth ($Depth + 1) -MaxDepth $MaxDepth
            $child = $walker.GetNextSibling($child)
        }
    }
}

$bars = @(Get-Bars)
if ($bars.Count -eq 0) { throw 'No visible Shell_TrayWnd found.' }
$root = [System.Windows.Automation.AutomationElement]::RootElement
$primary = $bars | Sort-Object X | Select-Object -First 1

$elements = @()
foreach ($bar in $bars) {
    $cond = New-Object System.Windows.Automation.PropertyCondition(
        [System.Windows.Automation.AutomationElement]::NativeWindowHandleProperty, [int]$bar.Handle)
    $element = $root.FindFirst([System.Windows.Automation.TreeScope]::Children, $cond)
    if ($null -ne $element) { $elements += Walk -Element $element -Depth 0 -MaxDepth 4 }
}

$scale = [Math]::Round($primary.Dpi / 96.0, 2)

function Find-Element([string]$name, [string]$class) {
    $elements | Where-Object {
        ($name -eq '' -or $_.Name -like $name) -and ($class -eq '' -or $_.Class -eq $class)
    } | Select-Object -First 1
}

$start = Find-Element 'Start' ''
$search = Find-Element 'Wyszukaj*' ''
$clock = Find-Element '' 'SystemTray.OmniButton'
$overflow = Find-Element 'Poka*ukryte*' ''
$apps = @($elements | Where-Object { $_.Class -eq 'Taskbar.TaskListButtonAutomationPeer' })
$trayButtons = @($elements | Where-Object {
    $_.Class -like 'SystemTray.*' -and $_.Type -eq 'Button' -and $_.Class -ne 'SystemTray.OmniButton'
})
$primaryElements = @($elements | Where-Object {
    $_.W -gt 0 -and $_.X -ge $primary.X -and ($_.X + $_.W) -le ($primary.X + $primary.W)
})
$rightEdge = ($primaryElements | ForEach-Object { $_.X + $_.W } | Measure-Object -Maximum).Maximum

$lines = New-Object System.Collections.Generic.List[string]
$lines.Add('# Windows 11 taskbar reference - measurements')
$lines.Add('')
$lines.Add("Generated: $(Get-Date -Format 'yyyy-MM-dd HH:mm:ss')")
$lines.Add('')
$lines.Add('Produced by `tools/measure-taskbar.ps1`. Values are in DIP: the measuring')
$lines.Add('process is not DPI aware, so Windows virtualises rectangles to 96 dpi.')
$lines.Add('')
$lines.Add('## Bars')
$lines.Add('')
$lines.Add('| Class | x | y | Width | Height | DPI | Scale | Height (DIP) |')
$lines.Add('| --- | --- | --- | --- | --- | --- | --- | --- |')
foreach ($bar in $bars) {
    $barScale = [Math]::Round($bar.Dpi / 96.0, 2)
    $lines.Add("| $($bar.Class) | $($bar.X) | $($bar.Y) | $($bar.W) | $($bar.H) | $($bar.Dpi) | $barScale | $([Math]::Round($bar.H / $barScale, 1)) |")
}
$lines.Add('')
$lines.Add('## Measured tokens')
$lines.Add('')
$lines.Add('| Token | Value (DIP) | Source |')
$lines.Add('| --- | --- | --- |')
$lines.Add("| bar.height | $([Math]::Round($primary.H / $scale, 1)) | GetWindowRect |")
if ($start) { $lines.Add("| start.width | $($start.W) | UIA ToggleButton Start |") }
if ($search) { $lines.Add("| search.width | $($search.W) | UIA ToggleButton Wyszukaj |") }
if ($apps.Count -gt 0) {
    $width = ($apps | Group-Object W | Sort-Object Count -Descending | Select-Object -First 1).Name
    $height = ($apps | Group-Object H | Sort-Object Count -Descending | Select-Object -First 1).Name
    $pitch = if ($apps.Count -ge 2) { $apps[1].X - $apps[0].X } else { 0 }
    $lines.Add("| app.button | $width x $height | UIA TaskListButtonAutomationPeer, $($apps.Count) items |")
    $lines.Add("| app.pitch | $pitch | delta X between neighbours |")
}
if ($trayButtons.Count -gt 0) {
    $slot = ($trayButtons | Group-Object W | Sort-Object Count -Descending | Select-Object -First 1).Name
    $lines.Add("| tray.slot | $slot | UIA SystemTray.* buttons |")
}
if ($overflow) { $lines.Add("| tray.overflow | $($overflow.W) | UIA Pokaż ukryte ikony |") }
if ($clock) { $lines.Add("| clock.width | $($clock.W) | UIA SystemTray.OmniButton |") }
if ($clock) { $lines.Add("| right.margin | $($primary.W - ($clock.X - $primary.X + $clock.W)) | bar width minus clock right edge |") }
$lines.Add('')
$lines.Add('- Primary DPI scale: **' + $scale + '**.')
$lines.Add('- With transparency enabled the sampled bar colour follows the wallpaper,')
$lines.Add('  so treat the first histogram row as wallpaper-dependent, not a token.')
$lines.Add('')

if ($SampleColors) {
    $bitmap = New-Object System.Drawing.Bitmap $primary.W, $primary.H
    $graphics = [System.Drawing.Graphics]::FromImage($bitmap)
    $graphics.CopyFromScreen($primary.X, $primary.Y, 0, 0, $bitmap.Size)
    $graphics.Dispose()
    $counts = @{}
    for ($x = 0; $x -lt $bitmap.Width; $x += 2) {
        for ($y = 0; $y -lt $bitmap.Height; $y += 2) {
            $c = $bitmap.GetPixel($x, $y)
            $key = '{0:X2}{1:X2}{2:X2}' -f $c.R, $c.G, $c.B
            if ($counts.ContainsKey($key)) { $counts[$key]++ } else { $counts[$key] = 1 }
        }
    }
    $total = ($counts.Values | Measure-Object -Sum).Sum
    $lines.Add('## Colours (pixel sampling)')
    $lines.Add('')
    $lines.Add('| Colour | R | G | B | Share |')
    $lines.Add('| --- | --- | --- | --- | --- |')
    $counts.GetEnumerator() | Sort-Object Value -Descending | Select-Object -First 10 | ForEach-Object {
        $hex = $_.Key
        $r = [Convert]::ToInt32($hex.Substring(0, 2), 16)
        $g = [Convert]::ToInt32($hex.Substring(2, 2), 16)
        $b = [Convert]::ToInt32($hex.Substring(4, 2), 16)
        $share = [Math]::Round(100.0 * $_.Value / $total, 1)
        $lines.Add("| ``#$hex`` | $r | $g | $b | $share % |")
    }
    $lines.Add('')
}

$lines.Add('## Elements (UI Automation)')
$lines.Add('')
$lines.Add('| Depth | Type | Name | Class | AutomationId | x | y | Width | Height |')
$lines.Add('| --- | --- | --- | --- | --- | --- | --- | --- | --- |')
foreach ($element in $elements) {
    $indent = '&nbsp;' * ($element.Depth * 2)
    $lines.Add("| $($element.Depth) | $indent$($element.Type) | $($element.Name) | $($element.Class) | $($element.Id) | $($element.X) | $($element.Y) | $($element.W) | $($element.H) |")
}
$lines.Add('')

$directory = Split-Path -Parent $Output
if (-not (Test-Path $directory)) { New-Item -ItemType Directory -Path $directory -Force | Out-Null }
$resolved = [System.IO.Path]::GetFullPath($Output)
[System.IO.File]::WriteAllLines($resolved, $lines, (New-Object System.Text.UTF8Encoding($false)))
Write-Host "Saved: $resolved"

$elements | Select-Object -First 25 | Format-Table Type, Name, Class, X, W, H -AutoSize

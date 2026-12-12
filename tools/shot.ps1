param(
  [int]$X = 0,
  [int]$Y = 0,
  [int]$Width = 0,
  [int]$Height = 0,
  [string]$Out = "$env:TEMP\rustshell-shot.png",
  [int]$Scale = 1
)
# Grabs a screen region (all monitors when width/height are 0) into a PNG.
# The process is made per-monitor DPI aware first, so the numbers are physical
# pixels on every monitor; a non-aware process gets virtualised coordinates and
# captures the wrong area on a scaled display.
Add-Type @'
using System;
using System.Runtime.InteropServices;
public class DpiAware {
  [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr value);
}
'@
[void][DpiAware]::SetProcessDpiAwarenessContext([IntPtr](-4))
Add-Type -AssemblyName System.Drawing
Add-Type -AssemblyName System.Windows.Forms
if ($Width -le 0 -or $Height -le 0) {
  $bounds = [System.Windows.Forms.SystemInformation]::VirtualScreen
  $X = $bounds.X; $Y = $bounds.Y; $Width = $bounds.Width; $Height = $bounds.Height
}
$bmp = New-Object System.Drawing.Bitmap $Width, $Height
$gfx = [System.Drawing.Graphics]::FromImage($bmp)
$gfx.CopyFromScreen($X, $Y, 0, 0, (New-Object System.Drawing.Size $Width, $Height))
$gfx.Dispose()
if ($Scale -gt 1) {
  $big = New-Object System.Drawing.Bitmap ($Width * $Scale), ($Height * $Scale)
  $g2 = [System.Drawing.Graphics]::FromImage($big)
  $g2.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::NearestNeighbor
  $g2.PixelOffsetMode = [System.Drawing.Drawing2D.PixelOffsetMode]::Half
  $g2.DrawImage($bmp, 0, 0, $Width * $Scale, $Height * $Scale)
  $g2.Dispose()
  $bmp.Dispose()
  $bmp = $big
}
$bmp.Save($Out, [System.Drawing.Imaging.ImageFormat]::Png)
$bmp.Dispose()
Write-Output "$Out ${Width}x${Height} from ${X},${Y}"

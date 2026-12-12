param(
  [switch]$Remove,
  [switch]$Status,
  [string]$Arguments = '--replace'
)
# Starts RustShell's bar at logon with Explorer's taskbar hidden.
#
# It does NOT change the Winlogon "Shell" value: Explorer stays the shell, so
# the desktop, wallpaper, File Explorer and every shell dialog keep working.
# Only the taskbar windows are hidden by RustShell itself (see --replace).
#
#   -Status  is the shortcut installed?
#   -Remove  delete the shortcut
#   (default) install / update it
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$exe = Join-Path $root 'target\release\rustshell.exe'
$startup = [Environment]::GetFolderPath('Startup')
$link = Join-Path $startup 'RustShell.lnk'

if ($Status) {
  if (Test-Path $link) {
    $shell = New-Object -ComObject WScript.Shell
    $shortcut = $shell.CreateShortcut($link)
    "installed: $link"
    "target:    $($shortcut.TargetPath)"
    "arguments: $($shortcut.Arguments)"
  } else {
    'not installed'
  }
  return
}

if ($Remove) {
  if (Test-Path $link) {
    Remove-Item $link -Force
    "removed $link"
  } else {
    'nothing to remove'
  }
  return
}

if (-not (Test-Path $exe)) {
  throw "build first: cargo build --release ($exe missing)"
}

$shell = New-Object -ComObject WScript.Shell
$shortcut = $shell.CreateShortcut($link)
$shortcut.TargetPath = $exe
$shortcut.Arguments = $Arguments
$shortcut.WorkingDirectory = $root
$shortcut.WindowStyle = 7
$shortcut.Description = 'RustShell taskbar (replaces the Explorer taskbar)'
$shortcut.Save()
"installed $link -> $exe $Arguments"

# RustShell

A custom Windows shell written in Rust — an attempt to replace `explorer.exe` with a lighter, faster, and more configurable alternative.

## Status

Early development. Taskbar, launcher, window grouping, multi-monitor support, system tray, context menus and the clock/calendar flyout are in place.

## Goals

- Programmatic UI (Direct2D / DirectWrite) instead of WebView/HTML.
- Event-driven rendering with near-zero idle CPU.
- Lazy-loaded modules instead of a tree of always-on helper processes.
- Measured RAM/CPU budget per module.

## Shell components (milestone 4)

### Taskbar

- One bar per monitor, each registered as an **AppBar** and reserving space on its own monitor. Bars are created and removed dynamically on display changes.
- Window buttons are **grouped by executable path** (`ApplicationFrameWindow` stays ungrouped) and show a count badge.
- Click behavior: an active single window minimizes/restores; an active group cycles through its windows; an inactive group restores its last active window (`SwitchToThisWindow`).
- Icons come from `WM_GETICON`, then the window class, then the executable icon (all cached per key), and are drawn through a GDI-compatible Direct2D target.
- Stable button order, hover highlight, DPI and display-change handling; the bar height follows the **monitor's** DPI, not the window's (which is still on the primary monitor during creation).
- Event-driven updates through `SetWinEventHook` (foreground, create, destroy, show, hide, title change, move-end) with a coalesced refresh; the 1 Hz timer only repaints when the clock minute changes.

### Context menus

- Custom Direct2D popup (`src/menu.rs`) with DirectWrite-measured widths, hover, separators, `Esc` and click-outside dismissal (mouse capture).
- Right-click a task button: every window of the group (active one bulleted), *Minimalizuj wszystko*, *Przywróć wszystko*, *Zamknij…*.
- Right-click the bar background: *Odśwież przyciski*, *Zakończ RustShell*.

### Clock & calendar

- Clicking the clock opens a flyout with a live clock, the full Polish date and a month grid with week navigation (arrows, mouse wheel, `←`/`→`), today highlighted and click-to-mark days.
- Date math is plain integer arithmetic (Howard Hinnant's civil-from-days), so there is no chrono dependency; month names are Polish.

### System tray

- RustShell hosts a `Shell_TrayWnd` window, so `Shell_NotifyIcon` finds it with `FindWindow` and forwards `WM_COPYDATA` registrations — no application changes needed.
- The payload Windows sends is **not** the caller's `NOTIFYICONDATAW`: it carries an 8-byte header and the 32-bit shell layout (window handle is 4 bytes). The decoder accepts both that packed form and a plain native structure, validating the window handle.
- Icons are copied with `CopyIcon`, clicks are forwarded to the owner's callback message honouring `NOTIFYICON_VERSION_4` packing (position in `wParam`/`lParam`), and hover shows the icon's tooltip.
- Applications that were started *before* RustShell still report to Explorer; anything launched afterwards registers here.

### Launcher

- Opened from the Start button; anchored above the bar on that bar's monitor (below it with `--top`).
- Lists Start Menu shortcuts from the user and machine profiles (`.lnk`, `.url`) plus **UWP/packaged apps** from `shell:AppsFolder`, with `SHGetFileInfoW` and `IShellItemImageFactory` icons.
- Preloads the catalog at startup so the first open is instant.
- Type to filter; `Up`/`Down`/`PgUp`/`PgDn`/`Home`/`End` navigate; `Enter` launches; `Esc` closes.
- Closes on focus loss; clicking Start again closes it without reopening.
- Direct2D rendering with DWM rounded corners; popups re-place themselves on `WM_DPICHANGED` so mixed-DPI setups stay crisp instead of being bitmap-scaled by DWM.

Run it:

```powershell
cargo run --release
```

| Flag           | Effect                                          |
| -------------- | ----------------------------------------------- |
| `--top`        | dock the bars to the top edge                   |
| `--overlay`    | do not reserve screen space (floating bars)     |
| `--height=48`  | bar height in DIPs, clamped to 24–96            |
| `--tray-demo`  | register a test tray icon via `Shell_NotifyIcon` |

Set `RUSTSHELL_TRACE=1` to append shell events (AppBar positioning, tray registrations, click routing) to `%TEMP%\rustshell.log`. The `--tray-demo` icon appends every forwarded click to `%TEMP%\rustshell-tray-demo.log`, which makes the whole tray round trip observable from the outside.

Measured on Windows 11, i7-12650H, two monitors (1920×1080 @ 100% and 3840×2160 @ 200%): steady state with two bars is **~85 MB working set / ~88 MB private, 21 threads, ~0.003% of one core when idle**; the event hooks add at most ~0.3% of one core while the desktop is in active use (~0.02% of the 16-thread system). Direct2D and DirectWrite factories are shared process-wide. Flyouts and the launcher add no measurable idle CPU while closed. Explorer's taskbar stays visible during development; RustShell docks directly above it and reserves 48 DIPs per monitor.

## Build

Requires Windows 11 and a stable Rust toolchain.

```powershell
cargo build --release
```

## Replacing the Explorer taskbar

```
tools\replace-taskbar.ps1            # stop RustShell, start it with --replace
tools\replace-taskbar.ps1 -Status    # which bars are visible, work area
tools\replace-taskbar.ps1 -Restore   # show Explorer's bar again
tools\install-autostart.ps1          # start RustShell --replace at logon
tools\install-autostart.ps1 -Remove  # undo that
```

`--replace` hides `Shell_TrayWnd` and every `Shell_SecondaryTrayWnd` but leaves
Explorer running, therefore the desktop, wallpaper, File Explorer and the shell
dialogs keep working. Explorer keeps its 48 px appbar reservation while its bar
is hidden (measured: work area `0,0-1920,1032`), so the bar docks to the bottom
edge of the monitor and maximised windows stop exactly above it — no
`SPI_SETWORKAREA` hack and no second appbar.

If RustShell is killed hard (Task Manager) the native bar stays hidden;
`rustshell.exe --restore-taskbar` shows it again. A normal exit restores it
automatically.

Other flags: `--overlay` (float above Explorer's bar), `--top`, `--auto-hide`,
`--height=<dip>`, `--theme=dark|light|auto`, `--fix-wallpaper`,
`--tray-demo=N` / `--tray-demo-hidden=N`, `--notify-demo`.

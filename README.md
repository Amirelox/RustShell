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
- Right-click a task button: every window of the group (active one bulleted), that app's recent documents, *Minimize all* / *Restore all*, *Close window* / *Close all windows*, *Pin to taskbar* / *Unpin from taskbar*.
- The recent-documents list comes from `SHGetFolderPath(Recent)` + `AssocQueryString`, which costs tens of milliseconds on a busy profile. It is therefore resolved in a background thread (`src/jumplist.rs`), cached per executable with a TTL, and warmed for every button when the window list refreshes, so opening the menu only reads the cache: **3 ms** to build, **6 ms** to on-screen on the development machine.
- The prefetch is guarded by `jumplist::needs_prefetch`, so a repaint caused by a finished prefetch cannot queue the next one (idle CPU stays at 0 ms/s).
- Right-click the bar background: *Task Manager*, *Taskbar settings*, *Refresh buttons*, *Exit RustShell*.
- The whole UI is English; application names still come from the Start Menu shortcuts and therefore keep the system language.

### Clock & calendar

- Clicking the clock opens a flyout with a live clock, the full date and a month grid with week navigation (arrows, mouse wheel, `←`/`→`), today highlighted and click-to-mark days.
- Date math is plain integer arithmetic (Howard Hinnant's civil-from-days), so there is no chrono dependency.

### System tray

- RustShell hosts a `Shell_TrayWnd` window, so `Shell_NotifyIcon` finds it with `FindWindow` and forwards `WM_COPYDATA` registrations — no application changes needed.
- The payload Windows sends is **not** the caller's `NOTIFYICONDATAW`: it carries an 8-byte header and the 32-bit shell layout (window handle is 4 bytes). The decoder accepts both that packed form and a plain native structure, validating the window handle.
- Icons are copied with `CopyIcon`, clicks are forwarded to the owner's callback message honouring `NOTIFYICON_VERSION_4` packing (position in `wParam`/`lParam`), and hover shows the icon's tooltip.
- Icons that report `NIS_HIDDEN` (or that the user dragged to the chevron) live in the hidden-icons flyout (`src/overflow.rs`): a 4-column grid anchored to the chevron with tooltips and the same click forwarding.
- Dragging works like Explorer: a tray icon dropped on the chevron is hidden, an icon dragged out of the flyout returns to the bar. The choice is stored as a `T` row in `%APPDATA%\RustShell\pins.txt`, so it survives restarts even when the application does not set `NIS_HIDDEN` itself.
- Applications that were started *before* RustShell still report to Explorer; anything launched afterwards registers here.

### Launcher

- Opened from the Start button; anchored above the bar on that bar's monitor (below it with `--top`).
- Lists Start Menu shortcuts from the user and machine profiles (`.lnk`, `.url`) plus **UWP/packaged apps** from `shell:AppsFolder`, with `SHGetFileInfoW` and `IShellItemImageFactory` icons.
- Preloads the catalog at startup so the first open is instant.
- Three views behind the tab strip: **Home** (8-column pinned grid, then Recent with relative times), **All apps** (alphabetical list with a sticky letter and wheel scrolling) and **Categories** (eight cards that drill into an app list). Categories are keyword-matched against the app name *and* the shortcut path, so the Start Menu folder ("Steam", "Java", "Administrative Tools") also counts; names Windows gives its own apps in Polish are covered too.
- Pinning happens from the Start tile menu, the taskbar button menu, or `Ctrl`-click on the taskbar; pinned names written by older builds are migrated to English on load (`pins::localize`).
- Type to filter; `Up`/`Down`/`PgUp`/`PgDn`/`Home`/`End` navigate; `Enter` launches; `Esc` closes.
- Closes on focus loss; clicking Start again closes it without reopening.
- Direct2D rendering with DWM rounded corners; popups re-place themselves on `WM_DPICHANGED` so mixed-DPI setups stay crisp instead of being bitmap-scaled by DWM.

Run it:

```powershell
cargo run --release
```

| Flag                    | Effect                                                        |
| ----------------------- | ------------------------------------------------------------- |
| `--top`                 | dock the bars to the top edge                                 |
| `--overlay`             | do not reserve screen space (floating bars)                    |
| `--auto-hide`           | hide the bar until the pointer touches the edge                |
| `--replace`             | hide Explorer's bars and take over (see below)                 |
| `--restore-taskbar`     | show Explorer's bars again and exit                            |
| `--height=48`           | bar height in DIPs, clamped to 24-96                           |
| `--theme=dark\|light\|auto` | force a palette, otherwise follow the registry              |
| `--buttons=all\|primary\|current` | which windows appear on each bar (default all)        |
| `--no-fullscreen-hide`  | keep the bar visible over fullscreen apps                     |
| `--fix-wallpaper`       | repair a black desktop after a display change                  |
| `--tray-demo[=N]`       | register N test tray icons via `Shell_NotifyIcon`              |
| `--tray-demo-hidden=N`  | the same, flagged `NIS_HIDDEN` so they land in the flyout      |
| `--notify-demo`         | post two test notifications                                    |
| `--qs-demo`             | open Quick Settings on start, for screenshots                  |
| `--panel-demo`          | open the notification centre on start                          |
| `--progress-demo`       | animate a taskbar progress bar and a badge                     |

Set `RUSTSHELL_TRACE=1` to append shell events (AppBar positioning, tray registrations, click routing, menu build time) to `%TEMP%\rustshell.log`. The `--tray-demo` icon appends every forwarded click to `%TEMP%\rustshell-tray-demo.log`, which makes the whole tray round trip observable from the outside.

Helper scripts: `tools\shot.ps1` (DPI-aware region screenshot), `tools\click.ps1`, `tools\drag.ps1`, `tools\menu-timing.ps1` (click-to-visible latency of the task button menu), `tools\probe-hits.ps1` (reads the bar's hit test for a row of points), `tools\dump-windows.ps1`.

Measured on Windows 11, i7-12650H, two monitors (1920×1080 @ 100% and 3840×2160 @ 200%): steady state with two bars is **~89 MB working set, 24 threads, 0 ms of CPU per 15 s when idle**; the event hooks add at most ~0.3% of one core while the desktop is in active use. Direct2D and DirectWrite factories are shared process-wide, and flyouts add no measurable idle CPU while closed. The task button menu is visible 6 ms after the right click.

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
automatically. A 1 Hz watchdog re-hides any bar Explorer re-shows, and the bar
still steps aside for fullscreen apps (`SHQueryUserNotificationState` plus an
exact monitor-rect test, so a maximised window that overhangs its monitor by the
resize border does not count).

The bar never registers an AppBar in this mode — Explorer's reservation is
already there — so there is exactly one reservation per monitor and no flicker
when RustShell starts.

The full flag list is in the table above; `--replace` and `--restore-taskbar`
are the two that matter for day-to-day use.

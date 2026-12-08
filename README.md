# RustShell

A custom Windows shell written in Rust — an attempt to replace `explorer.exe` with a lighter, faster, and more configurable alternative.

## Status

Early development. Taskbar, launcher, window grouping and multi-monitor support are in place.

## Goals

- Programmatic UI (Direct2D / DirectWrite) instead of WebView/HTML.
- Event-driven rendering with near-zero idle CPU.
- Lazy-loaded modules instead of a tree of always-on helper processes.
- Measured RAM/CPU budget per module.

## Shell components (milestone 3)

### Taskbar

- One bar per monitor, each registered as an **AppBar** and reserving space on its own monitor. Bars are created and removed dynamically on display changes.
- Window buttons are **grouped by executable path** (`ApplicationFrameWindow` stays ungrouped) and show a count badge.
- Click behavior: an active single window minimizes/restores; an active group cycles through its windows; an inactive group restores its last active window (`SwitchToThisWindow`).
- Icons come from `WM_GETICON` / the window class and are drawn through a GDI-compatible Direct2D target.
- Stable button order, hover highlight, DPI and display-change handling.
- Event-driven updates through `SetWinEventHook` (foreground, create, destroy, show, hide, title change, move-end) with a coalesced refresh; the 1 Hz timer only repaints when the clock minute changes.

### Launcher

- Opened from the Start button; anchored above the bar on that bar's monitor (below it with `--top`).
- Lists Start Menu shortcuts from the user and machine profiles (`.lnk`, `.url`) plus **UWP/packaged apps** from `shell:AppsFolder`, with `SHGetFileInfoW` and `IShellItemImageFactory` icons.
- Preloads the catalog at startup so the first open is instant.
- Type to filter; `Up`/`Down`/`PgUp`/`PgDn`/`Home`/`End` navigate; `Enter` launches; `Esc` closes.
- Closes on focus loss; clicking Start again closes it without reopening.
- Direct2D rendering with DWM rounded corners.

Run it:

```powershell
cargo run --release
```

| Flag           | Effect                                          |
| -------------- | ----------------------------------------------- |
| `--top`        | dock the bars to the top edge                   |
| `--overlay`    | do not reserve screen space (floating bars)     |
| `--height=48`  | bar height in DIPs, clamped to 24–96            |

Measured on Windows 11, i7-12650H, two monitors, 1920×1080 @ 100%: steady state with two bars is **~85 MB working set / ~90 MB private, 22 threads, ~0.3% of one core** while the desktop is in active use (~0.02% of the 16-thread system). Direct2D and DirectWrite factories are shared process-wide. The launcher adds no measurable idle CPU while closed. Explorer's taskbar stays visible during development; RustShell docks directly above it and reserves 48 px per monitor.

## Build

Requires Windows 11 and a stable Rust toolchain.

```powershell
cargo build --release
```

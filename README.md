# RustShell

A custom Windows shell written in Rust — an attempt to replace `explorer.exe` with a lighter, faster, and more configurable alternative.

## Status

Early development. The first component being built is a custom **taskbar**.

## Goals

- Programmatic UI (Direct2D / DirectWrite) instead of WebView/HTML.
- Event-driven rendering with near-zero idle CPU.
- Lazy-loaded modules instead of a tree of always-on helper processes.
- Measured RAM/CPU budget per module.

## Taskbar (milestone 2)

- Registers as a Windows **AppBar** and reserves screen space (bottom edge by default).
- Renders with **Direct2D / DirectWrite** — no WebView, no HTML.
- **Start button** (accent glyph) opens the native Start menu; placeholder for the future custom launcher.
- **Window buttons** for every taskbar-eligible window, with icons from `WM_GETICON` / the window class, drawn through a GDI-compatible Direct2D target.
- Clicking the active button minimizes it; clicking another window restores and activates it (`SwitchToThisWindow`).
- Hover highlight, DPI and display-change handling.
- Event-driven: `SetWinEventHook` (foreground, create, destroy, show, hide, title change) triggers a coalesced refresh; the 1 Hz timer repaints only when the displayed minute changes.
- No branding label on the bar — Start, window buttons and the clock only.
- Right-click exits and releases the reserved screen space.

Run it:

```powershell
cargo run --release
```

| Flag           | Effect                                          |
| -------------- | ----------------------------------------------- |
| `--top`        | dock the bar to the top edge                    |
| `--overlay`    | do not reserve screen space (floating bar)      |
| `--height=48`  | bar height in DIPs, clamped to 24–96            |

Measured on Windows 11, i7-12650H, 1920×1080 @ 100%: **~36 MB private RAM, 7 threads, 0.000% idle CPU** (30 s sample with window hooks active). Explorer's taskbar stays visible during development; RustShell docks directly above it and reserves 48 px.

## Build

Requires Windows 11 and a stable Rust toolchain.

```powershell
cargo build --release
```

# RustShell

A custom Windows shell written in Rust — an attempt to replace `explorer.exe` with a lighter, faster, and more configurable alternative.

## Status

Early development. The first component being built is a custom **taskbar**.

## Goals

- Programmatic UI (Direct2D / DirectWrite) instead of WebView/HTML.
- Event-driven rendering with near-zero idle CPU.
- Lazy-loaded modules instead of a tree of always-on helper processes.
- Measured RAM/CPU budget per module.

## Taskbar (milestone 1)

The first component is a taskbar that:

- registers as a Windows **AppBar** and reserves screen space (bottom edge by default),
- renders with **Direct2D / DirectWrite** — no WebView, no HTML,
- shows a clock and repaints only when the displayed minute changes,
- handles DPI and display changes,
- exits on right-click.

Run it:

```powershell
cargo run --release
```

| Flag           | Effect                                          |
| -------------- | ----------------------------------------------- |
| `--top`        | dock the bar to the top edge                    |
| `--overlay`    | do not reserve screen space (floating bar)      |
| `--height=48`  | bar height in DIPs, clamped to 24–96            |

Measured on Windows 11, i7-12650H, 1920×1080 @ 100%: **~38 MB private RAM, 4 threads, 0.000% idle CPU** (10 s sample). Explorer's taskbar stays visible during development; RustShell docks directly above it and reserves 48 px.

## Build

Requires Windows 11 and a stable Rust toolchain.

```powershell
cargo build --release
```

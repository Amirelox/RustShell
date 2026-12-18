<div align="center">

# RustShell

**A native Windows 11 shell written in Rust.** Taskbar, Start menu, system tray, notifications, window previews and a file manager — rendered with Direct2D and DirectWrite. No WebView, no Electron, no helper processes.

[![Platform](https://img.shields.io/badge/platform-Windows%2011-0078D4?style=flat-square&logo=windows11&logoColor=white)](#requirements)
[![Rust](https://img.shields.io/badge/language-Rust%20stable-orange?style=flat-square&logo=rust&logoColor=white)](https://www.rust-lang.org)
[![Renderer](https://img.shields.io/badge/renderer-Direct2D%20%2B%20DirectWrite-2F6BFF?style=flat-square)](#architecture)
[![Idle CPU](https://img.shields.io/badge/idle%20CPU-0%20ms%2Fs-brightgreen?style=flat-square)](#performance)

[Overview](#overview) · [Screenshots](#screenshots) · [Motion design](#motion-design) · [Features](#features) · [Quick start](#quick-start) · [Replacing the Windows taskbar](#replacing-the-windows-taskbar) · [Configuration](#configuration) · [Architecture](#architecture) · [Performance](#performance) · [Development](#development)

<br>

<a href="docs/media/motion.gif"><img src="docs/media/motion.gif" width="880" alt="RustShell motion reel — the four-square mark assembles, the wordmark rises, then the real taskbar, Start menu, previews, Quick Settings and notifications move across six scenes"></a>

<sub><b>Motion reel</b> — a designed motion piece for RustShell: the four-square mark, typography and the real UI, set in motion and rendered from code.</sub>

</div>

---

## Overview

RustShell replaces the Windows 11 taskbar with one process written from scratch. It is not a skin over Explorer: the bar, every flyout and every window in between are our own HWNDs, laid out to Windows 11's measured geometry and painted by our own Direct2D code.

| Shell component | Status | Module |
| --- | --- | --- |
| Taskbar | ✅ one AppBar per monitor, grouping, drag & drop, auto-hide, fullscreen hiding | `src/taskbar.rs` |
| Start menu & app launcher | ✅ Home / All apps / Categories, search, pinning | `src/launcher.rs` |
| System tray | ✅ shell host, hidden-icons flyout, tooltips, V4 click forwarding | `src/tray.rs`, `src/overflow.rs` |
| Context menus & jump lists | ✅ task-button menu, bar menu, recent documents | `src/menu.rs`, `src/jumplist.rs` |
| Window previews | ✅ live DWM thumbnails, close button, middle-click close | `src/previews.rs` |
| Aero Peek | ✅ live desktop thumbnail over the show-desktop strip | `src/peek.rs` |
| Notification center & calendar | ✅ bell or clock opens history, calendar and the Focus footer | `src/notify.rs`, `src/calendar.rs` |
| Quick Settings | ✅ 3×2 tiles with pagination, brightness & volume sliders, battery + gear footer | `src/quicksettings.rs` |
| Task View & virtual desktops | ✅ live thumbnail grid, previous / next / new desktop | `src/taskview.rs`, `src/desktops.rs` |
| Volume & brightness OSD | ✅ media-key overlay | `src/osd.rs` |
| Input indicator | ✅ keyboard-layout chip, click cycles the layout | `src/input.rs` |
| Shell hotkeys | ✅ `Win+T`, `Win+B`, `Win+1…9`, arrow navigation | `src/keyboard.rs` |
| Progress & badges on buttons | ✅ `RS_NOTIFY_PROGRESS` messages over the tray protocol | `src/progress.rs` |
| File manager | ✅ tabs, dual pane, previews, own Recycle Bin, undo, built-in ZIP reader, Explorer verbs | `src/files.rs`, `src/fsops.rs`, `src/archive.rs` |

**Out of scope on purpose:** the desktop (wallpaper, icons), the shell dialogs and File Explorer's own window keep running inside `explorer.exe`. In `--replace` mode RustShell hides only the Explorer taskbars, so a crash in the shell can never take the desktop down — and a tiny watchdog process brings Explorer's bar back if the shell dies without restoring it. A [wallpaper guard](src/wallpaper.rs) checks at startup that the file configured as wallpaper still exists, so a stale registry reference is reported instead of turning the desktop black the moment the bar reserves its space.

<p align="center"><img src="docs/media/taskbar.png" alt="RustShell taskbar — primary bar, 1920×48 at 100% DPI" width="100%"></p>

## Screenshots

<table>
  <tr>
    <td align="center" width="50%"><img src="docs/media/start-home.png" width="380" alt="Start menu — Home"><br><b>Start — Home</b><br><sub>8-column pinned grid and recent apps with relative times</sub></td>
    <td align="center" width="50%"><img src="docs/media/start-all-apps.png" width="380" alt="Start menu — All apps"><br><b>Start — All apps</b><br><sub>Alphabetical list with a sticky letter</sub></td>
  </tr>
  <tr>
    <td align="center" width="50%"><img src="docs/media/start-categories.png" width="380" alt="Start menu — Categories"><br><b>Start — Categories</b><br><sub>Eight category cards</sub></td>
    <td align="center" width="50%"><img src="docs/media/start-category.png" width="380" alt="Start menu — Development category"><br><b>Categories → Development</b><br><sub>Keyword matching on app name and shortcut path</sub></td>
  </tr>
  <tr>
    <td align="center" width="50%"><img src="docs/media/previews.png" width="380" alt="Window previews"><br><b>Window previews</b><br><sub>Live DWM thumbnails, a close button on every card</sub></td>
    <td align="center" width="50%"><img src="docs/media/context-menu.png" width="180" alt="Task-button menu"><br><b>Task-button menu</b><br><sub>Windows, recent documents, pin and <i>End task</i></sub></td>
  </tr>
  <tr>
    <td align="center" width="50%"><img src="docs/media/quick-settings.png" width="300" alt="Quick Settings"><br><b>Quick Settings</b><br><sub>3×2 tiles with pagination, sliders, battery and gear</sub></td>
    <td align="center" width="50%"><img src="docs/media/notifications.png" width="380" alt="Notification center"><br><b>Notification center</b><br><sub>History on the left, calendar with the Focus footer on the right</sub></td>
  </tr>
</table>

Every image above is taken from the live shell by [`tools/make-media.py`](tools/make-media.py) — window rectangles are grabbed with `BitBlt` while the real UI is driven with synthetic input, then composed onto clean cards so nothing of the desktop wallpaper leaks in.

## Motion design

*Motion design* — the craft of setting graphic design, typography and interface in motion to communicate and direct attention — lives in RustShell on two levels: a **motion language** the shell implements at runtime, and a **motion reel** that presents the product through movement instead of a screen recording.

### The reel

The 16-second reel at the top of this README is designed and rendered entirely in code by [`tools/make-motion.py`](tools/make-motion.py) — no video editor, just Pillow, the reel's own easing curves and the screenshots from `docs/media/`.

| Chapter | What moves |
| --- | --- |
| Intro | the four-square mark flies together square by square, springs into place and sends two accent rings across the canvas; the wordmark rises letter by letter; the accent rule draws out and the tagline follows |
| 01 — Taskbar | two magnified slices of the real bar float in on soft shadows: first the app buttons, then the tray and clock. A hover pill glides from Notepad to Brave while the app icons stay on top of the highlight and a pointer dot follows |
| 02 — Start menu | the Start panel rises out of the docked bar; the pointer clicks *All apps* and *Categories*, and each view slides in as the previous one fades away early |
| 03 — Windows | preview cards and the task menu enter from opposite sides; the pointer clicks the × on a preview card, then glides down to *End task* |
| 04 — Control | the notification panel and Quick Settings settle side by side, staggered, as the chapter dashes advance |
| Outro | the mark reassembles, the wordmark, tagline and repository link appear, everything fades back to the empty canvas — the exact first frame, so the loop has no seam |

The rules the reel follows are the shell's own design tokens: the `#0E0E10` canvas and `#D0000C` accent sampled from the running taskbar, Segoe UI for display and body, Cascadia Mono for tracked labels, cubic ease-out entrances of 240–660 ms, a spring on scale only (`ease-out-back`), 60–75 ms stagger per line, 400 ms exits that drift 20 px while fading — and red reserved for the mark, the accent rule, the active chapter dash and the hover indicator. It renders at 2× (2560×1440) and downsamples with Lanczos for clean edges; the GIF is quantised to a hybrid 256-colour palette (half MEDIANCUT for the dark gradients and text antialiasing, half MAXCOVERAGE for the icon colours, no dithering so frame deltas stay compressible) — 1280×720, 25 fps, ~4 MB. The same system renders two companion pieces: the [Files reel](#file-manager) (the file manager in four chapters) and the [benchmark chart](#file-operations-vs-the-windows-shell) (the speed difference between the engines as a bar race).

### In the shell

The interface moves the way Windows 11 does, and never at the cost of input latency.

| Interaction | Motion | Where |
| --- | --- | --- |
| Start menu, context menus, Quick Settings, hidden-icons flyout, calendar window | Fade-in: 8 steps × 16 ms (≈ 128 ms), alpha 0 → 255 | `src/anim.rs` (`anim::fade_in`) |
| Hover, pressed and selection states on the bar | Instant — repainted inside the same `WM_MOUSEMOVE` | `src/taskbar.rs` |
| Window previews, notification center, Task View | Appear immediately — they follow a 300 ms hover or a click and must not feel delayed | `src/previews.rs`, `src/notify.rs`, `src/taskview.rs` |
| Reduced motion | Honours *Settings → Accessibility → Visual effects → Animation effects* (`SPI_GETCLIENTAREAANIMATION`); with animations off, flyouts appear at full opacity at once | `src/anim.rs` |

How the fade works: when a flyout becomes visible, `fade_in` switches the window to `WS_EX_LAYERED` and a 16 ms timer steps its alpha from 0 to 255 over eight frames with `SetLayeredWindowAttributes`. The blending is done by DWM, not by us, so the whole animation costs the UI thread eight timer ticks and no per-pixel work. The [live walkthrough](docs/media/demo.gif) in the screenshots section is a raw recording of that fade on the Start menu; the reel at the top stages the same timing as a designed piece.

## Features

### Taskbar

- One bar per monitor, each registered as an **AppBar** and reserving space on its own monitor. Bars are created and removed dynamically on display changes.
- Window buttons are **grouped by executable path** (`ApplicationFrameWindow` stays ungrouped) and show a count badge.
- Click behaviour: an active single window minimizes/restores; an active group cycles through its windows; an inactive group restores its last active window (`SwitchToThisWindow`).
- Icons come from `WM_GETICON`, then the window class, then the executable icon (all cached per key), and are drawn through a GDI-compatible Direct2D target.
- `rustshell.exe` embeds its application icon and version resource (`assets/rustshell.ico`, compiled by `build.rs`; regenerate with `python tools/make-icon.py`). The bar ships with a built-in **RustShell Files** pin pointing at the shell itself: clicking it opens the file manager in-process, and the open window appears as its own taskbar button with the app icon.
- Stable button order, hover highlight, DPI and display-change handling; the bar height follows the **monitor's** DPI, not the window's (which is still on the primary monitor during creation).
- Event-driven updates through `SetWinEventHook` (foreground, create, destroy, show, hide, title change, move-end) with a coalesced refresh; the 1 Hz timer only repaints when the clock minute changes.
- Right-clicking a button ends with **End task**: every window of the group gets `WM_CLOSE`, and anything still alive 900 ms later is terminated (the UWP host is skipped — killing it would take every packaged window down).
- **Aero Peek**: hovering the show-desktop strip overlays the monitor with a live DWM thumbnail of the desktop window, so the desktop shows through every window without minimising anything. The overlay is click-through and hides itself after 45 s if a mouse message is ever lost.
- **Input language chip** (`PL`, `EN`): shown next to the tray once more than one layout is installed, and it reads the layout of the *foreground* window's thread — the one the user actually types with. Clicking it cycles `WM_INPUTLANGCHANGEREQUEST`.
- The tray, the chevron and the network/volume/battery cluster live on the **primary** bar only, like Windows; `--tray-all-displays` or `"trayAllDisplays": true` in `taskbar.json` opts out. The clock stays on every bar.
- The bars accept **dropped files** (`WS_EX_ACCEPTFILES`): dropping a document on a button launches that app with the file as its argument, the same gesture Explorer supports.
- **Auto-hide per monitor**, hiding when a fullscreen app owns the monitor, and `--buttons=all|primary|current` to choose which windows appear on which bar.

### Start menu

- Opened from the Start button; anchored above the bar on that bar's monitor (below it with `--top`). Every open starts on **Home**.
- Lists Start Menu shortcuts from the user and machine profiles (`.lnk`, `.url`) plus **UWP/packaged apps** from `shell:AppsFolder`, with `SHGetFileInfoW` and `IShellItemImageFactory` icons. The catalog is preloaded at startup so the first open is instant.
- Three views behind the tab strip: **Home** (8-column pinned grid, then Recent with relative times), **All apps** (alphabetical list with a sticky letter and wheel scrolling) and **Categories** (eight cards that drill into an app list). Categories are keyword-matched against the app name *and* the shortcut path, so the Start Menu folder ("Steam", "Java", "Administrative Tools") also counts; names Windows gives its own apps in Polish are covered too.
- Pinning happens from the Start tile menu (*Pin to taskbar* / *Unpin from Start*) and from the taskbar button menu (*Pin to taskbar* / *Unpin from taskbar*); `Ctrl`- or `Shift`-click on a task button opens a new instance of that app instead. Pinned names written by older builds are migrated to English on load (`pins::localize`). Pins and recents are stored in `%APPDATA%\RustShell\apps.tsv`.
- Type to filter; `Up`/`Down`/`PgUp`/`PgDn`/`Home`/`End` navigate; `Enter` launches; `Esc` closes.
- Closes on focus loss; clicking Start again closes it without reopening.
- Direct2D rendering with DWM rounded corners; flyouts re-place themselves on `WM_DPICHANGED` so mixed-DPI setups stay crisp instead of being bitmap-scaled by DWM.

### Context menus & jump lists

- Custom Direct2D popup (`src/menu.rs`) with DirectWrite-measured widths, hover, separators, `Esc` and click-outside dismissal (mouse capture).
- Right-click a task button: every window of the group (the active one bulleted), that app's recent documents, *Minimize all* / *Restore all*, *Close window* / *Close all windows*, *Pin to taskbar* / *Unpin from taskbar*, *End task*.
- The menu takes the focus while it is open, so `Esc` and the arrow keys work, clicking another window closes it, and the window that had the focus gets it back when the menu closes.
- The recent-documents list comes from `SHGetFolderPath(Recent)` + `AssocQueryString`, which costs tens of milliseconds on a busy profile. It is therefore resolved in a background thread (`src/jumplist.rs`), cached per executable with a TTL, and warmed for every button when the window list refreshes, so opening the menu only reads the cache: **3 ms** to build, **6 ms** to on-screen on the development machine.
- The prefetch is guarded by `jumplist::needs_prefetch`, so a repaint caused by a finished prefetch cannot queue the next one (idle CPU stays at 0 ms/s).
- Right-click the bar background: *Task Manager*, *Taskbar settings*, *Refresh buttons*, *File manager*, *Exit RustShell*.
- The whole UI is English; application names come from the version resource (`FileDescription`, `src/names.rs`) and the Start Menu shortcuts, so they keep the system language.

### Window previews & Aero Peek

- Hovering a task button (300 ms) shows a live DWM thumbnail per window, sized to the number of cards instead of a fixed six-card panel.
- Each card has a **close button** at the right end of its title strip (the thumbnail itself is composited by DWM above our surface, so a button drawn over the image would be hidden). A **middle click** on a card closes that window too.
- Moving from the button onto the flyout keeps it open: the taskbar's "pointer left" test allows a margin for the gap between the bar and the flyout.
- Aero Peek (`src/peek.rs`) previews the desktop from the show-desktop strip without minimising anything.

### System tray

- RustShell hosts a `Shell_TrayWnd` window, so `Shell_NotifyIcon` finds it with `FindWindow` and forwards `WM_COPYDATA` registrations — no application changes needed.
- The payload Windows sends is **not** the caller's `NOTIFYICONDATAW`: it carries an 8-byte header and the 32-bit shell layout (window handle is 4 bytes). The decoder accepts both that packed form and a plain native structure, validating the window handle.
- Icons are copied with `CopyIcon`, clicks are forwarded to the owner's callback message honouring `NOTIFYICON_VERSION_4` packing (position in `wParam`/`lParam`), and hover shows the icon's tooltip.
- Icons that report `NIS_HIDDEN` (or that the user dragged to the chevron) live in the hidden-icons flyout (`src/overflow.rs`): a 4-column grid anchored to the chevron with tooltips and the same click forwarding.
- Dragging works like Explorer: a tray icon dropped on the chevron moves into the flyout, and an icon dragged out of the flyout returns to the bar.
- Applications started *before* RustShell still report to Explorer; anything launched afterwards registers here.

### Notification center & calendar

- Clicking the **clock** or the **bell** opens the notification panel (`src/notify.rs`), the way Windows 11 does: notification history in the left column and, on the right, a day header, a month calendar with week navigation and a **Focus** footer that starts or stops a focus session and steps its length by 30 minutes.
- Classic `NIF_INFO` balloons become toasts in the corner; they stay for six seconds and land in the scrollable history.
- The calendar's date math — today, long and short month names, weekdays, days in month, civil-from-days — lives in `src/calendar.rs` as pure integer arithmetic (Howard Hinnant's algorithms), so there is no chrono dependency. The Start menu uses the same functions for its relative timestamps.

### Quick Settings

- Opens from the network/volume/battery cluster: a **3 × 2 grid of tiles** with page dots, nine tiles over two pages — *Mute, Wi-Fi, Bluetooth, Airplane mode, Battery, Accessibility, Night light, Project, Settings*.
- Tiles without a direct public control open the matching Settings page (`ms-settings:` URI), so the flyout never fights Windows for a setting it does not own.
- Brightness above volume, both as full-width sliders (`src/audio.rs` wraps Core Audio and the monitor brightness API; the percentage rounding is unit-tested).
- Footer with the battery state on the left and the gear that opens Settings on the right.
- Fades in like the Start menu and re-reads its values every time it opens.

### Task View & virtual desktops

- Full-screen grid of live window thumbnails registered with `DwmRegisterThumbnail`, so cards show the real window, not a stale screenshot. `Esc` or a click closes it.
- Cards are filtered to the desktop the user is looking at through the documented `IVirtualDesktopManager::IsWindowOnCurrentVirtualDesktop`.
- A desktop strip at the top offers **Previous**, **Next** and **New desktop**. Switching goes through the documented `Ctrl+Win+←/→` and `Ctrl+Win+D` shortcuts — `IVirtualDesktopManagerInternal`, which would allow switching directly, is undocumented and its vtable changes between Windows builds, so the shell does not depend on it.

### Volume & brightness OSD

- A small always-on-top window (`src/osd.rs`) is reused for volume and brightness feedback; the media keys are grabbed with `RegisterHotKey` and handled by the shell itself.

### File manager

`--files` (or the *File manager* entry in the taskbar menu) opens a Direct2D file browser that keeps Explorer's layout: command bar with back/forward/up/refresh/new folder, **tabs**, **dual pane**, breadcrumb address bar, `Ctrl+L` path editing, quick access (including OneDrive, WSL and Recycle Bin), drives, a lazy **directory tree**, a details list with sortable columns, a **preview pane**, `Ctrl+F` search and a status bar.

<a href="docs/media/files.gif"><img src="docs/media/files.gif" width="880" alt="RustShell Files motion reel — browse with image and text previews, three tabs and dual pane, recursive search, Extract here and the Recycle Bin"></a>

<sub><b>Files reel</b> — browse, arrange, find, operate. Real screenshots captured by <code>tools/files-shots.py</code>, motion design rendered by <code>tools/make-files-media.py</code>.</sub>

| | |
| --- | --- |
| <img src="docs/media/files-tabs.png" width="420" alt="Three tabs and the image preview pane"> | <img src="docs/media/files-dual.png" width="420" alt="Dual pane with two folders and two selections"> |
| **Tabs and preview** — three tabs, live thumbnails, image preview | **Dual pane** — two panes with their own tabs, history and selection |
| <img src="docs/media/files-search.png" width="420" alt="Recursive search results with relative paths"> | <img src="docs/media/files-trash.png" width="420" alt="The Recycle Bin showing an item's original path"> |
| **Recursive search** — relative paths, live match count | **Recycle Bin** — our own trash, original paths, restore |

- **Thumbnails and previews** (`src/preview.rs`): images are decoded with WIC on a background worker into premultiplied BGRA and drawn as row thumbnails; the preview pane shows the image with its dimensions, a wrapped text excerpt for source/config/text files, folder item counts and file metadata. Decoded bitmaps are cached and the UI never blocks on a large photo.
- **Native shell extensions**: *Show more options* (or Shift + right-click) hosts the real `IContextMenu` of the selected items (`src/shellmenu.rs`), so 7-Zip, Git, antivirus and "Open with" entries appear and run unchanged. The normal quick menu is our own Direct2D popup.
- **Tabs, dual pane, tree**: `Ctrl+T` / `+` opens a tab, `Ctrl+W` closes it, `Ctrl+Tab` cycles tabs, `Ctrl+\` or the toolbar button splits into two independent panes (each with its own tabs, history and selection), and the sidebar tree expands folders lazily. Clicking the other pane activates it.
- **Recycle Bin of our own** (`src/trash.rs`): `Delete` moves items to `%LOCALAPPDATA%\RustShell\Trash` with a `trash-index.tsv` remembering the original paths; open it from the sidebar to see original locations, restore selected items (double-click/Enter or menu), restore all or empty the bin. `Shift+Delete` asks before bypassing the bin. Everything is plain Rust file I/O, so it works without Explorer.
- **Undo and operation queue**: file operations run one at a time; anything requested while one is running waits in a queue (the status bar shows the count and the next operation starts automatically). `Ctrl+Z` undoes the last recycle (restores exactly those items), copy/duplicate (removes created targets), move (moves them back), extract (removes newly created folders), rename and new folder.
- **Recursive search**: typing anywhere — in the list or in the search box — moves the text into the search box (whose placeholder names the folder being searched), filters the current folder instantly and, after a 280 ms pause, walks the folder tree in the background (cancellable, skips hidden/system and reparse points, caps at 5000 results), listing matches with relative paths while the status bar shows the query, its scope and the scanned count. Backspace re-scans when the query widens, narrowing a finished search only filters, `Enter` jumps to the results and `Esc` clears them.
- **OneDrive / UNC / WSL / ZIP64 / long paths**: OneDrive and `\\wsl.localhost` (`\\wsl$`) appear in Quick access when present, UNC and WSL paths work through the address bar and drag & drop, long paths get the `\\?\` verbatim prefix for Win32 calls, and the ZIP reader parses ZIP64 EOCD/locator and 0x0001 extra fields (including >4 GB entries/offsets).
- **Explorer integration** (`src/integrate.rs`): `--register` adds per-user `HKCU\Software\Classes\Directory[\Background]` and `Drive` verbs; `--register-default` also sets RustShell as the default folder verb; `--unregister` removes them.
- Directories are enumerated with `FindFirstFileExW` (`FindExInfoBasic` + `FIND_FIRST_EX_LARGE_FETCH`) on a **worker thread**, filter and sort happen on indices, and the UI thread only ever paints the rows that are on screen. Icons are resolved per extension/path and cached.
- **File operations are this process's own code** (`src/fsops.rs`), not `SHFileOperation`: recursive copy in 1 MiB chunks, timestamp preservation, `rename` fast path for moves, Explorer's `name - Copy` conflict policy, and cancellation between chunks. `Ctrl+V` keeps both copies, `Ctrl+Shift+V` replaces.
- **Crash-safe writes**: every copied or extracted file is written to a hidden `.<name>.<pid>.<n>.part` sibling and renamed over its target only after the last chunk and the timestamp are written — a crash or a power cut never leaves a truncated file under the real name (a leftover `.part` is inert and obvious; cancellation and errors delete it). A panic in a file-operation worker is caught and reported as `Internal error: …` in the status bar instead of leaving the job stuck, and every panic in the shell is appended to `%TEMP%\rustshell.log` even without `RUSTSHELL_TRACE`.
- **ZIP extraction is also ours** (`src/archive.rs`): the central directory is parsed and DEFLATE is decoded by a built-in Huffman decoder — no `zip` crate, no `Shell.Application`. Stored blocks copy straight from the memory-mapped archive, Huffman tables are sized to the actual longest code and cached, timestamps are cached per worker, and worker count adapts to archives dominated by small files. Entries that would escape the target folder (`..`, absolute paths, drive letters) are dropped.
- `F2` rename, `Ctrl+D` duplicate, `Ctrl+E` extract, `F5` refresh, `Ctrl+H` show hidden, `Ctrl+P` preview pane, `Ctrl+\` dual pane, `Ctrl+Z` undo, `Esc` cancels a running operation or clears search results. Drag & drop from Explorer copies on a different volume and moves on the same one.
- **Drag files out** (`src/drag.rs`): pressing on a selected row and moving starts a real OLE drag (`DoDragDrop`) with our own `IDataObject` offering `CF_HDROP` + `Preferred DropEffect` and our own `IDropSource` (Esc cancels, releasing the button drops). Files can be dropped into browsers (upload fields, page), Explorer, chat clients or other OLE targets; multi-selection is dragged as a group, Ctrl forces a copy and Shift a move.
- The window opens on the monitor from `--files-on=0|1|secondary` and stays in the background when the foreground window is fullscreen, so opening it during a game does not minimise the game.

```powershell
rustshell.exe --files
rustshell.exe --files=C:\Users\me\Downloads --files-on=secondary
rustshell.exe --files-only=C:\temp          # no taskbar, file manager only
rustshell.exe --unzip=archive.zip           # extract with the built-in reader and exit
rustshell.exe --register-default            # add Explorer verbs + default folder verb (HKCU)
rustshell.exe --unregister                  # undo the integration
```

## Quick start

### Requirements

- Windows 11 (x64)
- A stable Rust toolchain (`rust-toolchain.toml` pins the channel)

### Build and run

```powershell
git clone https://github.com/Amirelox/RustShell.git
cd RustShell
cargo run --release
```

The shell puts a bar on every monitor and behaves like a second taskbar next to Explorer's. To make it *the* taskbar, see the next section.

## Replacing the Windows taskbar

```powershell
tools\replace-taskbar.ps1            # stop RustShell, start it with --replace
tools\replace-taskbar.ps1 -Status    # which bars are visible, work area
tools\replace-taskbar.ps1 -Restore   # show Explorer's bar again
tools\install-autostart.ps1          # start RustShell --replace at logon
tools\install-autostart.ps1 -Remove  # undo that
```

`--replace` hides `Shell_TrayWnd` and every `Shell_SecondaryTrayWnd` but leaves Explorer running, therefore the desktop, wallpaper, File Explorer and the shell dialogs keep working. Explorer keeps its 48 px appbar reservation while its bar is hidden (measured: work area `0,0-1920,1032`), so the bar docks to the bottom edge of the monitor and maximised windows stop exactly above it — no `SPI_SETWORKAREA` hack and no second appbar.

A normal exit restores Explorer's bar automatically. If RustShell crashes, aborts or is killed (Task Manager), a tiny watchdog copy of the executable — spawned by `--replace` before the native bars are hidden — sees the non-zero exit code and shows Explorer's bar again, logging the event to `%TEMP%\rustshell.log`; `rustshell.exe --restore-taskbar` does the same by hand. A 1 Hz timer re-hides any bar Explorer re-shows, and the bar still steps aside for fullscreen apps (`SHQueryUserNotificationState` plus an exact monitor-rect test, so a maximised window that overhangs its monitor by the resize border does not count).

The bar never registers an AppBar in this mode — Explorer's reservation is already there — so there is exactly one reservation per monitor and no flicker when RustShell starts.

## Configuration

### Command-line flags

| Flag | Effect |
| --- | --- |
| `--top` | dock the bars to the top edge |
| `--overlay` | do not reserve screen space (floating bars) |
| `--auto-hide` | hide the bar until the pointer touches the edge |
| `--replace` | hide Explorer's bars and take over (see above) |
| `--restore-taskbar` | show Explorer's bars again and exit |
| `--watchdog=<pid>` | internal helper spawned by `--replace`: restores Explorer's bars if that process dies abnormally |
| `--height=48` | bar height in DIPs, clamped to 24–96 |
| `--theme=dark\|light\|auto` | force a palette, otherwise follow the registry |
| `--buttons=all\|primary\|current` | which windows appear on each bar (default `all`) |
| `--no-fullscreen-hide` | keep the bar visible over fullscreen apps |
| `--tray-all-displays` | show the tray cluster on every bar, not only the primary |
| `--fix-wallpaper` | repair a black desktop after a display change |
| `--tray-demo[=N]` | register N test tray icons via `Shell_NotifyIcon` |
| `--tray-demo-hidden=N` | the same, flagged `NIS_HIDDEN` so they land in the flyout |
| `--notify-demo` | post two test notifications |
| `--qs-demo` | open Quick Settings on start, for screenshots |
| `--panel-demo` | open the notification center on start |
| `--progress-demo` | animate a taskbar progress bar and a badge |
| `--peek-demo` | show Aero Peek for a few seconds |
| `--preview-demo` | open the window previews for the first group with a window |
| `--files[=path]` | open the file manager, optionally at `path` |
| `--files-only[=path]` | run the file manager without the taskbar |
| `--files-on=0\|1\|secondary` | monitor the file manager opens on |
| `--register` | add "Open in RustShell Files" to folder, background and drive menus (HKCU) |
| `--register-default` | the same, plus RustShell as the per-user default folder verb |
| `--unregister` | remove every Explorer integration key RustShell wrote (HKCU) |
| `--unzip=archive.zip` | extract with the built-in ZIP reader and exit |
| `--bench` | run the engine benchmark against the Windows shell and exit |
| `--list=<folder>` | time the directory enumeration (median of five) and exit |

### Live Windows settings

The same values Windows exposes under `HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced` are read at start and **watched with `RegNotifyChangeKeyValue`**, so toggling them in Windows Settings or regedit takes effect immediately:

| Registry value | Effect in RustShell |
| --- | --- |
| `TaskbarAl` | centre the app cluster (non-zero) or left-align it |
| `TaskbarSi` | bar size `0` / `1` / `2` → 40 / 48 / 56 DIP |
| `ShowTaskViewButton` | show the Task View button |
| `TaskbarDa` | show the widgets button |
| `TaskbarMn` | show the chat button |
| `ShowCopilotButton` | show the Copilot button |
| `EnableAutoTray` | when `0`, every tray icon is shown and the chevron disappears |
| `MMTaskbarMode` | `0` every monitor, `1` primary + one monitor, `2` this monitor |
| `TaskbarSd` | show the show-desktop strip |
| `HideClock` | hide the clock |
| `ShowSecondsInSystemClock` | seconds in the clock |

`%APPDATA%\RustShell\taskbar.json` overrides individual values and always wins over the registry. It is a flat object of booleans and numbers; a broken file changes nothing:

```json
{
  "centered": true,
  "sizeIndex": 1,
  "showTaskView": true,
  "showWidgets": true,
  "showChat": false,
  "showCopilot": false,
  "autoTray": true,
  "mmMode": 0,
  "hideClock": false,
  "clockSeconds": false,
  "showDesktop": true,
  "trayAllDisplays": false
}
```

### Environment variables

| Variable | Effect |
| --- | --- |
| `RUSTSHELL_TRACE=1` | append shell events (AppBar positioning, tray registrations, click routing, menu item counts, render-target creation and device-loss recovery) to `%TEMP%\rustshell.log` |
| `RUSTSHELL_WORKERS=1..16` | override the file manager's worker count |

The `--tray-demo` icon appends every forwarded click to `%TEMP%\rustshell-tray-demo.log`, which makes the whole tray round trip observable from the outside.

## Architecture

### Source layout

| Module | Responsibility |
| --- | --- |
| `main.rs` | CLI flags, single-instance guard, module start-up, message loop |
| `taskbar.rs` | bars per monitor: layout, hit testing, painting, AppBar registration, replace mode |
| `launcher.rs` | Start menu: catalog, views, search, tiles |
| `menu.rs` | Direct2D popup menus |
| `jumplist.rs` | recent documents per app, background prefetch |
| `previews.rs` | task-button window previews |
| `peek.rs` | Aero Peek overlay |
| `tray.rs`, `overflow.rs`, `progress.rs`, `tooltip.rs` | tray host, hidden icons, badges/progress, tray tooltips |
| `notify.rs`, `calendar.rs`, `quicksettings.rs` | notification panel with calendar, date math, quick settings |
| `taskview.rs`, `desktops.rs` | Task View grid, virtual desktop helpers |
| `osd.rs`, `input.rs`, `keyboard.rs`, `audio.rs` | volume/brightness OSD, input language chip, shell hotkeys, Core Audio wrappers |
| `settings.rs`, `pins.rs`, `theme.rs`, `wallpaper.rs` | live registry settings, `apps.tsv` store, palette & accent, wallpaper guard |
| `names.rs`, `icons.rs`, `tokens.rs` | English app names, HICON cache, DIP design tokens |
| `gfx.rs`, `anim.rs` | Direct2D/DirectWrite factories, device-loss helpers, flyout fade-in |
| `files.rs`, `fsops.rs`, `archive.rs`, `preview.rs`, `trash.rs`, `shellmenu.rs`, `integrate.rs`, `bench.rs` | file manager (see above) |

The full catalogue of what exists and what is still planned — effort, memory budget, waves — is in [docs/modules.md](docs/modules.md).

### Rendering & resilience

- **Direct2D / DirectWrite everywhere**, with shared process-wide factories and GDI-compatible targets for icons. No WebView, no HTML, no per-pixel software fallback.
- **Device loss is recovered, not fatal.** A Direct2D hwnd render target never recovers on its own: after sleep/resume, a driver reset or a display mode change, `EndDraw` returns `D2DERR_RECREATE_TARGET` and every later paint is discarded — the window keeps working but stays black. Every window in RustShell therefore ends its frame through `gfx::end_frame`: when the result is a device-lost HRESULT, the target and every brush created from it are dropped, the window invalidates itself and the next paint creates a fresh target. `Resize` is checked for the same errors, and the bar additionally resets on `WM_DISPLAYCHANGE`, `WM_DWMCOMPOSITIONCHANGED` and `WM_POWERBROADCAST`.
- **Per-monitor DPI awareness.** Bars follow the DPI of the monitor they are on; flyouts re-place themselves on `WM_DPICHANGED`, and the stored anchor is updated *before* the window is positioned, so moving between monitors of different scale never leaves a flyout on the old monitor.
- **Event-driven, measured.** Shell notifications come in through `SetWinEventHook` and are coalesced; the 1 Hz timer repaints only when the clock text changes; slow shell queries run on background threads and the paint path reads only caches.
- **A hung application cannot freeze the bar.** Window titles come from `GetWindowTextW`, which reads the caption cached by the window manager instead of sending a message (verified: it answers in 0.1 ms even when the target thread has stopped pumping). Showing, restoring and minimising foreign windows goes through `ShowWindowAsync`, and activation drops `BringWindowToTop` — both synchronous paths blocked the shell indefinitely on a hung application. Opening executables, documents and URIs (`ShellExecuteW`) runs on a short-lived worker with its own COM apartment, so a slow handler or DDE timeout no longer stalls the UI.
- **Start never stalls the shell.** Walking the Start Menu and enumerating `shell:AppsFolder` (measured: ~1.9 s for 506 items) used to run on the UI thread whenever the 5-minute catalog cache expired, freezing the taskbar with it for over a second every time Start was opened after idle. The catalog now loads on a worker thread and is swapped in through `WM_APP_CATALOG`; pinned and recent entries stay usable while it loads.
- **Crash isolation.** RustShell never owns the desktop: the wallpaper, icons and dialogs stay in `explorer.exe`, so the shell process can be killed or restarted without losing the session.

## Performance

Measured on Windows 11, i7-12650H, two monitors (1920×1080 @ 100% and 3840×2160 @ 200%).

### Shell footprint

Steady state with two bars is **~89 MB working set, 24 threads, 0 ms of CPU per 15 s when idle**; the event hooks add at most ~0.3% of one core while the desktop is in active use. Direct2D and DirectWrite factories are shared process-wide, and flyouts add no measurable idle CPU while closed. The task button menu is **visible 6 ms after the right click**.

### File operations vs the Windows shell

<a href="docs/media/benchmark.gif"><img src="docs/media/benchmark.gif" width="880" alt="Animated benchmark chart: RustShell versus the Windows shell for copy, move, delete and extract, then the memory footprint: 101 MB against 714 MB"></a>

<sub><b>Motion chart</b> — the measured numbers as a bar race, then the working set: RustShell Files at 101 MB against explorer.exe plus its four helper processes at 714 MB. Rendered by <code>tools/make-files-media.py</code>.</sub>

`rustshell.exe --bench` builds a 165.9 MB payload in `%TEMP%\rustshell-bench` (1500 × 4 KB files, 8 × 8 MB random blocks, one 96 MB random block), then runs every case with **our engine** and with **`SHFileOperation` — the engine File Explorer itself uses** — in one process, alternating order, 3 runs each plus a warm-up, and reports the median. Nothing is drawn on screen, so it can run while a game is in the foreground. Median of the run from 2026-12-15:

```
case        engine          time        MB/s      files/s
-----------------------------------------------------------
copy        RustShell         781ms     212.3         1936
            Windows shell     7.92s      20.9          190
            -> speed-up x10.14
move        RustShell           3ms       0.0          331
            Windows shell     445ms     373.1         3394
            -> speed-up x147.31
delete      RustShell         431ms     384.5         3508
            Windows shell     1.50s     110.5         1005
            -> speed-up x3.48
extract     RustShell         838ms     197.9         1800
            tar.exe           1.23s     135.1            0
            -> speed-up x1.46
list        RustShell           1ms         -      1146701   (1500 entries)
duplicate   RustShell         136ms     705.7           15   (96 MB next to itself)
```

- **Copy** wins by ~6–10× depending on Defender/disk load — 10.1× in this run (212 MB/s against 21 MB/s): 1 MiB chunks, no per-file `fsync`, timestamps applied through the handle that is already open, and the files spread over cores (largest first, so one huge file never becomes the tail).
- **Move** on the same volume is a `rename`, so it is effectively instant (3 ms) — the shell spends 445 ms before it moves anything.
- **Delete** wins ~3.5× (recursive `remove_file`/`remove_dir` versus the shell's typed-item loop).
- **Extraction** is faster than `tar.exe` (1.46× in this run: 838 ms against 1.23 s for the 165 MB archive, ~198 MB/s): stored DEFLATE blocks are copied in bulk straight from the mapped archive, Huffman fast tables are sized to the actual longest code, fixed tables are built once, timestamps are cached per worker, and archives dominated by small files cap extraction at 4 workers because NTFS/antivirus scanning gets slower with more threads.
- Absolute numbers vary a lot when the machine is busy or antivirus scans the created files — an earlier run on the same machine, taken while other work was running, showed copy ×6.45, move ×296, delete ×3.42 and extract ×1.19. Compare the ratios, not the milliseconds.

### Browsing: enumeration, RAM and idle CPU

Browsing is a different axis from file operations, so it was measured separately: how fast a folder is enumerated, and what the process costs while a folder is open. `rustshell.exe --list=<folder>` times the exact enumeration the window uses (median of five), and `--bench` reports it for 100 / 1000 / 10 000 entries next to the raw `std::fs::read_dir` floor. A 6 000-entry folder lists in 0 ms of UI time and scrolls at 0 ms of idle CPU.

| process | working set | private | threads | handles |
| --- | --- | --- | --- | --- |
| RustShell (file manager) | 101 MB | 109–135 MB | 19 | ~470 |
| `explorer.exe` (whole shell) | 269 MB | 233 MB | 80 | 3 738 |
| + `SearchHost`, `StartMenuExperienceHost`, `ShellHost`, `TextInputHost` | +445 MB | +540 MB | — | — |

About 3 MB of that is the 10 000 entries themselves; the rest is the Direct2D/DirectWrite runtime and the window. Explorer's file window cannot be separated from its shell process, so the honest comparison is process-level — and the shell also needs the four helper processes above, which RustShell replaces with modules inside its own 89 MB.

Idle CPU with the window open and nothing happening over 10 s:

| process | CPU over 10 s | share of one core |
| --- | --- | --- |
| RustShell | 0–31 ms | 0–0.3% |
| `explorer.exe` | 16 ms | 0.16% |

Both are effectively idle. Our samples ranged from 0 to 31 ms because the compositor keeps touching an occluded window (a fullscreen game was running in the foreground during the measurement); minimised it was 16 ms, restored 31 ms.

## Development

### Tests and formatting

```powershell
cargo test
cargo fmt --check
cargo clippy
```

The pure parts of every module are unit-tested: date math, layout geometry, hit testing, settings parsing, path handling, DEFLATE decoding and the file manager's operation queue.

### Generating the media in this README

Nothing in `docs/media/` is hand-made.

**Screenshots and the live walkthrough** — `tools/make-media.py` drives the running shell with synthetic mouse and keyboard input, reads the app-button positions from the hover traces in `%TEMP%\rustshell.log`, grabs each window's live rectangle with `BitBlt` (`tools/fastgrab.py`) and composes the cards:

```powershell
# shell running on the 1920x1080 primary monitor, started with:
#   $env:RUSTSHELL_TRACE='1'; rustshell.exe --replace --notify-demo
pip install pillow
python tools\make-media.py                 # stills + walkthrough GIF (default)
python tools\make-media.py stills          # screenshots into docs\media\
python tools\make-media.py gif             # docs\media\demo.gif
```

The walkthrough recorder waits for a clear wallpaper behind the bar, snapshots frames on a fixed clock, drops duplicate frames and quantises to a shared 128-colour palette so it stays under 1 MB.

**The motion reel** — `tools/make-motion.py` needs no running shell: it composes the screenshots above with vector shapes and typography and renders `docs/media/motion.gif`:

```powershell
pip install pillow numpy
python tools\make-motion.py                # render + encode docs\media\motion.gif (~50 s)
python tools\make-motion.py preview 1.9 4.4 7.0   # contact sheet of chosen moments
python tools\make-motion.py encode         # re-encode existing frames
```

Storyboard, easing curves, palette and encoding notes live in the module docstring at the top of the file.

**The Files reel and the benchmark chart** — `tools/files-shots.py` starts a throw-away `rustshell.exe --files-only` window on `C:\Users\amirm\RustShellDemo` (a demo folder it creates: generated images, copies of the repository sources, ZIP archives), drives it with real mouse and keyboard input and saves the screenshots above. `tools/make-files-media.py` then renders both reels from those screenshots and the `--bench` numbers:

```powershell
python tools\files-shots.py                # capture docs\media\files-*.png (~50 s)
python tools\make-files-media.py           # render + encode files.gif and benchmark.gif (~2 min)
python tools\make-files-media.py files     # only the file manager reel
python tools\make-files-media.py bench     # only the benchmark chart
python tools\make-files-media.py preview files 3.2 7.4 12.1
```

### Helper scripts

| Script | Purpose |
| --- | --- |
| `tools\replace-taskbar.ps1` | start / inspect / restore `--replace` mode |
| `tools\install-autostart.ps1` | logon autostart entry for `--replace` |
| `tools\measure-taskbar.ps1` | measures the real Windows 11 taskbar (feeds `docs\taskbar-reference.md`) |
| `tools\menu-timing.ps1` | click-to-visible latency of the task button menu |
| `tools\bar-diag.ps1` | reports bar windows (rect, visibility, DPI) and the window under probe points — for a bar that stopped painting |
| `tools\flyout-probe.ps1` | clicks a point and samples every 15 ms whether a flyout stayed visible — for a flyout that closes itself |
| `tools\probe-hits.ps1`, `tools\slide-hits.ps1` | read the bar's hit test for points / along the bar |
| `tools\shot.ps1`, `tools\capture-window.ps1` | DPI-aware region screenshot; `PrintWindow` capture that works while the window is behind a game |
| `tools\click.ps1`, `tools\drag.ps1`, `tools\post-click.ps1` | synthetic clicks and drags, including clicks posted to the file manager without stealing focus |
| `tools\dump-windows.ps1`, `tools\show-state.ps1` | window inventory and shell state dumps |
| `tools\make-media.py`, `tools\fastgrab.py` | live-shell screenshots and the walkthrough GIF |
| `tools\make-motion.py` | renders the motion reel (`docs\media\motion.gif`) from code |
| `tools\files-shots.py` | captures the file manager screenshots (`docs\media\files-*.png`) from a throw-away `--files-only` window |
| `tools\make-files-media.py` | renders the Files reel (`files.gif`) and the benchmark chart (`benchmark.gif`) |

### Trace log

`RUSTSHELL_TRACE=1` appends to `%TEMP%\rustshell.log`. Every entry is a single line with a stable prefix (`taskbar:`, `tray:`, `menu:`, `gfx:`, `wallpaper:`, …) and a bit of state. Useful lines when debugging:

- `taskbar: render target created WxH at N dpi` — a render target was (re)built.
- `taskbar: display device lost, rebuilding target` — a lost device was detected and the target is being recreated.
- `taskbar: hover x,y -> Some(Group(n))` — the hit test under the pointer (the media script reads app-button positions from these lines).
- `tray: dwData=… hwnd=… uid=… icons=…` — a decoded tray registration.

## Documentation

- [docs/modules.md](docs/modules.md) — catalogue of modules and planned work (Polish)
- [docs/taskbar-reference.md](docs/taskbar-reference.md) — measured Windows 11 taskbar geometry, with the raw data in [docs/taskbar-reference.json](docs/taskbar-reference.json)

## License

No license file has been added yet. RustShell is a personal portfolio project — please ask before reusing it.

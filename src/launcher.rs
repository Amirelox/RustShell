#![allow(unsafe_op_in_unsafe_fn)]

use std::collections::HashSet;
use std::ffi::c_void;
use std::mem::size_of;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dwm::{
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateBitmap, DeleteObject, EndPaint, GetMonitorInfoW, HBITMAP, InvalidateRect,
    MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromRect, PAINTSTRUCT,
};
use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_NORMAL;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SetFocus, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VIRTUAL_KEY, VK_BACK, VK_DOWN, VK_END,
    VK_ESCAPE, VK_HOME, VK_LEFT, VK_NEXT, VK_PRIOR, VK_RETURN, VK_RIGHT, VK_UP,
};
use windows::Win32::UI::Shell::{
    ABE_TOP, BHID_EnumItems, IEnumShellItems, IShellItem, IShellItemImageFactory,
    SHCreateItemFromParsingName, SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON, SHGetFileInfoW,
    SIGDN_DESKTOPABSOLUTEPARSING, SIGDN_NORMALDISPLAY, SIIGBF_ICONONLY,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, Interface, PCWSTR, PWSTR, w};

const CLASS_NAME: PCWSTR = w!("RustShellLauncher");
const WINDOW_TITLE: PCWSTR = w!("RustShell Launcher");

const WIDTH_DIPS: f32 = 808.0;
const MAX_HEIGHT_DIPS: f32 = 760.0;
const PADDING: f32 = 8.0;
const SEARCH_HEIGHT: f32 = 40.0;
const LIST_TOP: f32 = PADDING * 2.0 + SEARCH_HEIGHT;
const ITEM_HEIGHT: f32 = 40.0;
const ICON_SIZE: f32 = 20.0;
const PIN_COLUMNS: usize = 8;
const PIN_TILE_HEIGHT: f32 = 84.0;
const PIN_ICON_SIZE: f32 = 32.0;
const RECENT_ROW_HEIGHT: f32 = 36.0;
const SECTION_HEADER: f32 = 26.0;
const MAX_RECENT_SHOWN: usize = 6;
const RECENT_COLUMNS: usize = 3;
const APP_CACHE_MILLIS: u64 = 300_000;
/// A catalog load taking longer than this is treated as lost (the shell's
/// `shell:AppsFolder` enumeration can wedge) and a fresh one may be started.
const CATALOG_JOB_TIMEOUT_MILLIS: u64 = 30_000;
const CLOSE_GUARD_MILLIS: u64 = 300;
const FOOTER_HEIGHT: f32 = 56.0;
/// Small tabs above the list: Home / All apps / Categories.
const TABS_HEIGHT: f32 = 28.0;
const TAB_WIDTH: f32 = 96.0;
const CATEGORY_COLUMNS: usize = 2;
const CATEGORY_HEIGHT: f32 = 64.0;

/// Categories offered in the "Categories" view, in display order.
pub const CATEGORY_NAMES: [&str; 8] = [
    "Productivity",
    "Development",
    "Media",
    "Games",
    "Web & social",
    "Utilities",
    "Docs & help",
    "Other",
];

/// Keywords used by `category_of`, in match order: the first category that
/// matches wins, so the most specific words sit at the top. Entries are matched
/// against the lowercased "name + shortcut path" of an app; both English and the
/// Polish names Windows gives its own inbox apps are listed.
/// Keywords used by `category_of`, in match order: the first category that
/// matches wins, so the most specific words sit at the top. Entries are matched
/// against the lowercased "name + shortcut path" of an app; both English and the
/// Polish names Windows gives its own inbox apps are listed.
#[rustfmt::skip]
const CATEGORY_WORDS: [&[&str]; 8] = [
    // 0 - Productivity
    &[
        "word", "excel", "powerpoint", "onenote", "office", "libreoffice", "acrobat", "pdf",
        "calendar", "kalendarz", "todo", "notion", "obsidian", "evernote", "trello", "asana",
        "clickup", "planner", "visio", "publisher", "invoice", "ksiegow", "księgow", "crm",
        "erp", "notes", "notatnik", "sticky",
    ],
    // 1 - Development
    &[
        "visual studio", "vs code", "vscode", "jetbrains", "intellij", "pycharm", "webstorm",
        "rider", "github", "git\\", "git bash", "git cmd", "powershell", "terminal", "cmd.exe",
        "wiersz polecenia", "python", "rustup", "cargo", "node.js", "nodejs", "unity", "unreal",
        "android studio", "postman", "docker", "wireshark", "developer", "notepad++", "sublime",
        "neovim", "vim", "emacs", "godot", "gamemaker", "matlab", "rstudio", "jupyter",
        "anaconda", "mingw", "msys", "cmake", "ninja", "arduino", "\\sdk", "adb",
    ],
    // 2 - Media
    &[
        "vlc", "spotify", "obs", "audacity", "reaper", "fl studio", "ableton", "adobe",
        "photoshop", "illustrator", "premiere", "after effects", "lightroom", "da vinci",
        "resolve", "handbrake", "ffmpeg", "kdenlive", "gimp", "inkscape", "krita", "blender",
        "media player", "movies", "music", "photo", "zdjec", "zdjęc", "paint", "clipchamp",
        "capcut", "xnview", "irfanview", "foobar", "mpc-hc", "potplayer", "aimp", "winamp",
        "guitar pro", "muse", "voicemod", "equalizer", "codec", "streamlabs", "camera",
        "aparat", "dzwiek", "dźwięk", "sound", "capture", "serum", "kontakt", "omnisphere",
    ],
    // 3 - Games
    &[
        "steam", "epic games", "riot", "league of legends", "valorant", "battle.net", "ubisoft",
        "rockstar", "gog", "minecraft", "roblox", "xbox", "forza", "counter-strike", "cs2",
        "deadlock", "beamng", "fivem", "prism launcher", "modrinth", "curseforge", "emulator",
        "ryujinx", "yuzu", "playnite", "ea app", "\\games\\", "launcher", "tactics",
        "relmaged", "blitz", "royale", "honor", "cheats",
    ],
    // 4 - Web & social
    &[
        "chrome", "brave", "firefox", "edge", "opera", "vivaldi", "discord", "teams", "slack",
        "zoom", "whatsapp", "telegram", "signal", "skype", "outlook", "thunderbird", "mail",
        "poczta", "messenger", "reddit", "twitter", "linkedin", "facebook",
    ],
    // 5 - Utilities
    &[
        "settings", "ustawienia", "control panel", "task manager", "menedzer", "menedżer",
        "calculator", "kalkulator", "explorer", "eksplorator", "snipping", "zrzut ekranu",
        "store", "sklep", "manager", "tool", "narzedzia", "narzędzia", "7-zip", "winrar",
        "everything", "powertoys", "sysinternals", "process hacker", "ccleaner", "malwarebytes",
        "nvidia", "\\amd\\", "advanced micro devices", "\\intel", "driver", "backup",
        "antivirus", "defender", "firewall", "disk", "partition", "registry", "character map",
        "magnifier", "narrator", "defragment", "uninstall", "update", "aktualizac", "java",
        "font", "monitor", "screenshot",
    ],
    // 6 - Docs & help
    &[
        "manual", "user guide", "guide", "instruction", "readme", "documentation",
        "legal information", "documents", "website", "web site", "release notes",
        "changelog", "help", "faq", "tutorial",
    ],
    // 7 - Other: everything that matched nothing above.
    &[],
];

/// Which of the three Start views is showing.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum View {
    Home,
    AllApps,
    Categories,
    Category(usize),
}
const AVATAR_RADIUS: f32 = 15.0;
const POWER_WIDTH: f32 = 40.0;

const BORDER: D2D1_COLOR_F = D2D1_COLOR_F {
    r: 0.22,
    g: 0.23,
    b: 0.26,
    a: 1.0,
};
const PANEL: D2D1_COLOR_F = D2D1_COLOR_F {
    r: 0.15,
    g: 0.155,
    b: 0.17,
    a: 1.0,
};
const HOVER: D2D1_COLOR_F = D2D1_COLOR_F {
    r: 0.185,
    g: 0.19,
    b: 0.21,
    a: 1.0,
};
const ACTIVE: D2D1_COLOR_F = D2D1_COLOR_F {
    r: 0.23,
    g: 0.24,
    b: 0.27,
    a: 1.0,
};
const TEXT: D2D1_COLOR_F = D2D1_COLOR_F {
    r: 0.93,
    g: 0.93,
    b: 0.94,
    a: 1.0,
};
const MUTED: D2D1_COLOR_F = D2D1_COLOR_F {
    r: 0.62,
    g: 0.64,
    b: 0.68,
    a: 1.0,
};

const FONT_PRIMARY: PCWSTR = w!("Segoe UI Variable Text");
const FONT_FALLBACK: PCWSTR = w!("Segoe UI");
const FONT_GLYPHS: PCWSTR = w!("Segoe MDL2 Assets");
const LOCALE: PCWSTR = w!("pl-PL");
const HINT: &str = "Search apps…";
const EMPTY_HINT: &str = "No results";
const EMPTY_RECENT: &str = "Apps you launch will appear here";
const PINNED_LABEL: &str = "PINNED";
const RECENT_LABEL: &str = "RECENT";

static LAUNCHER_HWND: AtomicIsize = AtomicIsize::new(0);
static VISIBLE: AtomicBool = AtomicBool::new(false);
static LAST_CLOSED_MS: AtomicU64 = AtomicU64::new(0);
static CLASS_REGISTERED: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Copy)]
pub struct Anchor {
    pub bar: RECT,
    pub edge: u32,
    pub dpi: u32,
}

pub fn is_open() -> bool {
    VISIBLE.load(Ordering::Relaxed)
}

pub const WM_APP_PRELOAD: u32 = WM_APP + 10;
/// Posted to the Start window when the background catalog load has finished.
const WM_APP_CATALOG: u32 = WM_APP + 11;

pub unsafe fn preload() {
    let Ok(hwnd) = ensure_window() else {
        return;
    };
    if let Some(launcher) = state(hwnd) {
        launcher.reload_if_stale();
    }
}

pub unsafe fn toggle(anchor: Anchor) {
    let hwnd = match ensure_window() {
        Ok(hwnd) => hwnd,
        Err(_) => return,
    };

    if IsWindowVisible(hwnd).as_bool() {
        hide(hwnd);
        return;
    }

    let now = now_millis();
    if now.saturating_sub(LAST_CLOSED_MS.load(Ordering::Relaxed)) < CLOSE_GUARD_MILLIS {
        return;
    }

    if let Some(state) = state(hwnd) {
        state.reload_if_stale();
        state.rebuild_views();
        state.query.clear();
        state.selection = 0;
        state.scroll = 0;
        state.hovered = None;
        state.last_size = D2D_SIZE_F::default();
        // Every open starts on Home, not on the tab or category that was open
        // before the menu was closed — the same rule Start follows in Windows.
        state.set_view(View::Home);
        state.layout_sections();
        // Store the new anchor before `position` moves the window. A move onto a
        // monitor with a different DPI sends WM_DPICHANGED synchronously, and
        // that handler re-places the window from `state.anchor` — with the old
        // anchor still in place the Start menu opened on the previous monitor.
        state.anchor = Some(anchor);
        position(hwnd, anchor);
    }

    let _ = ShowWindow(hwnd, SW_SHOW);
    crate::anim::fade_in(hwnd);
    SwitchToThisWindow(hwnd, true);
    let _ = SetForegroundWindow(hwnd);
    let _ = SetFocus(Some(hwnd));

    VISIBLE.store(true, Ordering::Relaxed);
    let _ = InvalidateRect(Some(hwnd), None, false);
}

unsafe fn hide(hwnd: HWND) {
    let _ = ShowWindow(hwnd, SW_HIDE);
    VISIBLE.store(false, Ordering::Relaxed);
    LAST_CLOSED_MS.store(now_millis(), Ordering::Relaxed);
}

unsafe fn ensure_window() -> windows::core::Result<HWND> {
    let existing = LAUNCHER_HWND.load(Ordering::Relaxed);
    if existing != 0 {
        return Ok(HWND(existing as *mut _));
    }

    let instance = GetModuleHandleW(None)?;

    if !CLASS_REGISTERED.swap(true, Ordering::Relaxed) {
        let window_class = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: HINSTANCE(instance.0),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            lpszClassName: CLASS_NAME,
            ..Default::default()
        };
        if RegisterClassW(&window_class) == 0 {
            return Err(windows::core::Error::from_thread());
        }
    }

    let width = WIDTH_DIPS as i32;
    let height = MAX_HEIGHT_DIPS as i32;
    let hwnd = CreateWindowExW(
        WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
        CLASS_NAME,
        WINDOW_TITLE,
        WS_POPUP,
        0,
        0,
        width,
        height,
        None,
        None,
        Some(HINSTANCE(instance.0)),
        None,
    )?;

    let _ = DwmSetWindowAttribute(
        hwnd,
        DWMWA_WINDOW_CORNER_PREFERENCE,
        &DWMWCP_ROUND as *const _ as *const c_void,
        size_of::<i32>() as u32,
    );

    LAUNCHER_HWND.store(hwnd.0 as isize, Ordering::Relaxed);
    Ok(hwnd)
}

unsafe fn position(hwnd: HWND, anchor: Anchor) {
    let scale = anchor.dpi.max(96) as f32 / 96.0;
    let width = (WIDTH_DIPS * scale).round() as i32;
    let max_height = (MAX_HEIGHT_DIPS * scale).round() as i32;

    let monitor = MonitorFromRect(&anchor.bar, MONITOR_DEFAULTTONEAREST);
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if !GetMonitorInfoW(monitor, &mut info).as_bool() {
        return;
    }
    let work = info.rcWork;
    let height = max_height
        .min(work.bottom - work.top - (24.0 * scale) as i32)
        .max((120.0 * scale) as i32);

    let x = anchor
        .bar
        .left
        .min(work.right - width - (PADDING * scale) as i32)
        .max(work.left + (PADDING * scale) as i32);
    let y = if anchor.edge == ABE_TOP {
        anchor.bar.bottom + (PADDING * scale) as i32
    } else {
        anchor.bar.top - height - (PADDING * scale) as i32
    };
    let y = y.min(work.bottom - height).max(work.top);

    let _ = SetWindowPos(
        hwnd,
        Some(HWND_TOPMOST),
        x,
        y,
        width,
        height,
        SWP_NOACTIVATE,
    );
}

struct AppEntry {
    name: String,
    name_wide: Vec<u16>,
    path: Vec<u16>,
    path_text: String,
    icon: Option<HICON>,
    icon_tried: bool,
}

/// Plain catalog record produced on the background loader thread; `AppEntry`
/// owns HICONs and stays on the UI thread.
struct RawApp {
    name: String,
    path_text: String,
}

impl RawApp {
    fn into_entry(self) -> AppEntry {
        let name_wide = self.name.encode_utf16().collect();
        let path = self.path_text.encode_utf16().chain(Some(0)).collect();
        AppEntry {
            name: self.name,
            name_wide,
            path,
            path_text: self.path_text,
            icon: None,
            icon_tried: false,
        }
    }
}

/// A catalog load running on a worker thread. `reload_if_stale` never waits for
/// it: the loader stores the records and posts `WM_APP_CATALOG`, and the
/// entries are applied on the UI thread when that message arrives.
struct CatalogJob {
    result: Arc<Mutex<Option<Vec<RawApp>>>>,
    started: u64,
}

/// Position of one clickable entry inside the launcher.
struct Slot {
    rect: D2D_RECT_F,
    app: usize,
    tile: bool,
    /// Secondary line shown on the right ("1h temu", "wczoraj o 18:46").
    note: Option<String>,
}

struct IconJob {
    app: usize,
    x: f32,
    y: f32,
    size: f32,
}

impl Drop for AppEntry {
    fn drop(&mut self) {
        if let Some(icon) = self.icon {
            let _ = unsafe { DestroyIcon(icon) };
        }
    }
}

pub struct Launcher {
    hwnd: HWND,
    d2d: ID2D1Factory,
    dwrite: IDWriteFactory,
    target: Option<ID2D1HwndRenderTarget>,
    gdi: Option<ID2D1GdiInteropRenderTarget>,
    background: Option<ID2D1SolidColorBrush>,
    border: Option<ID2D1SolidColorBrush>,
    panel: Option<ID2D1SolidColorBrush>,
    hover: Option<ID2D1SolidColorBrush>,
    active: Option<ID2D1SolidColorBrush>,
    text: Option<ID2D1SolidColorBrush>,
    muted: Option<ID2D1SolidColorBrush>,
    accent: Option<ID2D1SolidColorBrush>,
    search_format: IDWriteTextFormat,
    item_format: IDWriteTextFormat,
    note_format: IDWriteTextFormat,
    glyph_format: IDWriteTextFormat,
    hint_format: IDWriteTextFormat,
    apps: Vec<AppEntry>,
    apps_loaded: u64,
    catalog_job: Option<CatalogJob>,
    filtered: Vec<usize>,
    query: String,
    selection: usize,
    scroll: usize,
    hovered: Option<usize>,
    tracking_mouse: bool,
    last_size: D2D_SIZE_F,
    anchor: Option<Anchor>,
    pins: crate::pins::Pins,
    pinned_indices: Vec<usize>,
    recent_indices: Vec<usize>,
    /// Relative time label for each entry of `recent_indices`.
    recent_notes: Vec<String>,
    user_name: String,
    user_initials: String,
    power_hover: bool,
    view: View,
    tab_hovered: Option<usize>,
    category_hovered: Option<usize>,
    slots: Vec<Slot>,
    headers: Vec<(f32, &'static str)>,
    /// Y position of the "nothing here yet" line, set only when Recent is empty.
    empty_hint: Option<f32>,
    tile_format: IDWriteTextFormat,
    section_format: IDWriteTextFormat,
}

impl Launcher {
    unsafe fn new(hwnd: HWND) -> windows::core::Result<Self> {
        let (d2d, dwrite) = crate::gfx::factories()?;
        let search_format = text_format(&dwrite, 14.0, DWRITE_TEXT_ALIGNMENT_LEADING)?;
        let item_format = text_format(&dwrite, 13.0, DWRITE_TEXT_ALIGNMENT_LEADING)?;
        let note_format = text_format(&dwrite, 12.0, DWRITE_TEXT_ALIGNMENT_TRAILING)?;
        let glyph_format = glyph_text_format(&dwrite, 16.0)?;
        let hint_format = text_format(&dwrite, 13.0, DWRITE_TEXT_ALIGNMENT_CENTER)?;
        let tile_format = text_format(&dwrite, 11.5, DWRITE_TEXT_ALIGNMENT_CENTER)?;
        let section_format = text_format(&dwrite, 10.5, DWRITE_TEXT_ALIGNMENT_LEADING)?;

        let mut launcher = Self {
            hwnd,
            d2d,
            dwrite,
            target: None,
            gdi: None,
            background: None,
            border: None,
            panel: None,
            hover: None,
            active: None,
            text: None,
            muted: None,
            accent: None,
            search_format,
            item_format,
            note_format,
            glyph_format,
            hint_format,
            apps: Vec::new(),
            apps_loaded: 0,
            catalog_job: None,
            filtered: Vec::new(),
            query: String::new(),
            selection: 0,
            scroll: 0,
            hovered: None,
            tracking_mouse: false,
            last_size: D2D_SIZE_F::default(),
            anchor: None,
            pins: crate::pins::Pins::default(),
            pinned_indices: Vec::new(),
            recent_indices: Vec::new(),
            recent_notes: Vec::new(),
            user_name: user_name(),
            user_initials: initials(&user_name()),
            power_hover: false,
            view: View::Home,
            tab_hovered: None,
            category_hovered: None,
            slots: Vec::new(),
            headers: Vec::new(),
            empty_hint: None,
            tile_format,
            section_format,
        };

        launcher.pins = crate::pins::Pins::load();
        launcher.rebuild_views();
        Ok(launcher)
    }

    unsafe fn ensure_target(&mut self) -> windows::core::Result<()> {
        let dpi = GetDpiForWindow(self.hwnd).max(96) as f32;
        let mut client = RECT::default();
        GetClientRect(self.hwnd, &mut client)?;
        let width = (client.right - client.left).max(1) as u32;
        let height = (client.bottom - client.top).max(1) as u32;

        let mut resize_error: Option<windows::core::Error> = None;
        let mut resize_lost = false;
        match &self.target {
            None => {
                let properties = D2D1_RENDER_TARGET_PROPERTIES {
                    r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
                    pixelFormat: D2D1_PIXEL_FORMAT {
                        format: DXGI_FORMAT_B8G8R8A8_UNORM,
                        alphaMode: D2D1_ALPHA_MODE_IGNORE,
                    },
                    dpiX: dpi,
                    dpiY: dpi,
                    usage: D2D1_RENDER_TARGET_USAGE_GDI_COMPATIBLE,
                    minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
                };
                let hwnd_properties = D2D1_HWND_RENDER_TARGET_PROPERTIES {
                    hwnd: self.hwnd,
                    pixelSize: D2D_SIZE_U { width, height },
                    presentOptions: D2D1_PRESENT_OPTIONS_NONE,
                };
                let target = self
                    .d2d
                    .CreateHwndRenderTarget(&properties, &hwnd_properties)?;
                self.background =
                    Some(target.CreateSolidColorBrush(&crate::theme::flyout(), None)?);
                self.border = Some(target.CreateSolidColorBrush(&BORDER, None)?);
                self.panel = Some(target.CreateSolidColorBrush(&PANEL, None)?);
                self.hover = Some(target.CreateSolidColorBrush(&HOVER, None)?);
                self.active = Some(target.CreateSolidColorBrush(&ACTIVE, None)?);
                self.text = Some(target.CreateSolidColorBrush(&TEXT, None)?);
                self.muted = Some(target.CreateSolidColorBrush(&MUTED, None)?);
                self.accent =
                    Some(target.CreateSolidColorBrush(&crate::theme::flyout_accent(), None)?);
                self.gdi = target.cast::<ID2D1GdiInteropRenderTarget>().ok();
                self.target = Some(target);
            }
            Some(target) => {
                let size = target.GetPixelSize();
                if size.width != width || size.height != height {
                    if let Err(error) = target.Resize(&D2D_SIZE_U { width, height }) {
                        resize_lost = crate::gfx::device_lost(error.code());
                        resize_error = Some(error);
                    }
                }
                target.SetDpi(dpi, dpi);
            }
        }
        if let Some(error) = resize_error {
            if resize_lost {
                crate::trace::line("launcher: render target lost on resize, rebuilding");
                self.target = None;
            }
            return Err(error);
        }

        Ok(())
    }

    fn reload_if_stale(&mut self) {
        let now = now_millis();
        if !self.apps.is_empty() && now.saturating_sub(self.apps_loaded) < APP_CACHE_MILLIS {
            return;
        }
        // Walking the Start Menu and enumerating shell:AppsFolder takes seconds;
        // running that here froze the whole shell — taskbar included, because it
        // shares this UI thread — every time Start was opened after the cache
        // expired. Load on a worker and apply the result from WM_APP_CATALOG.
        if let Some(job) = &self.catalog_job {
            if now.saturating_sub(job.started) < CATALOG_JOB_TIMEOUT_MILLIS {
                return;
            }
        }
        let shared: Arc<Mutex<Option<Vec<RawApp>>>> = Arc::new(Mutex::new(None));
        self.catalog_job = Some(CatalogJob {
            result: shared.clone(),
            started: now,
        });
        let hwnd = self.hwnd.0 as isize;
        std::thread::spawn(move || {
            let entries = match std::panic::catch_unwind(load_catalog) {
                Ok(entries) => entries,
                Err(_) => {
                    crate::trace::always("launcher: catalog load panicked");
                    Vec::new()
                }
            };
            if let Ok(mut slot) = shared.lock() {
                *slot = Some(entries);
            }
            unsafe {
                let _ = PostMessageW(
                    Some(HWND(hwnd as *mut _)),
                    WM_APP_CATALOG,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        });
    }

    /// Called from `WM_APP_CATALOG`: swaps in the catalog a background load
    /// finished and rebuilds the lists that hold indices into it.
    fn finish_catalog_job(&mut self) {
        let Some(job) = &self.catalog_job else {
            return;
        };
        let ready = job.result.lock().ok().and_then(|mut slot| slot.take());
        let Some(entries) = ready else {
            return;
        };
        self.catalog_job = None;
        self.apps = entries.into_iter().map(RawApp::into_entry).collect();
        self.apps_loaded = now_millis();
        self.rebuild_views();
        self.rebuild_view_list();
        self.layout_sections();
        let length = if self.query.is_empty() && self.view == View::Home {
            self.slots.len()
        } else {
            self.filtered.len()
        };
        if self.selection >= length {
            self.selection = length.saturating_sub(1);
        }
        self.clamp_scroll();
        crate::trace::line(&format!(
            "launcher: catalog loaded {} entries",
            self.apps.len()
        ));
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    /// Finds the catalog entry for `path`, adding a synthetic one when the app
    /// is not on the Start Menu (a pinned executable, for instance).
    fn ensure_entry(&mut self, name: &str, path: &str) -> usize {
        let key = path.to_lowercase();
        if let Some(index) = self
            .apps
            .iter()
            .position(|app| app.path_text.to_lowercase() == key)
        {
            return index;
        }

        let mut wide: Vec<u16> = path.encode_utf16().collect();
        wide.push(0);
        self.apps.push(AppEntry {
            name: name.to_string(),
            name_wide: name.encode_utf16().collect(),
            path: wide,
            path_text: path.to_string(),
            icon: None,
            icon_tried: false,
        });
        self.apps.len() - 1
    }

    fn rebuild_views(&mut self) {
        let pinned = self.pins.pinned.clone();
        let recent = self.pins.recent.clone();

        self.pinned_indices.clear();
        for entry in &pinned {
            let index = self.ensure_entry(&entry.name, &entry.path);
            self.pinned_indices.push(index);
        }

        self.recent_indices.clear();
        self.recent_notes.clear();
        for entry in &recent {
            if self.pins.is_pinned(&entry.path) {
                continue;
            }
            let index = self.ensure_entry(&entry.name, &entry.path);
            self.recent_indices.push(index);
            self.recent_notes.push(relative_time(entry.last_used));
        }
        self.recent_indices.truncate(MAX_RECENT_SHOWN);
        self.recent_notes.truncate(MAX_RECENT_SHOWN);
    }

    /// Classifies an application into one of `CATEGORY_NAMES`.
    fn category_of(app: &AppEntry) -> usize {
        // `path_text` is the shortcut path, so it carries the Start Menu folder
        // ("Steam", "Java", "Administrative Tools", ...) as well as the vendor
        // folder the target lives in. Matching name and path together keeps far
        // fewer entries in "Other" than looking at the display name alone.
        let haystack = format!("{} {}", app.name, app.path_text).to_lowercase();
        let has = |words: &[&str]| words.iter().any(|word| haystack.contains(word));
        for (category, words) in CATEGORY_WORDS.iter().enumerate() {
            if has(words) {
                return category;
            }
        }
        CATEGORY_NAMES.len() - 1
    }

    /// Indices of every app in `CATEGORY_NAMES[index]`, alphabetical.
    fn apps_in_category(&self, index: usize) -> Vec<usize> {
        self.apps
            .iter()
            .enumerate()
            .filter(|(_, app)| Self::category_of(app) == index)
            .map(|(position, _)| position)
            .collect()
    }

    fn category_count(&self, index: usize) -> usize {
        self.apps
            .iter()
            .filter(|app| Self::category_of(app) == index)
            .count()
    }

    /// Rectangle of the tab `index` (0 = Home, 1 = All apps, 2 = Categories).
    fn tab_rect(&self, size: D2D_SIZE_F, index: usize) -> D2D_RECT_F {
        let right = size.width - PADDING;
        let left = right - TAB_WIDTH * 3.0 - 8.0 * 2.0 + index as f32 * (TAB_WIDTH + 8.0);
        D2D_RECT_F {
            left,
            top: PADDING + 6.0,
            right: left + TAB_WIDTH,
            bottom: PADDING + 6.0 + TABS_HEIGHT,
        }
    }

    /// Category card `index` in the Categories view (two columns).
    fn category_rect(&self, size: D2D_SIZE_F, index: usize) -> D2D_RECT_F {
        let gap = 10.0;
        let width = (size.width - PADDING * 2.0 - gap) / CATEGORY_COLUMNS as f32;
        let column = index % CATEGORY_COLUMNS;
        let row = index / CATEGORY_COLUMNS;
        let left = PADDING + column as f32 * (width + gap);
        let top = LIST_TOP + TABS_HEIGHT + 12.0 + row as f32 * (CATEGORY_HEIGHT + gap);
        D2D_RECT_F {
            left,
            top,
            right: left + width,
            bottom: top + CATEGORY_HEIGHT,
        }
    }

    fn category_at(&self, size: D2D_SIZE_F, x: f32, y: f32) -> Option<usize> {
        (0..CATEGORY_NAMES.len())
            .find(|index| contains_rect(self.category_rect(size, *index), x, y))
    }

    fn tab_at(&self, size: D2D_SIZE_F, x: f32, y: f32) -> Option<usize> {
        (0..3).find(|index| contains_rect(self.tab_rect(size, *index), x, y))
    }

    /// Switches view and rebuilds whatever list that view needs.
    fn set_view(&mut self, view: View) {
        self.view = view;
        self.scroll = 0;
        self.selection = 0;
        self.rebuild_view_list();
    }

    /// Fills `filtered` for the list-backed views (All apps, one category).
    fn rebuild_view_list(&mut self) {
        match self.view {
            View::AllApps => {
                self.filtered = (0..self.apps.len()).collect();
            }
            View::Category(index) => {
                self.filtered = self.apps_in_category(index);
            }
            _ => {
                self.rebuild_filtered();
            }
        }
    }

    /// Letter shown at the top of the visible list: the first character of the
    /// topmost row, so a long list still reads as alphabetised.
    fn sticky_letter(&self) -> Option<String> {
        if self.view != View::AllApps || self.filtered.is_empty() {
            return None;
        }
        let index = *self.filtered.get(self.scroll)?;
        self.apps[index]
            .name
            .chars()
            .next()
            .map(|letter| letter.to_uppercase().to_string())
    }

    /// Lays out the idle (`query` empty) view: pinned tiles, then recent rows.
    fn layout_sections(&mut self) {
        self.slots.clear();
        self.headers.clear();
        self.empty_hint = None;

        let width = if self.last_size.width > 0.0 {
            self.last_size.width
        } else {
            WIDTH_DIPS
        };
        let mut y = LIST_TOP;

        let pinned = std::mem::take(&mut self.pinned_indices);
        if !pinned.is_empty() {
            self.headers.push((y, PINNED_LABEL));
            y += SECTION_HEADER;
            let tile_width = (width - PADDING * 2.0) / PIN_COLUMNS as f32;
            for (index, app) in pinned.iter().enumerate() {
                let row = index / PIN_COLUMNS;
                let column = index % PIN_COLUMNS;
                let left = PADDING + column as f32 * tile_width;
                let top = y + row as f32 * PIN_TILE_HEIGHT;
                self.slots.push(Slot {
                    rect: D2D_RECT_F {
                        left: left + 2.0,
                        top,
                        right: left + tile_width - 2.0,
                        bottom: top + PIN_TILE_HEIGHT - 4.0,
                    },
                    app: *app,
                    tile: true,
                    note: None,
                });
            }
            y += pinned.len().div_ceil(PIN_COLUMNS) as f32 * PIN_TILE_HEIGHT;
        }
        self.pinned_indices = pinned;

        let recent = std::mem::take(&mut self.recent_indices);
        let notes = std::mem::take(&mut self.recent_notes);
        if recent.is_empty() {
            self.headers.push((y, RECENT_LABEL));
            self.empty_hint = Some(y + SECTION_HEADER);
        } else {
            self.headers.push((y, RECENT_LABEL));
            y += SECTION_HEADER;
            let column_width = (width - PADDING * 2.0) / RECENT_COLUMNS as f32;
            for (index, app) in recent.iter().enumerate() {
                let row = index / RECENT_COLUMNS;
                let column = index % RECENT_COLUMNS;
                let left = PADDING + column as f32 * column_width;
                let top = y + row as f32 * RECENT_ROW_HEIGHT;
                self.slots.push(Slot {
                    rect: D2D_RECT_F {
                        left: left + 2.0,
                        top,
                        right: left + column_width - 2.0,
                        bottom: top + RECENT_ROW_HEIGHT - 2.0,
                    },
                    app: *app,
                    tile: false,
                    note: notes.get(index).cloned(),
                });
            }
            y += recent.len().div_ceil(RECENT_COLUMNS) as f32 * RECENT_ROW_HEIGHT;
            let _ = y;
        }
        self.recent_indices = recent;
        self.recent_notes = notes;

        if self.selection >= self.slots.len() {
            self.selection = self.slots.len().saturating_sub(1);
        }
    }

    /// Grid aware cursor movement for the idle view.
    fn move_selection(&mut self, key: u16) {
        if self.slots.is_empty() {
            return;
        }
        let pinned = self.slots.iter().filter(|slot| slot.tile).count();
        let last = self.slots.len() - 1;
        let current = self.selection.min(last);

        let next = if key == VK_UP.0 {
            if current < pinned {
                if current >= PIN_COLUMNS {
                    current - PIN_COLUMNS
                } else {
                    // leaving the tile grid upwards goes to the last tile row
                    let rows = pinned.div_ceil(PIN_COLUMNS);
                    ((rows - 1) * PIN_COLUMNS + current).min(pinned - 1)
                }
            } else if current > pinned {
                current - 1
            } else {
                pinned.saturating_sub(PIN_COLUMNS)
            }
        } else if key == VK_DOWN.0 {
            if current < pinned {
                let candidate = current + PIN_COLUMNS;
                if candidate < pinned {
                    candidate
                } else if pinned <= last {
                    pinned
                } else {
                    current
                }
            } else if current < last {
                current + 1
            } else {
                current
            }
        } else if key == VK_LEFT.0 {
            if current < pinned {
                current.saturating_sub(1)
            } else {
                current
            }
        } else if key == VK_RIGHT.0 {
            if current < pinned {
                (current + 1).min(pinned - 1)
            } else {
                current
            }
        } else {
            return;
        };
        self.selection = next.min(last);
    }

    fn slot_at(&self, x: f32, y: f32) -> Option<usize> {
        self.slots.iter().position(|slot| {
            x >= slot.rect.left && x < slot.rect.right && y >= slot.rect.top && y < slot.rect.bottom
        })
    }

    fn show_item_menu(&mut self, position: usize) {
        let app_index = if self.query.is_empty() {
            match self.slots.get(position) {
                Some(slot) => slot.app,
                None => return,
            }
        } else {
            match self.filtered.get(position) {
                Some(index) => *index,
                None => return,
            }
        };

        let name = self.apps[app_index].name.clone();
        let path = self.apps[app_index].path_text.clone();
        let pinned_now = self.pins.is_pinned(&path);
        let taskbar_pinned = self.pins.is_taskbar_pinned(&path);
        let pinnable = path.to_lowercase().ends_with(".exe");
        let taskbar_label = if !pinnable {
            "Pin to taskbar (desktop apps only)"
        } else if taskbar_pinned {
            "Unpin from taskbar"
        } else {
            "Pin to taskbar"
        };
        let items = vec![
            crate::menu::Item::new(if pinned_now {
                "Unpin from Start"
            } else {
                "Pin to Start"
            }),
            if pinnable {
                crate::menu::Item::new(taskbar_label)
            } else {
                crate::menu::Item::disabled(taskbar_label)
            },
            crate::menu::Item::new("Open").with_separator(),
        ];

        let hwnd = self.hwnd;
        let callback = Box::new(move |chosen: usize| unsafe {
            let Some(launcher) = state(hwnd) else {
                return;
            };
            match chosen {
                0 => {
                    if !launcher.pins.unpin(&path) {
                        launcher.pins.pin(&name, &path);
                    }
                    launcher.rebuild_views();
                    launcher.layout_sections();
                    launcher.selection = 0;
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
                1 => {
                    if launcher.pins.is_taskbar_pinned(&path) {
                        launcher.pins.unpin_taskbar(&path);
                    } else {
                        launcher.pins.pin_taskbar(&name, &path);
                    }
                    crate::taskbar::refresh_bars();
                }
                2 => {
                    let index = launcher.ensure_entry(&name, &path);
                    launcher.launch_index(index);
                }
                _ => {}
            }
        });

        let mut cursor = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut cursor);
        }
        let dpi = unsafe { crate::gfx::dpi_at(cursor).max(96.0) as u32 };
        let anchor = RECT {
            left: cursor.x,
            top: cursor.y,
            right: cursor.x + 1,
            bottom: cursor.y + 1,
        };
        unsafe { crate::menu::show(anchor, dpi, items, callback) };
    }

    fn rebuild_filtered(&mut self) {
        // Searching always looks through every app, whatever view was open.
        if !self.query.is_empty() {
            self.filtered = self
                .apps
                .iter()
                .enumerate()
                .filter(|(_, app)| app.name.to_lowercase().contains(&self.query.to_lowercase()))
                .map(|(index, _)| index)
                .collect();
            if self.selection >= self.filtered.len() {
                self.selection = self.filtered.len().saturating_sub(1);
            }
            self.clamp_scroll();
            return;
        }
        let query = self.query.to_lowercase();
        self.filtered = self
            .apps
            .iter()
            .enumerate()
            .filter(|(_, app)| query.is_empty() || app.name.to_lowercase().contains(&query))
            .map(|(index, _)| index)
            .collect();
        if self.selection >= self.filtered.len() {
            self.selection = self.filtered.len().saturating_sub(1);
        }
        self.clamp_scroll();
    }

    fn visible_items(&self) -> usize {
        let available = (self.last_size.height - LIST_TOP - PADDING - FOOTER_HEIGHT).max(0.0);
        (available / ITEM_HEIGHT).floor() as usize
    }

    fn clamp_scroll(&mut self) {
        let visible = self.visible_items().max(1);
        let max_scroll = self.filtered.len().saturating_sub(visible);
        if self.scroll > max_scroll {
            self.scroll = max_scroll;
        }
    }

    fn ensure_selection_visible(&mut self) {
        let visible = self.visible_items().max(1);
        if self.selection < self.scroll {
            self.scroll = self.selection;
        } else if self.selection >= self.scroll + visible {
            self.scroll = self.selection + 1 - visible;
        }
        self.clamp_scroll();
    }

    fn item_at(&self, x: f32, y: f32) -> Option<usize> {
        if self.last_size.height <= 0.0 {
            return None;
        }
        if self.query.is_empty() && self.view == View::Home {
            return self.slot_at(x, y);
        }
        if self.query.is_empty() && self.view == View::Categories {
            return None;
        }
        if y < LIST_TOP || self.filtered.is_empty() {
            return None;
        }
        if x < PADDING || x > self.last_size.width - PADDING {
            return None;
        }
        let row = ((y - LIST_TOP) / ITEM_HEIGHT) as usize;
        let visible = self.visible_items();
        if row >= visible {
            return None;
        }
        let index = self.scroll + row;
        (index < self.filtered.len()).then_some(index)
    }

    unsafe fn launch_selected(&mut self) {
        if self.query.is_empty() && self.view == View::Home {
            if let Some(index) = self.slots.get(self.selection).map(|slot| slot.app) {
                self.launch_index(index);
            }
            return;
        }
        if let Some(&app_index) = self.filtered.get(self.selection) {
            self.launch_index(app_index);
        }
    }

    unsafe fn launch_index(&mut self, index: usize) {
        let name = self.apps[index].name.clone();
        let path = self.apps[index].path_text.clone();
        launch(&self.apps[index]);
        self.pins.record(&name, &path, now_millis() / 1000);
        hide(self.hwnd);
    }

    fn measure(&self, text: &[u16]) -> windows::core::Result<f32> {
        let layout = unsafe {
            self.dwrite
                .CreateTextLayout(text, &self.search_format, 10000.0, 100.0)?
        };
        let mut metrics = DWRITE_TEXT_METRICS::default();
        unsafe { layout.GetMetrics(&mut metrics)? };
        Ok(metrics.width)
    }

    unsafe fn paint(&mut self) {
        let mut paint = PAINTSTRUCT::default();
        let _ = BeginPaint(self.hwnd, &mut paint);
        let retry = match self.ensure_target() {
            Ok(()) => {
                self.draw();
                // `draw` drops the target when the device was lost; paint again
                // at once so the window rebuilds it instead of staying black.
                self.target.is_none()
            }
            Err(error) => crate::gfx::device_lost(error.code()),
        };
        let _ = EndPaint(self.hwnd, &paint);
        if retry {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    unsafe fn draw(&mut self) {
        let Some(target) = self.target.clone() else {
            return;
        };

        target.BeginDraw();
        target.Clear(Some(&crate::theme::flyout()));

        let size = target.GetSize();
        self.last_size = size;
        self.clamp_scroll();

        if let Some(border) = &self.border {
            let line = D2D_RECT_F {
                left: 0.0,
                top: 0.0,
                right: size.width,
                bottom: 1.0,
            };
            target.FillRectangle(&line, border);
        }

        let search_rect = D2D_RECT_F {
            left: PADDING,
            top: PADDING,
            right: size.width - PADDING,
            bottom: PADDING + SEARCH_HEIGHT,
        };
        if let Some(panel) = &self.panel {
            let rounded = D2D1_ROUNDED_RECT {
                rect: search_rect,
                radiusX: 8.0,
                radiusY: 8.0,
            };
            target.FillRoundedRectangle(&rounded, panel);
        }

        let hint: Vec<u16> = if self.query.is_empty() {
            HINT.encode_utf16().collect()
        } else {
            self.query.encode_utf16().collect()
        };
        let search_layout = D2D_RECT_F {
            left: search_rect.left + 12.0,
            top: search_rect.top,
            right: search_rect.right - 12.0,
            bottom: search_rect.bottom,
        };
        let search_brush = if self.query.is_empty() {
            self.muted.as_ref()
        } else {
            self.text.as_ref()
        };
        if let Some(brush) = search_brush {
            target.PushAxisAlignedClip(&search_rect, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            target.DrawText(
                &hint,
                &self.search_format,
                &search_layout,
                brush,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
                DWRITE_MEASURING_MODE_NATURAL,
            );
            target.PopAxisAlignedClip();
        }

        if !self.query.is_empty() {
            if let Some(accent) = &self.accent {
                if let Ok(width) = self.measure(&hint) {
                    let caret_x = search_layout.left + width + 1.0;
                    let caret = D2D_RECT_F {
                        left: caret_x,
                        top: search_rect.top + 10.0,
                        right: caret_x + 1.5,
                        bottom: search_rect.bottom - 10.0,
                    };
                    target.FillRectangle(&caret, accent);
                }
            }
        }

        if let Some(border) = &self.border {
            let separator = D2D_RECT_F {
                left: PADDING,
                top: LIST_TOP - PADDING * 0.5,
                right: size.width - PADDING,
                bottom: LIST_TOP - PADDING * 0.5 + 1.0,
            };
            target.FillRectangle(&separator, border);
        }

        self.draw_tabs(&target, size);

        let mut jobs: Vec<IconJob> = Vec::new();
        if !self.query.is_empty() {
            self.draw_results(&target, size, &mut jobs);
        } else {
            match self.view {
                View::Home => {
                    self.layout_sections();
                    self.draw_sections(&target, size, &mut jobs);
                }
                View::Categories => self.draw_categories(&target, size),
                View::AllApps | View::Category(_) => self.draw_results(&target, size, &mut jobs),
            }
        }
        self.draw_footer(&target, size);
        self.draw_icon_jobs(jobs);

        if crate::gfx::end_frame(&target) {
            crate::trace::line("launcher: display device lost, rebuilding target");
            self.target = None;
        }
    }

    fn power_rect(&self, size: D2D_SIZE_F) -> D2D_RECT_F {
        let top = size.height - FOOTER_HEIGHT;
        let right = size.width - PADDING;
        D2D_RECT_F {
            left: right - POWER_WIDTH,
            top: top + 8.0,
            right,
            bottom: top + FOOTER_HEIGHT - 8.0,
        }
    }

    /// Footer with the account avatar, the user name and the power button,
    /// like the bottom bar of the Windows 11 Start menu.
    fn draw_footer(&self, target: &ID2D1HwndRenderTarget, size: D2D_SIZE_F) {
        let top = size.height - FOOTER_HEIGHT;
        if top <= 0.0 {
            return;
        }
        unsafe {
            if let Some(border) = &self.border {
                let line = D2D_RECT_F {
                    left: PADDING,
                    top,
                    right: size.width - PADDING,
                    bottom: top + 1.0,
                };
                target.FillRectangle(&line, border);
            }
            let centre_y = top + FOOTER_HEIGHT * 0.5;
            let centre_x = PADDING + 10.0 + AVATAR_RADIUS;
            if let Some(accent) = &self.accent {
                // A rounded rectangle with equal radii is a circle.
                let circle = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: centre_x - AVATAR_RADIUS,
                        top: centre_y - AVATAR_RADIUS,
                        right: centre_x + AVATAR_RADIUS,
                        bottom: centre_y + AVATAR_RADIUS,
                    },
                    radiusX: AVATAR_RADIUS,
                    radiusY: AVATAR_RADIUS,
                };
                target.FillRoundedRectangle(&circle, accent);
            }
            let initials: Vec<u16> = self.user_initials.encode_utf16().collect();
            if let Some(brush) = &self.text {
                target.DrawText(
                    &initials,
                    &self.tile_format,
                    &D2D_RECT_F {
                        left: centre_x - AVATAR_RADIUS,
                        top: centre_y - AVATAR_RADIUS,
                        right: centre_x + AVATAR_RADIUS,
                        bottom: centre_y + AVATAR_RADIUS,
                    },
                    brush,
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }
            let name: Vec<u16> = self.user_name.encode_utf16().collect();
            if let Some(brush) = &self.text {
                target.DrawText(
                    &name,
                    &self.item_format,
                    &D2D_RECT_F {
                        left: centre_x + AVATAR_RADIUS + 12.0,
                        top,
                        right: size.width - POWER_WIDTH - PADDING * 2.0,
                        bottom: top + FOOTER_HEIGHT,
                    },
                    brush,
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }
            let power = self.power_rect(size);
            if self.power_hover
                && let Some(hover) = &self.hover
            {
                let rounded = D2D1_ROUNDED_RECT {
                    rect: power,
                    radiusX: 4.0,
                    radiusY: 4.0,
                };
                target.FillRoundedRectangle(&rounded, hover);
            }
            let glyph: Vec<u16> = "\u{E7E8}".encode_utf16().collect();
            let brush = if self.power_hover {
                self.text.as_ref()
            } else {
                self.muted.as_ref()
            };
            if let Some(brush) = brush {
                target.DrawText(
                    &glyph,
                    &self.glyph_format,
                    &power,
                    brush,
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }
        }
    }

    /// Sleep / Restart / Shut down / Sign out, the menu behind the power button.
    fn show_power_menu(&mut self) {
        let items = vec![
            crate::menu::Item::new("Sleep"),
            crate::menu::Item::new("Restart"),
            crate::menu::Item::new("Shut down"),
            crate::menu::Item::new("Sign out").with_separator_first(true),
        ];
        let callback = Box::new(|chosen: usize| unsafe {
            let command: Option<&str> = match chosen {
                0 => None,
                1 => Some("shutdown /r /t 0"),
                2 => Some("shutdown /s /t 0"),
                3 => Some("shutdown /l"),
                _ => return,
            };
            match command {
                Some(command) => {
                    crate::taskbar::open_detached(
                        "cmd.exe".to_string(),
                        Some(command.to_string()),
                        SW_HIDE,
                    );
                }
                None => {
                    let _ = windows::Win32::System::Power::SetSuspendState(0, 0, 0);
                }
            }
        });
        let mut cursor = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut cursor);
        }
        let dpi = unsafe { crate::gfx::dpi_at(cursor).max(96.0) as u32 };
        let anchor = RECT {
            left: cursor.x,
            top: cursor.y,
            right: cursor.x + 1,
            bottom: cursor.y + 1,
        };
        unsafe { crate::menu::show(anchor, dpi, items, callback) };
    }

    /// Home / All apps / Categories, drawn on the right of the search box.
    fn draw_tabs(&self, target: &ID2D1HwndRenderTarget, size: D2D_SIZE_F) {
        let labels = ["Home", "All apps", "Categories"];
        let current = match self.view {
            View::Home => 0,
            View::AllApps => 1,
            View::Categories | View::Category(_) => 2,
        };
        for (index, label) in labels.iter().enumerate() {
            let rect = self.tab_rect(size, index);
            let active = index == current;
            let hovered = self.tab_hovered == Some(index);
            let brush = if active {
                self.active.as_ref()
            } else if hovered {
                self.hover.as_ref()
            } else {
                None
            };
            unsafe {
                if let Some(brush) = brush {
                    let rounded = D2D1_ROUNDED_RECT {
                        rect,
                        radiusX: 6.0,
                        radiusY: 6.0,
                    };
                    target.FillRoundedRectangle(&rounded, brush);
                }
                let units: Vec<u16> = label.encode_utf16().collect();
                let brush = if active {
                    self.text.as_ref()
                } else {
                    self.muted.as_ref()
                };
                if let Some(brush) = brush {
                    target.DrawText(
                        &units,
                        &self.hint_format,
                        &rect,
                        brush,
                        D2D1_DRAW_TEXT_OPTIONS_NONE,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
            }
        }
    }

    /// Category tiles: name and app count, click to list that category.
    fn draw_categories(&self, target: &ID2D1HwndRenderTarget, size: D2D_SIZE_F) {
        for (index, name) in CATEGORY_NAMES.iter().enumerate() {
            let rect = self.category_rect(size, index);
            if rect.bottom > size.height - FOOTER_HEIGHT {
                break;
            }
            let hovered = self.category_hovered == Some(index);
            let brush = if hovered {
                self.hover.as_ref()
            } else {
                self.panel.as_ref()
            };
            unsafe {
                if let Some(brush) = brush {
                    let rounded = D2D1_ROUNDED_RECT {
                        rect,
                        radiusX: 8.0,
                        radiusY: 8.0,
                    };
                    target.FillRoundedRectangle(&rounded, brush);
                }
                let units: Vec<u16> = name.encode_utf16().collect();
                if let Some(brush) = self.text.as_ref() {
                    target.DrawText(
                        &units,
                        &self.item_format,
                        &D2D_RECT_F {
                            left: rect.left + 14.0,
                            top: rect.top + 10.0,
                            right: rect.right - 12.0,
                            bottom: rect.top + 38.0,
                        },
                        brush,
                        D2D1_DRAW_TEXT_OPTIONS_NONE,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
                let count = format!("{} apps", self.category_count(index));
                let count: Vec<u16> = count.encode_utf16().collect();
                if let Some(brush) = self.muted.as_ref() {
                    target.DrawText(
                        &count,
                        &self.hint_format,
                        &D2D_RECT_F {
                            left: rect.left + 14.0,
                            top: rect.top + 34.0,
                            right: rect.right - 12.0,
                            bottom: rect.bottom - 6.0,
                        },
                        brush,
                        D2D1_DRAW_TEXT_OPTIONS_NONE,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
            }
        }
    }

    fn draw_sections(
        &mut self,
        target: &ID2D1HwndRenderTarget,
        size: D2D_SIZE_F,
        jobs: &mut Vec<IconJob>,
    ) {
        unsafe {
            for (top, label) in &self.headers {
                let glyphs: Vec<u16> = label.encode_utf16().collect();
                if let Some(muted) = &self.muted {
                    target.DrawText(
                        &glyphs,
                        &self.section_format,
                        &D2D_RECT_F {
                            left: PADDING + 4.0,
                            top: *top,
                            right: size.width - PADDING,
                            bottom: *top + SECTION_HEADER,
                        },
                        muted,
                        D2D1_DRAW_TEXT_OPTIONS_NONE,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
            }

            let slots = std::mem::take(&mut self.slots);
            if let Some(top) = self.empty_hint {
                let label: Vec<u16> = EMPTY_RECENT.encode_utf16().collect();
                if let Some(muted) = &self.muted {
                    target.DrawText(
                        &label,
                        &self.item_format,
                        &D2D_RECT_F {
                            left: PADDING + 6.0,
                            top,
                            right: size.width - PADDING,
                            bottom: top + RECENT_ROW_HEIGHT,
                        },
                        muted,
                        D2D1_DRAW_TEXT_OPTIONS_NONE,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
            }
            for (index, slot) in slots.iter().enumerate() {
                // The footer owns the bottom strip, never paint entries behind it.
                if slot.rect.bottom > size.height - FOOTER_HEIGHT {
                    continue;
                }
                let selected = index == self.selection;
                let hovered = self.hovered == Some(index);
                if selected || hovered {
                    let brush = if selected {
                        self.active.as_ref()
                    } else {
                        self.hover.as_ref()
                    };
                    if let Some(brush) = brush {
                        let rounded = D2D1_ROUNDED_RECT {
                            rect: slot.rect,
                            radiusX: 8.0,
                            radiusY: 8.0,
                        };
                        target.FillRoundedRectangle(&rounded, brush);
                    }
                }

                let app = &self.apps[slot.app];
                if slot.tile {
                    if let Some(brush) = &self.text {
                        let layout = D2D_RECT_F {
                            left: slot.rect.left + 4.0,
                            top: slot.rect.top + 46.0,
                            right: slot.rect.right - 4.0,
                            bottom: slot.rect.bottom - 2.0,
                        };
                        target.PushAxisAlignedClip(&slot.rect, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
                        target.DrawText(
                            &app.name_wide,
                            &self.tile_format,
                            &layout,
                            brush,
                            D2D1_DRAW_TEXT_OPTIONS_NONE,
                            DWRITE_MEASURING_MODE_NATURAL,
                        );
                        target.PopAxisAlignedClip();
                    }
                    jobs.push(IconJob {
                        app: slot.app,
                        x: (slot.rect.left + slot.rect.right) * 0.5 - PIN_ICON_SIZE * 0.5,
                        y: slot.rect.top + 8.0,
                        size: PIN_ICON_SIZE,
                    });
                } else {
                    if let Some(brush) = &self.text {
                        let layout = D2D_RECT_F {
                            left: slot.rect.left + 48.0,
                            top: slot.rect.top,
                            right: slot.rect.right - 104.0,
                            bottom: slot.rect.bottom,
                        };
                        target.PushAxisAlignedClip(&slot.rect, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
                        target.DrawText(
                            &app.name_wide,
                            &self.item_format,
                            &layout,
                            brush,
                            D2D1_DRAW_TEXT_OPTIONS_NONE,
                            DWRITE_MEASURING_MODE_NATURAL,
                        );
                        target.PopAxisAlignedClip();
                    }
                    if let (Some(note), Some(brush)) = (slot.note.as_ref(), &self.muted) {
                        let units: Vec<u16> = note.encode_utf16().collect();
                        target.PushAxisAlignedClip(&slot.rect, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
                        target.DrawText(
                            &units,
                            &self.note_format,
                            &D2D_RECT_F {
                                left: slot.rect.right - 100.0,
                                top: slot.rect.top,
                                right: slot.rect.right - 10.0,
                                bottom: slot.rect.bottom,
                            },
                            brush,
                            D2D1_DRAW_TEXT_OPTIONS_NONE,
                            DWRITE_MEASURING_MODE_NATURAL,
                        );
                        target.PopAxisAlignedClip();
                    }
                    jobs.push(IconJob {
                        app: slot.app,
                        x: slot.rect.left + 14.0,
                        y: slot.rect.top + (RECENT_ROW_HEIGHT - 2.0 - ICON_SIZE) * 0.5,
                        size: ICON_SIZE,
                    });
                }
            }
            self.slots = slots;
        }
    }

    fn draw_results(
        &mut self,
        target: &ID2D1HwndRenderTarget,
        size: D2D_SIZE_F,
        jobs: &mut Vec<IconJob>,
    ) {
        let visible = self.visible_items().max(1);
        let start = self.scroll.min(self.filtered.len());
        let end = (start + visible).min(self.filtered.len());

        unsafe {
            for position in start..end {
                let app_index = self.filtered[position];
                let row = position - start;
                let top = LIST_TOP + row as f32 * ITEM_HEIGHT;
                let rect = D2D_RECT_F {
                    left: PADDING,
                    top,
                    right: size.width - PADDING,
                    bottom: top + ITEM_HEIGHT - 2.0,
                };

                let selected = position == self.selection;
                let hovered = self.hovered == Some(position);
                if selected || hovered {
                    let brush = if selected {
                        self.active.as_ref()
                    } else {
                        self.hover.as_ref()
                    };
                    if let Some(brush) = brush {
                        let rounded = D2D1_ROUNDED_RECT {
                            rect,
                            radiusX: 6.0,
                            radiusY: 6.0,
                        };
                        target.FillRoundedRectangle(&rounded, brush);
                    }
                }

                let app = &self.apps[app_index];
                if let Some(brush) = &self.text {
                    let layout = D2D_RECT_F {
                        left: rect.left + 48.0,
                        top: rect.top,
                        right: rect.right - 10.0,
                        bottom: rect.bottom,
                    };
                    target.PushAxisAlignedClip(&rect, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
                    target.DrawText(
                        &app.name_wide,
                        &self.item_format,
                        &layout,
                        brush,
                        D2D1_DRAW_TEXT_OPTIONS_NONE,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                    target.PopAxisAlignedClip();
                }

                jobs.push(IconJob {
                    app: app_index,
                    x: rect.left + 14.0,
                    y: rect.top + (ITEM_HEIGHT - 2.0 - ICON_SIZE) * 0.5,
                    size: ICON_SIZE,
                });
            }

            if self.filtered.is_empty() {
                if let Some(muted) = &self.muted {
                    let text: Vec<u16> = EMPTY_HINT.encode_utf16().collect();
                    let layout = D2D_RECT_F {
                        left: PADDING,
                        top: LIST_TOP,
                        right: size.width - PADDING,
                        bottom: size.height - PADDING,
                    };
                    target.DrawText(
                        &text,
                        &self.hint_format,
                        &layout,
                        muted,
                        D2D1_DRAW_TEXT_OPTIONS_NONE,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                    // Alphabetical views get a letter marker so a long list still reads
                    // as grouped by initial. Drawn last so the rows never cover it.
                    if let Some(letter) = self.sticky_letter() {
                        let units: Vec<u16> = letter.encode_utf16().collect();
                        if let Some(brush) = self.accent.as_ref() {
                            target.DrawText(
                                &units,
                                &self.section_format,
                                &D2D_RECT_F {
                                    left: size.width - PADDING - 28.0,
                                    top: LIST_TOP + 6.0,
                                    right: size.width - PADDING,
                                    bottom: LIST_TOP + 28.0,
                                },
                                brush,
                                D2D1_DRAW_TEXT_OPTIONS_NONE,
                                DWRITE_MEASURING_MODE_NATURAL,
                            );
                        }
                    }
                }
            }
        }
    }

    unsafe fn draw_icon_jobs(&mut self, jobs: Vec<IconJob>) {
        for job in &jobs {
            if !self.apps[job.app].icon_tried {
                self.apps[job.app].icon = icon_for(&self.apps[job.app].path);
                self.apps[job.app].icon_tried = true;
            }
        }

        let Some(gdi) = &self.gdi else {
            return;
        };
        let scale = GetDpiForWindow(self.hwnd).max(96) as f32 / 96.0;
        let Ok(hdc) = gdi.GetDC(D2D1_DC_INITIALIZE_MODE_COPY) else {
            return;
        };

        for job in &jobs {
            let Some(icon) = self.apps[job.app].icon else {
                continue;
            };
            let pixels = (job.size * scale).round().max(1.0) as i32;
            let x = (job.x * scale).round() as i32;
            let y = (job.y * scale).round() as i32;
            let _ = DrawIconEx(hdc, x, y, icon, pixels, pixels, 0, None, DI_NORMAL);
        }

        let _ = gdi.ReleaseDC(None);
    }

    fn mouse_dips(&self, lparam: LPARAM) -> (f32, f32) {
        let packed = lparam.0 as usize;
        let x = (packed & 0xFFFF) as u16 as i16 as f32;
        let y = ((packed >> 16) & 0xFFFF) as u16 as i16 as f32;
        let scale = unsafe { GetDpiForWindow(self.hwnd).max(96) as f32 } / 96.0;
        (x / scale, y / scale)
    }
}

unsafe fn launch(app: &AppEntry) {
    crate::taskbar::open_detached(app.path_text.clone(), None, SW_SHOWNORMAL);
}

unsafe fn icon_for(path: &[u16]) -> Option<HICON> {
    let mut info = SHFILEINFOW::default();
    let result = SHGetFileInfoW(
        PCWSTR(path.as_ptr()),
        FILE_ATTRIBUTE_NORMAL,
        Some(&mut info),
        size_of::<SHFILEINFOW>() as u32,
        SHGFI_ICON | SHGFI_LARGEICON,
    );
    if result != 0 && !info.hIcon.0.is_null() {
        return Some(info.hIcon);
    }

    const SHELL_PREFIX: [u16; 6] = [
        b's' as u16,
        b'h' as u16,
        b'e' as u16,
        b'l' as u16,
        b'l' as u16,
        b':' as u16,
    ];
    if path.len() >= SHELL_PREFIX.len() && path[..SHELL_PREFIX.len()] == SHELL_PREFIX {
        let item: windows::core::Result<IShellItem> =
            SHCreateItemFromParsingName(PCWSTR(path.as_ptr()), None);
        if let Ok(item) = item {
            if let Ok(factory) = item.cast::<IShellItemImageFactory>() {
                if let Ok(bitmap) = factory.GetImage(SIZE { cx: 32, cy: 32 }, SIIGBF_ICONONLY) {
                    if let Some(icon) = icon_from_bitmap(bitmap) {
                        return Some(icon);
                    }
                }
            }
        }
    }

    None
}

unsafe fn icon_from_bitmap(bitmap: HBITMAP) -> Option<HICON> {
    let mask = CreateBitmap(32, 32, 1, 1, None);
    if mask.is_invalid() {
        let _ = DeleteObject(bitmap.into());
        return None;
    }

    let info = ICONINFO {
        fIcon: BOOL(1),
        xHotspot: 0,
        yHotspot: 0,
        hbmMask: mask,
        hbmColor: bitmap,
    };
    let icon = CreateIconIndirect(&info).ok();
    let _ = DeleteObject(bitmap.into());
    let _ = DeleteObject(mask.into());
    icon
}

fn contains_rect(rect: D2D_RECT_F, x: f32, y: f32) -> bool {
    x >= rect.left && x < rect.right && y >= rect.top && y < rect.bottom
}

/// Account name shown in the Start footer.
fn user_name() -> String {
    std::env::var("USERNAME").unwrap_or_else(|_| "User".to_string())
}

/// One or two letters for the avatar circle.
fn initials(name: &str) -> String {
    let mut letters: Vec<char> = Vec::new();
    for word in name
        .split([' ', '.', '-', '_'])
        .filter(|word| !word.is_empty())
    {
        if let Some(first) = word.chars().next() {
            letters.push(first.to_uppercase().next().unwrap_or(first));
        }
        if letters.len() == 2 {
            break;
        }
    }
    if letters.is_empty() {
        letters.push('R');
    }
    letters.into_iter().collect()
}

/// Relative time the way the Start menu's "Recent" list shows it.
fn relative_time(last_used: u64) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0);
    if last_used == 0 || last_used > now {
        return String::new();
    }
    let elapsed = now - last_used;
    match elapsed {
        0..=90 => "just now".to_string(),
        91..=3_600 => format!("{} min ago", elapsed / 60),
        3_601..=21_600 => format!("{} h ago", elapsed / 3_600),
        21_601..=86_400 => "today".to_string(),
        86_401..=172_800 => "yesterday".to_string(),
        _ => {
            let days_back = (elapsed / 86_400) as i64;
            let today = crate::calendar::today();
            let days = crate::calendar::days_from_civil(today.0, today.1, today.2) - days_back;
            let (year, month, day) = crate::calendar::civil_from_days(days);
            format!("{day:02}.{month:02}.{year}")
        }
    }
}

/// Loads the Start-menu catalog (shortcuts plus packaged apps). Runs on the
/// worker thread started by `reload_if_stale`, never on the UI thread:
/// enumerating `shell:AppsFolder` alone takes well over a second.
fn load_catalog() -> Vec<RawApp> {
    use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
    let initialized = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok() };
    let mut entries = Vec::new();
    let mut seen = HashSet::new();
    for root in start_menu_roots() {
        walk(&root, 0, &mut entries, &mut seen);
    }
    unsafe {
        load_uwp(&mut entries, &mut seen);
    }
    entries.sort_by_key(|entry| entry.name.to_lowercase());
    entries.truncate(700);
    if initialized {
        unsafe {
            CoUninitialize();
        }
    }
    entries
}

unsafe fn load_uwp(entries: &mut Vec<RawApp>, seen: &mut HashSet<String>) {
    let folder: windows::core::Result<IShellItem> =
        SHCreateItemFromParsingName(w!("shell:AppsFolder"), None);
    let Ok(folder) = folder else {
        return;
    };

    let enumerator: windows::core::Result<IEnumShellItems> =
        folder.BindToHandler(None, &BHID_EnumItems);
    let Ok(enumerator) = enumerator else {
        return;
    };

    let mut added = 0;
    loop {
        let mut items: [Option<IShellItem>; 1] = [None];
        let mut fetched = 0u32;
        if enumerator.Next(&mut items, Some(&mut fetched)).is_err() || fetched == 0 {
            break;
        }
        let Some(item) = items[0].take() else {
            break;
        };

        let Ok(name_pointer) = item.GetDisplayName(SIGDN_NORMALDISPLAY) else {
            continue;
        };
        let name = take_pwstr(name_pointer);
        if name.is_empty() {
            continue;
        }

        let Ok(id_pointer) = item.GetDisplayName(SIGDN_DESKTOPABSOLUTEPARSING) else {
            continue;
        };
        let id = take_pwstr(id_pointer);
        if id.is_empty() || !seen.insert(name.to_lowercase()) {
            continue;
        }

        entries.push(RawApp {
            name: name.clone(),
            path_text: format!("shell:AppsFolder\\{id}"),
        });
        added += 1;
        if added > 500 {
            break;
        }
    }
}

unsafe fn take_pwstr(pointer: PWSTR) -> String {
    if pointer.0.is_null() {
        return String::new();
    }
    let mut length = 0;
    while *pointer.0.add(length) != 0 {
        length += 1;
    }
    let text = String::from_utf16_lossy(std::slice::from_raw_parts(pointer.0, length));
    CoTaskMemFree(Some(pointer.0 as *const c_void));
    text
}

fn start_menu_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Ok(appdata) = std::env::var("APPDATA") {
        roots.push(PathBuf::from(appdata).join("Microsoft\\Windows\\Start Menu\\Programs"));
    }
    if let Ok(programdata) = std::env::var("ProgramData") {
        roots.push(PathBuf::from(programdata).join("Microsoft\\Windows\\Start Menu\\Programs"));
    }
    roots
}

fn walk(dir: &Path, depth: u32, entries: &mut Vec<RawApp>, seen: &mut HashSet<String>) {
    if depth > 4 {
        return;
    }
    let Ok(read) = std::fs::read_dir(dir) else {
        return;
    };
    let mut paths: Vec<PathBuf> = read.flatten().map(|entry| entry.path()).collect();
    paths.sort();
    for path in paths {
        if path.is_dir() {
            walk(&path, depth + 1, entries, seen);
            continue;
        }
        let extension = path
            .extension()
            .and_then(|value| value.to_str())
            .unwrap_or("");
        if !extension.eq_ignore_ascii_case("lnk") && !extension.eq_ignore_ascii_case("url") {
            continue;
        }
        let Some(name) = path.file_stem().and_then(|value| value.to_str()) else {
            continue;
        };
        if name.is_empty() || !seen.insert(name.to_lowercase()) {
            continue;
        }
        entries.push(RawApp {
            name: name.to_string(),
            path_text: path.to_string_lossy().into_owned(),
        });
    }
}

unsafe fn glyph_text_format(
    factory: &IDWriteFactory,
    size: f32,
) -> windows::core::Result<IDWriteTextFormat> {
    let format = create_format(factory, FONT_GLYPHS, size)
        .or_else(|_| create_format(factory, FONT_FALLBACK, size))?;
    format.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
    format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
    format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
    Ok(format)
}

unsafe fn text_format(
    factory: &IDWriteFactory,
    size: f32,
    alignment: DWRITE_TEXT_ALIGNMENT,
) -> windows::core::Result<IDWriteTextFormat> {
    let format = create_format(factory, FONT_PRIMARY, size)
        .or_else(|_| create_format(factory, FONT_FALLBACK, size))?;
    format.SetTextAlignment(alignment)?;
    format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
    format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
    Ok(format)
}

unsafe fn create_format(
    factory: &IDWriteFactory,
    family: PCWSTR,
    size: f32,
) -> windows::core::Result<IDWriteTextFormat> {
    factory.CreateTextFormat(
        family,
        None::<&IDWriteFontCollection>,
        DWRITE_FONT_WEIGHT_NORMAL,
        DWRITE_FONT_STYLE_NORMAL,
        DWRITE_FONT_STRETCH_NORMAL,
        size,
        LOCALE,
    )
}

fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

unsafe fn state(hwnd: HWND) -> Option<&'static mut Launcher> {
    let pointer = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Launcher;
    if pointer.is_null() {
        None
    } else {
        Some(&mut *pointer)
    }
}

unsafe fn key_matches(key: u16, virtual_key: VIRTUAL_KEY) -> bool {
    key == virtual_key.0
}

pub unsafe extern "system" fn wndproc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if crate::anim::handle(hwnd, message, wparam) {
        return LRESULT(0);
    }
    match message {
        WM_CREATE => match Launcher::new(hwnd) {
            Ok(launcher) => {
                let pointer = Box::into_raw(Box::new(launcher));
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, pointer as isize);
                LRESULT(0)
            }
            Err(_) => LRESULT(-1),
        },
        WM_APP_CATALOG => {
            if let Some(launcher) = state(hwnd) {
                launcher.finish_catalog_job();
            }
            LRESULT(0)
        }
        WM_PAINT => {
            if let Some(launcher) = state(hwnd) {
                launcher.paint();
            }
            LRESULT(0)
        }
        WM_SIZE => {
            let _ = InvalidateRect(Some(hwnd), None, false);
            LRESULT(0)
        }
        WM_ACTIVATE => {
            if (wparam.0 & 0xFFFF) as u32 == WA_INACTIVE {
                hide(hwnd);
            }
            LRESULT(0)
        }
        WM_DPICHANGED => {
            if let Some(launcher) = state(hwnd) {
                if let Some(mut anchor) = launcher.anchor {
                    anchor.dpi = ((wparam.0 >> 16) & 0xFFFF) as u32;
                    launcher.anchor = Some(anchor);
                    position(hwnd, anchor);
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            hide(hwnd);
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_CHAR => {
            let code = wparam.0 as u32;
            if code >= 0x20 && code != 0x7F {
                if let Some(character) = char::from_u32(code) {
                    if let Some(launcher) = state(hwnd) {
                        launcher.query.push(character);
                        launcher.selection = 0;
                        launcher.scroll = 0;
                        launcher.rebuild_filtered();
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                }
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let key = wparam.0 as u16;
            let mut handled = true;
            if let Some(launcher) = state(hwnd) {
                if key_matches(key, VK_ESCAPE) {
                    hide(hwnd);
                } else if key_matches(key, VK_RETURN) {
                    launcher.launch_selected();
                } else if key_matches(key, VK_BACK) {
                    launcher.query.pop();
                    launcher.selection = 0;
                    launcher.scroll = 0;
                    launcher.rebuild_filtered();
                    let _ = InvalidateRect(Some(hwnd), None, false);
                } else if key_matches(key, VK_UP)
                    || key_matches(key, VK_DOWN)
                    || key_matches(key, VK_LEFT)
                    || key_matches(key, VK_RIGHT)
                {
                    if launcher.query.is_empty() {
                        launcher.move_selection(key);
                    } else if key_matches(key, VK_UP) {
                        launcher.selection = launcher.selection.saturating_sub(1);
                        launcher.ensure_selection_visible();
                    } else if key_matches(key, VK_DOWN) {
                        if !launcher.filtered.is_empty() {
                            launcher.selection =
                                (launcher.selection + 1).min(launcher.filtered.len() - 1);
                        }
                        launcher.ensure_selection_visible();
                    }
                    let _ = InvalidateRect(Some(hwnd), None, false);
                } else if key_matches(key, VK_PRIOR) {
                    launcher.selection = launcher
                        .selection
                        .saturating_sub(launcher.visible_items().max(1));
                    launcher.ensure_selection_visible();
                    let _ = InvalidateRect(Some(hwnd), None, false);
                } else if key_matches(key, VK_NEXT) {
                    let page = launcher.visible_items().max(1);
                    launcher.selection =
                        (launcher.selection + page).min(launcher.filtered.len().saturating_sub(1));
                    launcher.ensure_selection_visible();
                    let _ = InvalidateRect(Some(hwnd), None, false);
                } else if key_matches(key, VK_HOME) {
                    launcher.selection = 0;
                    launcher.scroll = 0;
                    let _ = InvalidateRect(Some(hwnd), None, false);
                } else if key_matches(key, VK_END) {
                    launcher.selection = launcher.filtered.len().saturating_sub(1);
                    launcher.ensure_selection_visible();
                    let _ = InvalidateRect(Some(hwnd), None, false);
                } else {
                    handled = false;
                }
            } else {
                handled = false;
            }
            if handled {
                return LRESULT(0);
            }
            DefWindowProcW(hwnd, message, wparam, lparam)
        }
        WM_MOUSEMOVE => {
            if let Some(launcher) = state(hwnd) {
                let (x, y) = launcher.mouse_dips(lparam);
                let hovered = launcher.item_at(x, y);
                if hovered != launcher.hovered {
                    launcher.hovered = hovered;
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
                let size = launcher.last_size;
                let tab = (size.width > 0.0)
                    .then(|| launcher.tab_at(size, x, y))
                    .flatten();
                let category = (size.width > 0.0 && launcher.view == View::Categories)
                    .then(|| launcher.category_at(size, x, y))
                    .flatten();
                if tab != launcher.tab_hovered || category != launcher.category_hovered {
                    launcher.tab_hovered = tab;
                    launcher.category_hovered = category;
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
                let size = launcher.last_size;
                let power_hover = size.width > 0.0
                    && contains_rect(launcher.power_rect(size), x, y)
                    && hovered.is_none();
                if power_hover != launcher.power_hover {
                    launcher.power_hover = power_hover;
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
                if !launcher.tracking_mouse {
                    let mut track = TRACKMOUSEEVENT {
                        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    if TrackMouseEvent(&mut track).is_ok() {
                        launcher.tracking_mouse = true;
                    }
                }
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE_MESSAGE => {
            if let Some(launcher) = state(hwnd) {
                launcher.tracking_mouse = false;
                if launcher.hovered.take().is_some() {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            if let Some(launcher) = state(hwnd) {
                let (x, y) = launcher.mouse_dips(lparam);
                let size = launcher.last_size;
                if size.width > 0.0 && contains_rect(launcher.power_rect(size), x, y) {
                    launcher.show_power_menu();
                } else if size.width > 0.0
                    && let Some(tab) = launcher.tab_at(size, x, y)
                {
                    let view = match tab {
                        0 => View::Home,
                        1 => View::AllApps,
                        _ => View::Categories,
                    };
                    launcher.set_view(view);
                    let _ = InvalidateRect(Some(hwnd), None, false);
                } else if size.width > 0.0
                    && launcher.view == View::Categories
                    && let Some(category) = launcher.category_at(size, x, y)
                {
                    launcher.set_view(View::Category(category));
                    let _ = InvalidateRect(Some(hwnd), None, false);
                } else if let Some(position) = launcher.item_at(x, y) {
                    launcher.selection = position;
                    launcher.launch_selected();
                }
            }
            LRESULT(0)
        }
        WM_RBUTTONUP => {
            if let Some(launcher) = state(hwnd) {
                let (x, y) = launcher.mouse_dips(lparam);
                if let Some(position) = launcher.item_at(x, y) {
                    launcher.selection = position;
                    launcher.show_item_menu(position);
                }
            }
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam.0 >> 16) & 0xFFFF) as u16 as i16;
            if let Some(launcher) = state(hwnd) {
                if delta > 0 {
                    launcher.scroll = launcher.scroll.saturating_sub(3);
                } else {
                    launcher.scroll = launcher.scroll.saturating_add(3);
                }
                launcher.clamp_scroll();
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            let pointer = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Launcher;
            if !pointer.is_null() {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                drop(Box::from_raw(pointer));
            }
            LAUNCHER_HWND.store(0, Ordering::Relaxed);
            VISIBLE.store(false, Ordering::Relaxed);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, message, wparam, lparam),
    }
}

const WM_MOUSELEAVE_MESSAGE: u32 = 0x02A3;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uwp_icon_converts_to_hicon() {
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(
                None,
                windows::Win32::System::Com::COINIT_APARTMENTTHREADED,
            );

            let folder: windows::core::Result<IShellItem> =
                SHCreateItemFromParsingName(w!("shell:AppsFolder"), None);
            let folder = folder.expect("shell:AppsFolder");
            let enumerator: windows::core::Result<IEnumShellItems> =
                folder.BindToHandler(None, &BHID_EnumItems);
            let enumerator = enumerator.expect("AppsFolder enumerator");

            let mut target: Option<String> = None;
            loop {
                let mut items: [Option<IShellItem>; 1] = [None];
                let mut fetched = 0u32;
                if enumerator.Next(&mut items, Some(&mut fetched)).is_err() || fetched == 0 {
                    break;
                }
                let Some(item) = items[0].take() else {
                    break;
                };
                let Ok(name_pointer) = item.GetDisplayName(SIGDN_NORMALDISPLAY) else {
                    continue;
                };
                let name = take_pwstr(name_pointer);
                if name.eq_ignore_ascii_case("Kalkulator")
                    || name.eq_ignore_ascii_case("Calculator")
                {
                    let Ok(id_pointer) = item.GetDisplayName(SIGDN_DESKTOPABSOLUTEPARSING) else {
                        continue;
                    };
                    target = Some(take_pwstr(id_pointer));
                    break;
                }
            }

            let Some(id) = target else {
                eprintln!("Kalkulator niedostepny - pomijam test");
                return;
            };

            let wide: Vec<u16> = format!("shell:AppsFolder\\{id}")
                .encode_utf16()
                .chain(Some(0))
                .collect();
            let item: IShellItem =
                SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None).expect("item");
            let factory = item
                .cast::<IShellItemImageFactory>()
                .expect("image factory");
            let bitmap = factory
                .GetImage(SIZE { cx: 32, cy: 32 }, SIIGBF_ICONONLY)
                .expect("bitmap");
            assert!(!bitmap.is_invalid(), "pusty bitmap");
            let icon = icon_from_bitmap(bitmap).expect("HICON");
            let _ = DestroyIcon(icon);

            let icon = icon_for(&wide);
            assert!(icon.is_some(), "icon_for nie zwrocil ikony dla {id}");
            if let Some(icon) = icon {
                let _ = DestroyIcon(icon);
            }
        }
    }

    #[test]
    fn raw_catalog_entries_convert_to_wide_paths() {
        let entry = RawApp {
            name: "Notepad".to_string(),
            path_text: "C:\\tools\\notepad.exe".to_string(),
        }
        .into_entry();
        assert_eq!(entry.name, "Notepad");
        assert_eq!(
            entry.name_wide,
            "Notepad".encode_utf16().collect::<Vec<u16>>()
        );
        let expected: Vec<u16> = "C:\\tools\\notepad.exe"
            .encode_utf16()
            .chain(Some(0))
            .collect();
        assert_eq!(entry.path, expected);
        assert_eq!(entry.path_text, "C:\\tools\\notepad.exe");
        assert!(entry.icon.is_none());
        assert!(!entry.icon_tried);
    }
}

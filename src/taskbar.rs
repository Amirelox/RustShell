#![allow(unsafe_op_in_unsafe_fn)]

use std::cell::{Cell, RefCell};
use std::mem::size_of;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};

use windows::Win32::Foundation::HINSTANCE;
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    BeginPaint, EndPaint, EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, InvalidateRect,
    MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromPoint,
    MonitorFromWindow, PAINTSTRUCT, UpdateWindow,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::Threading::{
    AttachThreadInput, GetCurrentThreadId, OpenProcess, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE, QueryFullProcessImageNameW,
    TerminateProcess,
};
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, SetCapture, SetFocus, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent,
    VK_APPS, VK_CONTROL, VK_ESCAPE, VK_F10, VK_LEFT, VK_RETURN, VK_RIGHT, VK_SHIFT, VK_SPACE,
};
use windows::Win32::UI::Shell::{
    ABE_BOTTOM, ABE_LEFT, ABE_RIGHT, ABE_TOP, ABM_NEW, ABM_REMOVE, ABM_SETPOS, ABN_POSCHANGED,
    APPBARDATA, DragAcceptFiles, DragFinish, DragQueryFileW, DragQueryPoint, HDROP,
    SHAppBarMessage, ShellExecuteW,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, Interface, PCWSTR, PWSTR, w};

const BASE_HEIGHT_DIPS: f32 = 48.0;
const TIMER_ID: usize = 1;
const PREVIEW_TIMER: usize = 2;
const AUTOHIDE_TIMER: usize = 3;
const PREVIEW_DELAY_MS: u32 = 300;
const START_WIDTH: f32 = crate::tokens::START_WIDTH;
const BUTTON_WIDTH: f32 = crate::tokens::APP_BUTTON_WIDTH;
const BUTTON_GAP: f32 = crate::tokens::APP_BUTTON_GAP;
const ICON_SIZE: f32 = crate::tokens::APP_ICON;
const CLOCK_AREA: f32 = crate::tokens::CLOCK_WIDTH;
const TRAY_SLOT: f32 = crate::tokens::TRAY_SLOT;
const TRAY_ICON: f32 = 16.0;
const MAX_TRAY_VISIBLE: usize = crate::tray::INLINE_LIMIT;
const TRAY_OVERFLOW_SLOT: f32 = crate::tokens::TRAY_OVERFLOW_WIDTH;
const BELL_WIDTH: f32 = crate::tokens::BELL_WIDTH;
const TASKVIEW_SLOT: f32 = crate::tokens::TASK_VIEW_WIDTH;
const SEARCH_SLOT: f32 = crate::tokens::SEARCH_WIDTH;
/// Input language chip (`EN`, `PL`). Measured on the Windows 11 bar: 40-44 DIP.
const LANGUAGE_WIDTH: f32 = 44.0;
/// How long an "End task" request waits for `WM_CLOSE` before killing the process.
const END_TASK_GRACE_MS: u64 = 900;

// Windows minimised by "Show desktop", restored on the next click.
thread_local! {
    static MINIMIZED: RefCell<Vec<HWND>> = const { RefCell::new(Vec::new()) };
}

struct DesktopContext {
    monitor: HMONITOR,
    process_id: u32,
    items: Vec<HWND>,
}

fn window_class(hwnd: HWND) -> String {
    let mut buffer = [0u16; 256];
    let length = unsafe { GetClassNameW(hwnd, &mut buffer) };
    if length > 0 {
        String::from_utf16_lossy(&buffer[..length as usize])
    } else {
        String::new()
    }
}

unsafe extern "system" fn collect_desktop_window(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let context = &mut *(lparam.0 as *mut DesktopContext);
    if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
        return BOOL(1);
    }
    if let Ok(owner) = GetWindow(hwnd, GW_OWNER)
        && !owner.is_invalid()
    {
        return BOOL(1);
    }
    let mut process_id = 0u32;
    GetWindowThreadProcessId(hwnd, Some(&mut process_id));
    if process_id == context.process_id && window_class(hwnd) != "RustShellFiles" {
        return BOOL(1);
    }
    if MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) != context.monitor {
        return BOOL(1);
    }
    context.items.push(hwnd);
    BOOL(1)
}
const SYSTEM_TRAY_WIDTH: f32 = crate::tokens::SYSTEM_TRAY_WIDTH;
pub(crate) const WM_APP_REFRESH: u32 = WM_APP + 1;
pub const WM_APP_SYNC_MONITORS: u32 = WM_APP + 2;
const WM_MOUSELEAVE_MESSAGE: u32 = 0x02A3;
/// `WM_POWERBROADCAST` wParam values (winuser.h `PBT_APM*`) — not exported by
/// the `windows` crate, so spelled out here.
const PBT_APMRESUMECRITICAL: usize = 0x0006;
const PBT_APMRESUMESUSPEND: usize = 0x0007;
const PBT_APMRESUMEAUTOMATIC: usize = 0x0012;

const FONT_PRIMARY: PCWSTR = w!("Segoe UI Variable Text");
const FONT_FALLBACK: PCWSTR = w!("Segoe UI");
const FONT_GLYPHS: PCWSTR = w!("Segoe MDL2 Assets");
const LOCALE: PCWSTR = w!("en-US");
const GLYPH_BELL: &str = "\u{E7ED}";
const GLYPH_TASKVIEW: &str = "\u{E7C4}";
const GLYPH_SEARCH: &str = "\u{E721}";
const GLYPH_WIFI: &str = "\u{E701}";
const GLYPH_VOLUME: &str = "\u{E767}";
const GLYPH_MUTE: &str = "\u{E74F}";
const GLYPH_BATTERY: &str = "\u{E83F}";

static REFRESH_PENDING: AtomicBool = AtomicBool::new(false);
static HOST_HWND: AtomicIsize = AtomicIsize::new(0);

thread_local! {
    static BARS: RefCell<Vec<(isize, isize)>> = const { RefCell::new(Vec::new()) };
    static HOOKS: Cell<[isize; 3]> = const { Cell::new([0; 3]) };
    static PENDING_MONITOR: Cell<isize> = const { Cell::new(0) };
    static CONFIG: Cell<Config> = const { Cell::new(Config {
        edge: ABE_BOTTOM,
        reserve_space: true,
        height_dips: BASE_HEIGHT_DIPS,
        auto_hide: false,
        replace_native: false,
        buttons_scope: 0,
        hide_fullscreen: true,
        height_from_flag: false,
        tray_all_displays: false,
    }) };
    static POSITIONING: Cell<bool> = const { Cell::new(false) };
}

#[derive(Clone, Copy, Debug)]
pub struct Config {
    pub edge: u32,
    pub reserve_space: bool,
    pub height_dips: f32,
    pub auto_hide: bool,
    pub replace_native: bool,
    /// Which windows get a button: 0 = every monitor, 1 = primary + this
    /// monitor, 2 = this monitor only (Windows `MMTaskbarMode`).
    pub buttons_scope: u8,
    /// Hide the bar while a fullscreen app runs on its monitor.
    pub hide_fullscreen: bool,
    /// True when `--height=` was passed, so `TaskbarSi` must not win.
    pub height_from_flag: bool,
    /// Keep the tray, the chevron and the network cluster on every bar.
    pub tray_all_displays: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            edge: ABE_BOTTOM,
            reserve_space: true,
            height_dips: BASE_HEIGHT_DIPS,
            auto_hide: false,
            replace_native: false,
            buttons_scope: 0,
            hide_fullscreen: true,
            height_from_flag: false,
            tray_all_displays: false,
        }
    }
}

impl Config {
    pub fn from_args() -> Self {
        let mut config = Self::default();
        for arg in std::env::args().skip(1) {
            match arg.as_str() {
                "--top" => config.edge = ABE_TOP,
                "--overlay" => config.reserve_space = false,
                "--auto-hide" => config.auto_hide = true,
                "--buttons=current" => config.buttons_scope = 2,
                "--buttons=primary" => config.buttons_scope = 1,
                "--buttons=all" => config.buttons_scope = 0,
                "--no-fullscreen-hide" => config.hide_fullscreen = false,
                "--tray-all-displays" => config.tray_all_displays = true,
                // Explorer keeps its appbar reservation while its bar is only
                // hidden, so the strip below the work area is already free:
                // never register a second appbar on top of it.
                "--replace" => {
                    config.replace_native = true;
                    config.reserve_space = false;
                }
                _ => {
                    if let Some(value) = arg.strip_prefix("--height=") {
                        if let Ok(height) = value.parse::<f32>() {
                            config.height_dips = height.clamp(24.0, 96.0);
                            config.height_from_flag = true;
                        }
                    }
                }
            }
        }
        config
    }
}

pub fn set_config(config: Config) {
    CONFIG.with(|slot| slot.set(config));
}

fn config() -> Config {
    CONFIG.with(|slot| slot.get())
}

/// Handle of the primary monitor, so a bar knows whether it is "the" bar.
fn primary_monitor() -> HMONITOR {
    unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) }
}

/// True when the shell should step aside on `monitor`: either the shell itself
/// reports a fullscreen D3D app, or the foreground window covers the monitor
/// edge to edge without the 8 px overhang a maximised window has.
unsafe fn monitor_is_fullscreen(monitor: HMONITOR) -> bool {
    use windows::Win32::UI::Shell::{
        QUNS_BUSY, QUNS_RUNNING_D3D_FULL_SCREEN, SHQueryUserNotificationState,
    };

    if let Ok(state) = SHQueryUserNotificationState()
        && (state == QUNS_RUNNING_D3D_FULL_SCREEN || state == QUNS_BUSY)
    {
        return true;
    }

    let foreground = GetForegroundWindow();
    if foreground.0.is_null() {
        return false;
    }
    let mut owner = 0u32;
    GetWindowThreadProcessId(foreground, Some(&mut owner));
    if owner == std::process::id() {
        return false;
    }
    if MonitorFromWindow(foreground, MONITOR_DEFAULTTONEAREST).0 != monitor.0 {
        return false;
    }
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if !GetMonitorInfoW(monitor, &mut info).as_bool() {
        return false;
    }
    let mut rect = RECT::default();
    if GetWindowRect(foreground, &mut rect).is_err() {
        return false;
    }
    let area = info.rcMonitor;
    let covers = rect.left <= area.left
        && rect.top <= area.top
        && rect.right >= area.right
        && rect.bottom >= area.bottom;
    if !covers {
        return false;
    }
    // A maximised window sticks out by the invisible resize border; a real
    // fullscreen window matches the monitor exactly.
    let overhangs = rect.left < area.left
        || rect.top < area.top
        || rect.right > area.right
        || rect.bottom > area.bottom;
    !overhangs
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Hit {
    Start,
    Search,
    ShowDesktop,
    Group(usize),
    Clock,
    Tray(usize),
    TrayOverflow,
    Notifications,
    QuickSettings,
    TaskView,
    Language,
}

struct GroupWindow {
    hwnd: HWND,
    title: String,
    #[allow(dead_code)] // used by the window previews (T4)
    title_wide: Vec<u16>,
    icon: Option<HICON>,
}

impl GroupWindow {
    fn new(hwnd: HWND, title: String, icon: Option<HICON>) -> Self {
        let title_wide = title.encode_utf16().collect();
        Self {
            hwnd,
            title,
            title_wide,
            icon,
        }
    }
}

struct TaskGroup {
    key: String,
    windows: Vec<GroupWindow>,
    last_active: HWND,
    rect: D2D_RECT_F,
    /// True when the app is pinned to the bar, so it stays without windows.
    pinned: bool,
    /// Executable behind the group, used to launch a pinned app.
    launch: Option<String>,
    /// Icon of a pinned app that has no window to ask.
    pinned_icon: Option<HICON>,
}

impl TaskGroup {
    fn contains(&self, hwnd: HWND) -> bool {
        self.windows.iter().any(|window| window.hwnd == hwnd)
    }

    fn display_index(&self, foreground: HWND) -> usize {
        if let Some(index) = self
            .windows
            .iter()
            .position(|window| window.hwnd == foreground)
        {
            return index;
        }
        if let Some(index) = self
            .windows
            .iter()
            .position(|window| window.hwnd == self.last_active)
        {
            return index;
        }
        0
    }
}

struct EnumContext {
    taskbar: HWND,
    monitor: HMONITOR,
    /// Show buttons for windows on every monitor, not only this one.
    all_monitors: bool,
    process_id: u32,
    items: Vec<(HWND, String)>,
}

pub struct Taskbar {
    hwnd: HWND,
    monitor: HMONITOR,
    /// True for the monitor that hosts the primary desktop.
    is_primary: bool,
    config: Config,
    d2d: ID2D1Factory,
    target: Option<ID2D1HwndRenderTarget>,
    gdi: Option<ID2D1GdiInteropRenderTarget>,
    background: Option<ID2D1SolidColorBrush>,
    border: Option<ID2D1SolidColorBrush>,
    text: Option<ID2D1SolidColorBrush>,
    muted: Option<ID2D1SolidColorBrush>,
    hover: Option<ID2D1SolidColorBrush>,
    active: Option<ID2D1SolidColorBrush>,
    accent: Option<ID2D1SolidColorBrush>,
    clock_format: IDWriteTextFormat,
    date_format: IDWriteTextFormat,
    last_date: String,
    #[allow(dead_code)] // used by the window previews (T4)
    task_format: IDWriteTextFormat,
    glyph_format: IDWriteTextFormat,
    /// Small bold digits for the notification badge.
    badge_format: IDWriteTextFormat,
    /// Text colour on top of the accent badge.
    theme_badge_text: Option<ID2D1SolidColorBrush>,
    callback_message: u32,
    appbar_registered: bool,
    timer: usize,
    last_clock: String,
    groups: Vec<TaskGroup>,
    start_rect: D2D_RECT_F,
    search_rect: D2D_RECT_F,
    show_desktop_rect: D2D_RECT_F,
    clock_rect: D2D_RECT_F,
    tray_rect: D2D_RECT_F,
    overflow_rect: D2D_RECT_F,
    notify_rect: D2D_RECT_F,
    quicksettings_rect: D2D_RECT_F,
    taskview_rect: D2D_RECT_F,
    /// Input language chip, empty when only one layout is installed.
    language_rect: D2D_RECT_F,
    language_label: String,
    visible_tray: usize,
    tray_slots: Vec<usize>,
    foreground: HWND,
    dpi_hint: f32,
    hovered: Option<Hit>,
    tracking_mouse: bool,
    tooltip_text: Option<String>,
    theme: crate::theme::Theme,
    /// Last rectangle handed to `ABM_SETPOS`; avoids desktop repaint storms.
    applied_rect: Option<RECT>,
    hover_started: Option<(usize, u64)>,
    dragging: Option<usize>,
    /// Where the press that may become a drag started, in DIP.
    drag_origin: Option<(f32, f32)>,
    /// Tray icon being dragged (index and where the press started).
    tray_drag: Option<(usize, f32, f32)>,
    drag_target: Option<usize>,
    focused: Option<usize>,
    autohide: bool,
    hidden: bool,
    /// True while the bar is hidden because a fullscreen app is running.
    fullscreen_hidden: bool,
    /// Start-menu store also holds the taskbar pins, so one file is enough.
    pins: std::rc::Rc<std::cell::RefCell<crate::pins::Pins>>,
    /// Revision of the pin store the cached copy came from.
    pins_revision: u64,
}

impl Taskbar {
    unsafe fn new(hwnd: HWND, config: Config, monitor: HMONITOR) -> windows::core::Result<Self> {
        let (d2d, dwrite) = crate::gfx::factories()?;
        let theme = crate::theme::Theme::effective();
        crate::trace::line(&format!(
            "theme: dark={} accent=#{:02X}{:02X}{:02X} hc={}",
            theme.dark,
            (theme.accent.r * 255.0).round() as u8,
            (theme.accent.g * 255.0).round() as u8,
            (theme.accent.b * 255.0).round() as u8,
            theme.high_contrast
        ));
        let clock_format = text_format(&dwrite, 12.0, DWRITE_TEXT_ALIGNMENT_TRAILING)?;
        let date_format = text_format(&dwrite, 10.5, DWRITE_TEXT_ALIGNMENT_TRAILING)?;
        let task_format = text_format(&dwrite, 12.0, DWRITE_TEXT_ALIGNMENT_LEADING)?;
        let glyph_format = glyph_text_format(&dwrite, 13.0)?;
        let badge_format = text_format(&dwrite, 10.0, DWRITE_TEXT_ALIGNMENT_CENTER)?;

        Ok(Self {
            hwnd,
            monitor,
            is_primary: monitor == primary_monitor(),
            config,
            d2d,
            target: None,
            gdi: None,
            background: None,
            border: None,
            text: None,
            muted: None,
            hover: None,
            active: None,
            accent: None,
            clock_format,
            date_format,
            last_date: String::new(),
            task_format,
            glyph_format,
            badge_format,
            theme_badge_text: None,
            callback_message: RegisterWindowMessageW(w!("RustShellTaskbarAppBar")),
            appbar_registered: false,
            timer: 0,
            last_clock: String::new(),
            groups: Vec::new(),
            start_rect: D2D_RECT_F::default(),
            search_rect: D2D_RECT_F::default(),
            show_desktop_rect: D2D_RECT_F::default(),
            clock_rect: D2D_RECT_F::default(),
            tray_rect: D2D_RECT_F::default(),
            overflow_rect: D2D_RECT_F::default(),
            notify_rect: D2D_RECT_F::default(),
            quicksettings_rect: D2D_RECT_F::default(),
            taskview_rect: D2D_RECT_F::default(),
            language_rect: D2D_RECT_F::default(),
            language_label: String::new(),
            visible_tray: 0,
            tray_slots: Vec::new(),
            foreground: HWND::default(),
            dpi_hint: 0.0,
            hovered: None,
            tracking_mouse: false,
            tooltip_text: None,
            theme,
            applied_rect: None,
            hover_started: None,
            dragging: None,
            drag_origin: None,
            tray_drag: None,
            drag_target: None,
            focused: None,
            autohide: config.auto_hide,
            hidden: false,
            fullscreen_hidden: false,
            pins: std::rc::Rc::new(std::cell::RefCell::new(crate::pins::Pins::load())),
            pins_revision: crate::pins::revision(),
        })
    }

    unsafe fn attach(&mut self) {
        self.last_clock = current_clock();
        self.last_date = current_date();
        BARS.with(|bars| {
            let mut bars = bars.borrow_mut();
            if bars.is_empty() {
                install_hooks();
            }
            bars.push((self.hwnd.0 as isize, self.monitor.0 as isize));
        });
        self.position();
        self.refresh_windows();
        // Dropping a file on a button is how Explorer launches an app with
        // that file, so the bar registers as a drop target from the start.
        DragAcceptFiles(self.hwnd, true);
        self.timer = SetTimer(Some(self.hwnd), TIMER_ID, 1000, None);
        if self.autohide {
            let _ = SetTimer(Some(self.hwnd), AUTOHIDE_TIMER, 120, None);
        }
        let _ = InvalidateRect(Some(self.hwnd), None, false);
    }

    unsafe fn register_appbar(&mut self) {
        if !self.config.reserve_space {
            return;
        }
        let mut data = APPBARDATA {
            cbSize: size_of::<APPBARDATA>() as u32,
            hWnd: self.hwnd,
            uCallbackMessage: self.callback_message,
            ..Default::default()
        };
        self.appbar_registered = SHAppBarMessage(ABM_NEW, &mut data) != 0;
        crate::trace::line(&format!(
            "appbar: ABM_NEW hwnd={:?} registered={}",
            self.hwnd.0, self.appbar_registered
        ));
    }

    unsafe fn unregister_appbar(&mut self) {
        if !self.appbar_registered {
            return;
        }
        let mut data = APPBARDATA {
            cbSize: size_of::<APPBARDATA>() as u32,
            hWnd: self.hwnd,
            ..Default::default()
        };
        SHAppBarMessage(ABM_REMOVE, &mut data);
        self.appbar_registered = false;
        self.applied_rect = None;
    }

    unsafe fn position(&mut self) {
        let Some(_guard) = PositionGuard::enter() else {
            return;
        };
        // Explorer ignores ABM_SETPOS issued while the window is still hidden,
        // so the registration happens on the first visible positioning pass.
        if self.config.reserve_space
            && !self.appbar_registered
            && IsWindowVisible(self.hwnd).as_bool()
        {
            self.register_appbar();
        }
        // The window may still be on the primary monitor right after creation,
        // so the bar height must come from the monitor it belongs to, not from
        // GetDpiForWindow. The hint is refreshed from WM_DPICHANGED and from
        // the window DPI once it sits on the right monitor.
        let dpi = if self.dpi_hint >= 96.0 {
            self.dpi_hint
        } else {
            monitor_dpi(self.monitor)
        };
        // TaskbarSi from the registry sets the height; an explicit --height=
        // flag wins over it.
        let height_dips = if self.config.height_from_flag {
            self.config.height_dips
        } else {
            crate::settings::current().bar_height()
        };
        let height = (height_dips * dpi / 96.0).round().max(24.0) as i32;

        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !GetMonitorInfoW(self.monitor, &mut info).as_bool() {
            return;
        }

        // The work area already excludes every registered appbar, this one
        // included. Add our own strip back so repeated calls stay idempotent.
        // In replace mode there is no appbar of ours: the strip Explorer still
        // reserves below the work area is exactly where our bar belongs.
        let mut base = if self.config.replace_native {
            info.rcMonitor
        } else {
            info.rcWork
        };
        let mut current = RECT::default();
        let current_rect_known = GetWindowRect(self.hwnd, &mut current).is_ok();
        if current_rect_known && !self.config.replace_native {
            let current_height = current.bottom - current.top;
            let current_width = current.right - current.left;
            match self.config.edge {
                ABE_TOP => {
                    if current_height > 0 && current.bottom == info.rcWork.top {
                        base.top = (info.rcWork.top - current_height).max(info.rcMonitor.top);
                    }
                }
                ABE_LEFT => {
                    if current_width > 0 && current.right == info.rcWork.left {
                        base.left = (info.rcWork.left - current_width).max(info.rcMonitor.left);
                    }
                }
                ABE_RIGHT => {
                    if current_width > 0 && current.left == info.rcWork.right {
                        base.right = (info.rcWork.right + current_width).min(info.rcMonitor.right);
                    }
                }
                _ => {
                    if current_height > 0 && current.top == info.rcWork.bottom {
                        base.bottom =
                            (info.rcWork.bottom + current_height).min(info.rcMonitor.bottom);
                    }
                }
            }
        }

        let mut rect = base;
        match self.config.edge {
            ABE_TOP => rect.bottom = rect.top + height,
            ABE_LEFT => rect.right = rect.left + height,
            ABE_RIGHT => rect.left = rect.right - height,
            _ => rect.top = rect.bottom - height,
        }

        // ABM_SETPOS makes Explorer re-layout every appbar and forces the
        // desktop to resize and repaint. Skip it when nothing changed: a
        // repaint storm is what turns a broken wallpaper into a black desktop.
        if self.appbar_registered && self.applied_rect != Some(rect) {
            let mut data = APPBARDATA {
                cbSize: size_of::<APPBARDATA>() as u32,
                hWnd: self.hwnd,
                uCallbackMessage: self.callback_message,
                uEdge: self.config.edge,
                rc: rect,
                ..Default::default()
            };
            SHAppBarMessage(ABM_SETPOS, &mut data);
            rect = data.rc;
            self.applied_rect = Some(rect);
            crate::trace::line(&format!(
                "appbar: ABM_SETPOS -> ({},{})-({},{})",
                rect.left, rect.top, rect.right, rect.bottom
            ));
        }

        if !current_rect_known || current != rect {
            let _ = SetWindowPos(
                self.hwnd,
                Some(HWND_TOPMOST),
                rect.left,
                rect.top,
                rect.right - rect.left,
                rect.bottom - rect.top,
                SWP_NOACTIVATE,
            );
        }

        if let Some(target) = &self.target {
            target.SetDpi(dpi, dpi);
        }
        if MonitorFromWindow(self.hwnd, MONITOR_DEFAULTTONEAREST).0 == self.monitor.0 {
            self.dpi_hint = GetDpiForWindow(self.hwnd).max(96) as f32;
        }
        crate::trace::line(&format!(
            "position hwnd={:?} mon={:?} dpi={dpi} hint={} height={height} \
             window_dpi={} monRect=({},{})-({},{}) work=({},{})-({},{}) final=({},{})-({},{})",
            self.hwnd.0,
            self.monitor.0,
            self.dpi_hint,
            GetDpiForWindow(self.hwnd),
            info.rcMonitor.left,
            info.rcMonitor.top,
            info.rcMonitor.right,
            info.rcMonitor.bottom,
            info.rcWork.left,
            info.rcWork.top,
            info.rcWork.right,
            info.rcWork.bottom,
            rect.left,
            rect.top,
            rect.right,
            rect.bottom
        ));
        let _ = InvalidateRect(Some(self.hwnd), None, false);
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
                self.background = Some(target.CreateSolidColorBrush(&self.theme.background, None)?);
                self.border = Some(target.CreateSolidColorBrush(&self.theme.border, None)?);
                self.text = Some(target.CreateSolidColorBrush(&self.theme.text, None)?);
                self.muted = Some(target.CreateSolidColorBrush(&self.theme.muted, None)?);
                self.hover = Some(target.CreateSolidColorBrush(&self.theme.hover, None)?);
                self.active = Some(target.CreateSolidColorBrush(&self.theme.active, None)?);
                self.accent = Some(target.CreateSolidColorBrush(&self.theme.accent, None)?);
                self.theme_badge_text =
                    Some(target.CreateSolidColorBrush(&self.theme.on_accent, None)?);
                self.gdi = target.cast::<ID2D1GdiInteropRenderTarget>().ok();
                self.target = Some(target);
                crate::trace::line(&format!(
                    "taskbar: render target created {width}x{height} at {dpi:.0} dpi"
                ));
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
                crate::trace::line("taskbar: render target lost on resize, rebuilding");
                self.reset_target();
            }
            return Err(error);
        }

        Ok(())
    }

    /// Drops the Direct2D target so the next paint builds a new one, brushes
    /// included. A hwnd render target never recovers from a lost device on its
    /// own, which is what used to leave the bar black after sleep or a display
    /// mode change.
    fn reset_target(&mut self) {
        self.target = None;
        self.gdi = None;
    }

    /// Ends the Direct2D frame for this paint; the target is dropped when the
    /// device was lost so `paint` can schedule a rebuild right away.
    fn finish_frame(&mut self, target: &ID2D1HwndRenderTarget) {
        unsafe {
            if crate::gfx::end_frame(target) {
                crate::trace::line("taskbar: display device lost, rebuilding target");
                self.reset_target();
            }
        }
    }

    unsafe fn refresh_windows(&mut self) -> bool {
        // Windows 11 shows the same buttons on every bar by default
        // (MMTaskbarMode = 0); a window on monitor B is a button on both bars.
        let mut context = EnumContext {
            taskbar: self.hwnd,
            monitor: self.monitor,
            all_monitors: self.config.buttons_scope == 0
                || (self.config.buttons_scope == 1 && self.is_primary),
            process_id: std::process::id(),
            items: Vec::new(),
        };
        let _ = EnumWindows(
            Some(enum_window),
            LPARAM(&mut context as *mut EnumContext as isize),
        );

        let foreground = GetForegroundWindow();
        let mut changed = false;
        // The Start menu writes the same store; pick up its changes here.
        let revision = crate::pins::revision();
        if revision != self.pins_revision {
            self.pins_revision = revision;
            self.pins = std::rc::Rc::new(std::cell::RefCell::new(crate::pins::Pins::load()));
            changed = true;
        }
        let mut pending = context.items;
        let mut next: Vec<TaskGroup> = Vec::new();

        // Keep group and window order stable; new entries go to the end.
        for group in &self.groups {
            let mut windows = Vec::new();
            for existing in &group.windows {
                if let Some(position) = pending.iter().position(|(hwnd, _)| *hwnd == existing.hwnd)
                {
                    let (hwnd, title) = pending.remove(position);
                    if title != existing.title {
                        changed = true;
                    }
                    windows.push(GroupWindow::new(hwnd, title, existing.icon));
                } else {
                    changed = true;
                }
            }
            if windows.is_empty() && !group.pinned {
                changed = true;
                continue;
            }
            let mut last_active = group.last_active;
            if !windows.is_empty() && !windows.iter().any(|window| window.hwnd == last_active) {
                last_active = windows[0].hwnd;
                changed = true;
            }
            next.push(TaskGroup {
                key: group.key.clone(),
                windows,
                last_active,
                rect: group.rect,
                pinned: group.pinned,
                launch: group.launch.clone(),
                pinned_icon: group.pinned_icon,
            });
        }

        for (hwnd, title) in pending {
            let key = process_key(hwnd);
            changed = true;
            let window = GroupWindow::new(hwnd, title, crate::icons::for_window(hwnd, &key));
            if let Some(group) = next.iter_mut().find(|group| group.key == key) {
                group.windows.push(window);
            } else {
                let pinned = self.pins.borrow().is_taskbar_pinned(&key);
                let pinned_icon = pinned.then(|| crate::icons::for_file(&key)).flatten();
                next.push(TaskGroup {
                    key: key.clone(),
                    windows: vec![window],
                    last_active: hwnd,
                    rect: D2D_RECT_F::default(),
                    pinned,
                    launch: Some(key),
                    pinned_icon,
                });
            }
        }

        // Pinned apps stay on the bar even without windows, and they define the
        // order: pinned first (as saved), then running apps by first appearance.
        // Empty pinned groups are rebuilt below so that a window that appeared
        // since the last refresh wins over its placeholder.
        let pins = self.pins.borrow();
        next.retain(|group| !(group.pinned && group.windows.is_empty()));
        for entry in &pins.taskbar {
            let key = entry.path.to_lowercase();
            let existing = next
                .iter_mut()
                .find(|group| crate::pins::same_app(&group.key, &entry.path));
            match existing {
                Some(group) => {
                    group.pinned = true;
                    group.launch.get_or_insert(entry.path.clone());
                }
                None => {
                    let icon = crate::icons::for_pinned(&key);
                    changed = true;
                    next.push(TaskGroup {
                        key,
                        windows: Vec::new(),
                        last_active: HWND::default(),
                        rect: D2D_RECT_F::default(),
                        pinned: true,
                        launch: Some(entry.path.clone()),
                        pinned_icon: icon,
                    });
                }
            }
        }

        // Drop pins removed while we were running, then sort pinned groups to the
        // saved order at the front of the list.
        let pin_order: Vec<String> = pins.taskbar.iter().map(|e| e.path.clone()).collect();
        drop(pins);
        let pin_slot = |key: &str| {
            pin_order
                .iter()
                .position(|path| crate::pins::same_app(key, path))
        };
        next.retain(|group| !group.pinned || pin_slot(&group.key).is_some());
        next.sort_by_key(|group| pin_slot(&group.key).unwrap_or(usize::MAX));

        for group in &mut next {
            if group.contains(foreground) && group.last_active != foreground {
                group.last_active = foreground;
                changed = true;
            }
            let index = group.display_index(foreground);
            if group.windows.is_empty() {
                // Pinned only: fetch the executable icon once.
                if group.pinned_icon.is_none() {
                    group.pinned_icon = crate::icons::for_pinned(&group.key);
                    changed |= group.pinned_icon.is_some();
                }
                continue;
            }
            if group.windows[index].icon.is_none() {
                group.windows[index].icon =
                    crate::icons::for_window(group.windows[index].hwnd, &group.key);
                changed |= group.windows[index].icon.is_some();
            }
        }

        // Warm the jump list cache in the background so opening the context
        // menu never waits for Recent-folder scanning.
        for group in &next {
            if let Some(exe) = crate::jumplist::exe_name(&group.key)
                && crate::jumplist::needs_prefetch(&exe)
            {
                crate::jumplist::prefetch(&exe);
            }
        }

        if next.len() != self.groups.len() {
            changed = true;
        }
        self.groups = next;
        if self.foreground != foreground {
            self.foreground = foreground;
            changed = true;
        }
        if let Some(Hit::Group(index)) = self.hovered {
            if index >= self.groups.len() {
                self.hovered = None;
            }
        }
        if let Some(Hit::Tray(index)) = self.hovered {
            if index >= crate::tray::count() {
                self.hovered = None;
            }
        }
        if self.hovered == Some(Hit::TrayOverflow) && !self.has_tray_overflow() {
            self.hovered = None;
        }

        changed
    }

    /// True when the chevron has something to show: hidden icons or icons that
    /// did not fit inline.
    fn has_tray_overflow(&self) -> bool {
        // With "ukryte ikony" disabled Explorer drops the chevron and shows
        // every icon inline.
        if !crate::settings::current().auto_tray {
            return false;
        }
        crate::tray::hidden_count() > 0 || crate::tray::visible_count() > MAX_TRAY_VISIBLE
    }

    /// Windows keeps the tray, the chevron and the network/volume cluster on
    /// the primary bar only; `tray_all_displays` opts out of that.
    fn system_tray_shown(&self) -> bool {
        self.is_primary
            || self.config.tray_all_displays
            || crate::settings::current().tray_all_displays
    }

    /// Inline tray slots: all visible icons when the chevron is disabled.
    fn inline_limit(&self) -> usize {
        if crate::settings::current().auto_tray {
            MAX_TRAY_VISIBLE
        } else {
            usize::MAX
        }
    }

    fn layout(&mut self, size: D2D_SIZE_F) {
        let top = 4.0;
        let bottom = (size.height - 4.0).max(top);
        self.start_rect = D2D_RECT_F {
            left: 0.0,
            top,
            right: START_WIDTH,
            bottom,
        };

        // Right side, from the screen edge inwards, matches Windows 11:
        // [clock][bell?][battery][volume][wifi][chevron][tray icons].
        self.show_desktop_rect = D2D_RECT_F {
            left: size.width - crate::tokens::RIGHT_MARGIN,
            top,
            right: size.width,
            bottom,
        };
        let clock_right = self.show_desktop_rect.left;
        let clock_left = (clock_right - CLOCK_AREA).max(self.start_rect.right);
        self.clock_rect = D2D_RECT_F {
            left: clock_left,
            top,
            right: clock_right,
            bottom,
        };
        // Windows shows the bell only while there are unread notifications,
        // and only where the notification area lives at all.
        let system_tray = self.system_tray_shown();
        let bell_width = if system_tray && crate::notify::unread() > 0 {
            BELL_WIDTH
        } else {
            0.0
        };
        self.notify_rect = if system_tray {
            D2D_RECT_F {
                left: clock_left - bell_width,
                top,
                right: clock_left,
                bottom,
            }
        } else {
            empty_rect()
        };
        let system_right = if system_tray {
            self.notify_rect.left
        } else {
            clock_left
        };
        self.quicksettings_rect = if system_tray {
            D2D_RECT_F {
                left: (system_right - SYSTEM_TRAY_WIDTH).max(self.start_rect.right),
                top,
                right: system_right,
                bottom,
            }
        } else {
            empty_rect()
        };

        self.tray_slots = if system_tray {
            crate::tray::visible_indices(self.inline_limit())
        } else {
            Vec::new()
        };
        self.visible_tray = self.tray_slots.len();
        let overflow = system_tray && self.has_tray_overflow();
        let mut tray_width = self.visible_tray as f32 * TRAY_SLOT;
        if overflow {
            tray_width += TRAY_OVERFLOW_SLOT;
        }
        tray_width =
            tray_width.min((self.quicksettings_rect.left - self.start_rect.right).max(0.0));
        self.tray_rect = D2D_RECT_F {
            left: self.quicksettings_rect.left - tray_width,
            top,
            right: self.quicksettings_rect.left,
            bottom,
        };
        self.overflow_rect = if overflow {
            D2D_RECT_F {
                left: self.tray_rect.left,
                top,
                right: self.tray_rect.left + TRAY_OVERFLOW_SLOT,
                bottom,
            }
        } else {
            D2D_RECT_F {
                left: 0.0,
                top: 0.0,
                right: 0.0,
                bottom: 0.0,
            }
        };
        self.taskview_rect = D2D_RECT_F {
            left: (self.start_rect.right + BUTTON_GAP).min(self.quicksettings_rect.left),
            top,
            right: (self.start_rect.right + BUTTON_GAP + TASKVIEW_SLOT)
                .min(self.quicksettings_rect.left),
            bottom,
        };
        // The input language chip sits immediately left of the tray icons, the
        // same place Explorer puts it.
        self.language_label = crate::input::label();
        let chip_left = self.tray_rect.left - LANGUAGE_WIDTH;
        let show_language = system_tray
            && crate::input::count() > 1
            && !self.language_label.is_empty()
            && chip_left - self.start_rect.right > LANGUAGE_WIDTH;
        self.language_rect = if show_language {
            D2D_RECT_F {
                left: chip_left,
                top,
                right: chip_left + LANGUAGE_WIDTH,
                bottom,
            }
        } else {
            empty_rect()
        };

        let available_left = BUTTON_GAP;
        let available_right =
            (self.quicksettings_rect.left - BUTTON_GAP).max(self.start_rect.right);

        // Windows 11 centres the whole cluster (Start, Task View, app buttons)
        // unless TaskbarAl asks for left alignment.
        let apps_width = self.groups.len() as f32 * BUTTON_WIDTH
            + self.groups.len().saturating_sub(1) as f32 * BUTTON_GAP;
        let cluster_width =
            START_WIDTH + SEARCH_SLOT + TASKVIEW_SLOT + apps_width + BUTTON_GAP * 2.0;
        let free = (available_right - available_left).max(0.0);
        let mut x = if crate::settings::current().centered && free > cluster_width {
            available_left + (free - cluster_width) * 0.5
        } else {
            available_left
        };

        self.start_rect = D2D_RECT_F {
            left: x,
            top: 0.0,
            right: x + START_WIDTH,
            bottom: size.height,
        };
        x = self.start_rect.right;
        self.search_rect = D2D_RECT_F {
            left: x,
            top: 0.0,
            right: (x + SEARCH_SLOT).min(available_right),
            bottom: size.height,
        };
        x = self.search_rect.right;
        self.taskview_rect = D2D_RECT_F {
            left: x,
            top: 0.0,
            right: (x + TASKVIEW_SLOT).min(available_right),
            bottom: size.height,
        };
        x = self.taskview_rect.right + BUTTON_GAP;

        for group in &mut self.groups {
            let right = (x + BUTTON_WIDTH).min(available_right);
            group.rect = if right - x >= 24.0 {
                D2D_RECT_F {
                    left: x,
                    top: 0.0,
                    right,
                    bottom: size.height,
                }
            } else {
                D2D_RECT_F {
                    left: x,
                    top: 0.0,
                    right: x,
                    bottom: 0.0,
                }
            };
            x = right + BUTTON_GAP;
        }
    }

    unsafe fn paint(&mut self) {
        let mut paint = PAINTSTRUCT::default();
        let _ = BeginPaint(self.hwnd, &mut paint);
        let retry = match self.ensure_target() {
            Ok(()) => {
                self.draw();
                // `draw` drops the target when the device was lost; paint again
                // at once so the bar rebuilds it instead of staying black.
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
        target.Clear(Some(&self.theme.background));

        let size = target.GetSize();
        self.layout(size);

        if let Some(border) = &self.border {
            let line = D2D_RECT_F {
                left: 0.0,
                top: 0.0,
                right: size.width,
                bottom: 1.0,
            };
            target.FillRectangle(&line, border);
        }

        self.draw_start(&target, size.height);

        for (index, group) in self.groups.iter().enumerate() {
            if group.rect.right <= group.rect.left {
                continue;
            }
            let active = group.contains(self.foreground);
            let hovered = self.hovered == Some(Hit::Group(index));
            self.fill_button(&target, group.rect, active, hovered);

            // icon-only button: the running indicator lives under the icon
            let indicator = if active {
                crate::tokens::INDICATOR_ACTIVE_WIDTH
            } else {
                crate::tokens::INDICATOR_IDLE_WIDTH
            };
            let brush = if active {
                self.accent.as_ref()
            } else {
                self.muted.as_ref()
            };
            if group.windows.is_empty() {
                continue;
            }
            if let Some(brush) = brush {
                let center = (group.rect.left + group.rect.right) * 0.5;
                let baseline = size.height - crate::tokens::INDICATOR_BOTTOM;
                let rounded = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: center - indicator * 0.5,
                        top: baseline - crate::tokens::INDICATOR_HEIGHT,
                        right: center + indicator * 0.5,
                        bottom: baseline,
                    },
                    radiusX: 1.5,
                    radiusY: 1.5,
                };
                target.FillRoundedRectangle(&rounded, brush);
            }

            // Progress and badge, the two ITaskbarList3 visuals applications
            // expect to see on the button.
            let handles: Vec<HWND> = group.windows.iter().map(|window| window.hwnd).collect();
            if let Some(progress) = crate::progress::for_windows(&handles) {
                self.draw_progress(&target, group.rect, &progress);
            }
        }

        // Icons are composited with GDI, so they have to go down before the
        // Direct2D overlay pass, otherwise a badge or a progress bar would be
        // painted over by the icon bitmap.
        self.draw_icons();
        self.draw_tray_highlight(&target);
        self.draw_notify_button(&target);
        self.draw_glyph_button(
            &target,
            self.search_rect,
            GLYPH_SEARCH,
            self.hovered == Some(Hit::Search) || crate::launcher::is_open(),
        );
        if self.hovered == Some(Hit::ShowDesktop) {
            if let Some(brush) = &self.hover {
                let strip = D2D_RECT_F {
                    left: self.show_desktop_rect.left + 1.0,
                    top: self.show_desktop_rect.top + 6.0,
                    right: self.show_desktop_rect.right - 1.0,
                    bottom: self.show_desktop_rect.bottom - 6.0,
                };
                let rounded = D2D1_ROUNDED_RECT {
                    rect: strip,
                    radiusX: 2.0,
                    radiusY: 2.0,
                };
                target.FillRoundedRectangle(&rounded, brush);
            }
        }
        self.draw_system_tray(&target);
        self.draw_language(&target);
        if crate::settings::current().show_task_view {
            self.draw_glyph_button(
                &target,
                self.taskview_rect,
                GLYPH_TASKVIEW,
                self.hovered == Some(Hit::TaskView) || crate::taskview::is_open(),
            );
        }
        self.draw_icons();
        self.draw_focus(&target);

        if let Some(muted) = &self.muted {
            if crate::settings::current().hide_clock {
                self.finish_frame(&target);
                return;
            }
            if self.hovered == Some(Hit::Clock) || crate::notify::is_open() {
                if let Some(brush) = &self.hover {
                    let rounded = D2D1_ROUNDED_RECT {
                        rect: self.clock_rect,
                        radiusX: 6.0,
                        radiusY: 6.0,
                    };
                    target.FillRoundedRectangle(&rounded, brush);
                }
            }
            let clock: Vec<u16> = self.last_clock.encode_utf16().collect();
            target.DrawText(
                &clock,
                &self.clock_format,
                &D2D_RECT_F {
                    left: self.clock_rect.left,
                    top: 2.0,
                    right: self.clock_rect.right,
                    bottom: size.height * 0.5 + 2.0,
                },
                muted,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
                DWRITE_MEASURING_MODE_NATURAL,
            );
            let date: Vec<u16> = self.last_date.encode_utf16().collect();
            target.DrawText(
                &date,
                &self.date_format,
                &D2D_RECT_F {
                    left: self.clock_rect.left,
                    top: size.height * 0.5 + 2.0,
                    right: self.clock_rect.right,
                    bottom: size.height - 1.0,
                },
                muted,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }

        self.finish_frame(&target);
    }

    unsafe fn fill_button(
        &self,
        target: &ID2D1HwndRenderTarget,
        rect: D2D_RECT_F,
        active: bool,
        hovered: bool,
    ) {
        let brush = if active {
            self.active.as_ref()
        } else if hovered {
            self.hover.as_ref()
        } else {
            None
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

    unsafe fn draw_start(&self, target: &ID2D1HwndRenderTarget, height: f32) {
        let highlighted = self.hovered == Some(Hit::Start) || crate::launcher::is_open();
        if highlighted {
            if let Some(brush) = &self.hover {
                let rounded = D2D1_ROUNDED_RECT {
                    rect: self.start_rect,
                    radiusX: 6.0,
                    radiusY: 6.0,
                };
                target.FillRoundedRectangle(&rounded, brush);
            }
        }

        if let Some(brush) = &self.accent {
            let square = 7.0;
            let gap = 2.0;
            let center_x = (self.start_rect.left + self.start_rect.right) * 0.5;
            let center_y = height * 0.5;
            let origin_x = center_x - square - gap * 0.5;
            let origin_y = center_y - square - gap * 0.5;
            for (dx, dy) in [
                (0.0f32, 0.0f32),
                (square + gap, 0.0),
                (0.0, square + gap),
                (square + gap, square + gap),
            ] {
                let rect = D2D_RECT_F {
                    left: origin_x + dx,
                    top: origin_y + dy,
                    right: origin_x + dx + square,
                    bottom: origin_y + dy + square,
                };
                target.FillRectangle(&rect, brush);
            }
        }
    }

    #[allow(dead_code)] // used by the window previews (T4)
    unsafe fn draw_group_text(
        &self,
        target: &ID2D1HwndRenderTarget,
        rect: D2D_RECT_F,
        window: &GroupWindow,
        right: f32,
        active: bool,
        height: f32,
    ) {
        let brush = if active {
            self.text.as_ref()
        } else {
            self.muted.as_ref()
        };
        let Some(brush) = brush else {
            return;
        };
        let layout = D2D_RECT_F {
            left: rect.left + 36.0,
            top: 0.0,
            right,
            bottom: height,
        };
        if layout.right <= layout.left {
            return;
        }
        let clip = D2D_RECT_F {
            left: rect.left + 4.0,
            top: rect.top,
            right,
            bottom: rect.bottom,
        };
        target.PushAxisAlignedClip(&clip, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        target.DrawText(
            &window.title_wide,
            &self.task_format,
            &layout,
            brush,
            D2D1_DRAW_TEXT_OPTIONS_NONE,
            DWRITE_MEASURING_MODE_NATURAL,
        );
        target.PopAxisAlignedClip();
    }

    unsafe fn draw_icons(&self) {
        let Some(gdi) = &self.gdi else {
            return;
        };
        let dpi = GetDpiForWindow(self.hwnd).max(96) as f32;
        let scale = dpi / 96.0;
        let Ok(hdc) = gdi.GetDC(D2D1_DC_INITIALIZE_MODE_COPY) else {
            return;
        };

        for group in &self.groups {
            if group.rect.right <= group.rect.left {
                continue;
            }
            let icon = if group.windows.is_empty() {
                group.pinned_icon
            } else {
                group.windows[group.display_index(self.foreground)].icon
            };
            let Some(icon) = icon else {
                continue;
            };
            let pixels = (ICON_SIZE * scale).round().max(1.0) as i32;
            let center_x = (group.rect.left + group.rect.right) * 0.5;
            let x = ((center_x - ICON_SIZE * 0.5) * scale).round() as i32;
            let center_y = (group.rect.top + group.rect.bottom) * 0.5 - 2.0;
            let y = ((center_y - ICON_SIZE * 0.5) * scale).round() as i32;
            let _ = DrawIconEx(hdc, x, y, icon, pixels, pixels, 0, None, DI_NORMAL);
        }

        let icons_left = self.tray_icon_left();
        for (slot, index) in self.tray_slots.iter().enumerate() {
            let Some(icon) = crate::tray::icon_at(*index) else {
                continue;
            };
            let pixels = (TRAY_ICON * scale).round().max(1.0) as i32;
            let slot_left = icons_left + slot as f32 * TRAY_SLOT;
            let x = ((slot_left + (TRAY_SLOT - TRAY_ICON) * 0.5) * scale).round() as i32;
            let center_y = (self.tray_rect.top + self.tray_rect.bottom) * 0.5;
            let y = ((center_y - TRAY_ICON * 0.5) * scale).round() as i32;
            let _ = DrawIconEx(hdc, x, y, icon, pixels, pixels, 0, None, DI_NORMAL);
        }

        let _ = gdi.ReleaseDC(None);
    }

    fn draw_glyph_button(
        &self,
        target: &ID2D1HwndRenderTarget,
        rect: D2D_RECT_F,
        glyph: &str,
        highlighted: bool,
    ) {
        if rect.right <= rect.left {
            return;
        }
        unsafe {
            if highlighted {
                if let Some(hover) = &self.hover {
                    let rounded = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: rect.left + 2.0,
                            top: rect.top + 4.0,
                            right: rect.right - 2.0,
                            bottom: rect.bottom - 4.0,
                        },
                        radiusX: 5.0,
                        radiusY: 5.0,
                    };
                    target.FillRoundedRectangle(&rounded, hover);
                }
            }
            let glyphs: Vec<u16> = glyph.encode_utf16().collect();
            let brush = if highlighted {
                self.text.as_ref()
            } else {
                self.muted.as_ref()
            };
            if let Some(brush) = brush {
                target.DrawText(
                    &glyphs,
                    &self.glyph_format,
                    &D2D_RECT_F {
                        left: rect.left,
                        top: rect.top + 4.0,
                        right: rect.right,
                        bottom: rect.bottom - 4.0,
                    },
                    brush,
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }
        }
    }

    fn draw_notify_button(&self, target: &ID2D1HwndRenderTarget) {
        if self.notify_rect.right <= self.notify_rect.left {
            return;
        }
        let hovered = self.hovered == Some(Hit::Notifications);
        let open = crate::notify::is_open();
        unsafe {
            if hovered || open {
                if let Some(hover) = &self.hover {
                    let rounded = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: self.notify_rect.left + 2.0,
                            top: self.notify_rect.top + 4.0,
                            right: self.notify_rect.right - 2.0,
                            bottom: self.notify_rect.bottom - 4.0,
                        },
                        radiusX: 5.0,
                        radiusY: 5.0,
                    };
                    target.FillRoundedRectangle(&rounded, hover);
                }
            }

            let glyph: Vec<u16> = GLYPH_BELL.encode_utf16().collect();
            let brush = if hovered || open {
                self.text.as_ref()
            } else {
                self.muted.as_ref()
            };
            if let Some(brush) = brush {
                target.DrawText(
                    &glyph,
                    &self.glyph_format,
                    &D2D_RECT_F {
                        left: self.notify_rect.left,
                        top: self.notify_rect.top + 4.0,
                        right: self.notify_rect.right,
                        bottom: self.notify_rect.bottom - 4.0,
                    },
                    brush,
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }

            if crate::notify::unread() > 0 {
                if let Some(accent) = &self.accent {
                    let dot = D2D_RECT_F {
                        left: self.notify_rect.right - 12.0,
                        top: self.notify_rect.top + 9.0,
                        right: self.notify_rect.right - 5.0,
                        bottom: self.notify_rect.top + 16.0,
                    };
                    let rounded = D2D1_ROUNDED_RECT {
                        rect: dot,
                        radiusX: 3.5,
                        radiusY: 3.5,
                    };
                    target.FillRoundedRectangle(&rounded, accent);
                }
            }
        }
    }

    /// Thin bar along the bottom of a button, plus the badge text over the
    /// Thin bar along the bottom of a button, plus the badge text over the
    fn draw_progress(
        &self,
        target: &ID2D1HwndRenderTarget,
        rect: D2D_RECT_F,
        progress: &crate::progress::Progress,
    ) {
        unsafe {
            let colour = match progress.state {
                3 => D2D1_COLOR_F {
                    r: 0.90,
                    g: 0.25,
                    b: 0.25,
                    a: 1.0,
                },
                2 => D2D1_COLOR_F {
                    r: 0.95,
                    g: 0.75,
                    b: 0.20,
                    a: 1.0,
                },
                _ => D2D1_COLOR_F {
                    r: 0.20,
                    g: 0.72,
                    b: 0.35,
                    a: 1.0,
                },
            };
            if let Ok(brush) = target.CreateSolidColorBrush(&colour, None) {
                let track = D2D_RECT_F {
                    left: rect.left + 3.0,
                    right: rect.right - 3.0,
                    top: rect.bottom - 5.0,
                    bottom: rect.bottom - 2.0,
                };
                let width = track.right - track.left;
                let filled = if progress.state == 4 {
                    // Indeterminate: a short block that slides, approximated by
                    // a fixed third so it still reads as "working".
                    width / 3.0
                } else {
                    width * progress.fraction()
                };
                if filled > 0.5 {
                    let bar = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            right: track.left + filled,
                            ..track
                        },
                        radiusX: 1.5,
                        radiusY: 1.5,
                    };
                    target.FillRoundedRectangle(&bar, &brush);
                }
            }
            let units: Vec<u16> = progress
                .badge
                .clone()
                .unwrap_or_default()
                .encode_utf16()
                .collect();
            if !units.is_empty() {
                let center_x = rect.right - 12.0;
                let center_y = rect.bottom - 20.0;
                if let Some(accent) = self.accent.as_ref() {
                    let mut dot = D2D1_ELLIPSE::default();
                    dot.point.x = center_x;
                    dot.point.y = center_y;
                    dot.radiusX = 8.0;
                    dot.radiusY = 8.0;
                    target.FillEllipse(&dot, accent);
                }
                if let Some(brush) = self.theme_badge_text.as_ref() {
                    target.DrawText(
                        &units,
                        &self.badge_format,
                        &D2D_RECT_F {
                            left: center_x - 9.0,
                            top: center_y - 8.0,
                            right: center_x + 9.0,
                            bottom: center_y + 8.0,
                        },
                        brush,
                        D2D1_DRAW_TEXT_OPTIONS_NONE,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
            }
        }
    }

    /// Network, volume and battery buttons: any of them opens Quick Settings,
    /// which is where Windows 11 puts Wi-Fi, Bluetooth and the sliders.
    fn draw_system_tray(&self, target: &ID2D1HwndRenderTarget) {
        if self.quicksettings_rect.right <= self.quicksettings_rect.left {
            return;
        }
        let hovered = self.hovered == Some(Hit::QuickSettings);
        let open = crate::quicksettings::is_open();
        unsafe {
            if (hovered || open)
                && let Some(hover) = &self.hover
            {
                let rounded = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: self.quicksettings_rect.left + 2.0,
                        top: self.quicksettings_rect.top + 4.0,
                        right: self.quicksettings_rect.right - 2.0,
                        bottom: self.quicksettings_rect.bottom - 4.0,
                    },
                    radiusX: 5.0,
                    radiusY: 5.0,
                };
                target.FillRoundedRectangle(&rounded, hover);
            }
            let brush = if hovered || open {
                self.text.as_ref()
            } else {
                self.muted.as_ref()
            };
            let Some(brush) = brush else {
                return;
            };
            let volume = if crate::audio::muted() {
                GLYPH_MUTE
            } else {
                GLYPH_VOLUME
            };
            let mut entries = vec![
                (GLYPH_WIFI, crate::tokens::TRAY_WIFI_WIDTH),
                (volume, crate::tokens::TRAY_VOLUME_WIDTH),
            ];
            if crate::audio::has_battery() {
                entries.push((GLYPH_BATTERY, crate::tokens::TRAY_BATTERY_WIDTH));
            }
            let mut left = self.quicksettings_rect.left;
            for (glyph, width) in entries {
                let rect = D2D_RECT_F {
                    left,
                    top: self.quicksettings_rect.top + 4.0,
                    right: left + width,
                    bottom: self.quicksettings_rect.bottom - 4.0,
                };
                let units: Vec<u16> = glyph.encode_utf16().collect();
                target.DrawText(
                    &units,
                    &self.glyph_format,
                    &rect,
                    brush,
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
                left += width;
            }
        }
    }

    /// Input language chip (`EN`, `PL`): a click switches to the next layout.
    fn draw_language(&self, target: &ID2D1HwndRenderTarget) {
        if self.language_rect.right <= self.language_rect.left || self.language_label.is_empty() {
            return;
        }
        let hovered = self.hovered == Some(Hit::Language);
        unsafe {
            if hovered && let Some(hover) = &self.hover {
                let rounded = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: self.language_rect.left + 2.0,
                        top: self.language_rect.top + 4.0,
                        right: self.language_rect.right - 2.0,
                        bottom: self.language_rect.bottom - 4.0,
                    },
                    radiusX: 5.0,
                    radiusY: 5.0,
                };
                target.FillRoundedRectangle(&rounded, hover);
            }
            let brush = if hovered {
                self.text.as_ref()
            } else {
                self.muted.as_ref()
            };
            let Some(brush) = brush else {
                return;
            };
            let units: Vec<u16> = self.language_label.encode_utf16().collect();
            target.DrawText(
                &units,
                &self.badge_format,
                &self.language_rect,
                brush,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
    }

    fn draw_tray_highlight(&self, target: &ID2D1HwndRenderTarget) {
        if self.overflow_rect.right > self.overflow_rect.left {
            if let Some(muted) = &self.muted {
                // Windows 11 draws a chevron here, not an ellipsis.
                let glyph: Vec<u16> = "\u{E70E}".encode_utf16().collect();
                let highlighted =
                    self.hovered == Some(Hit::TrayOverflow) || crate::overflow::is_open();
                if highlighted {
                    if let Some(hover) = &self.hover {
                        let rounded = D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: self.overflow_rect.left + 2.0,
                                top: self.overflow_rect.top + 4.0,
                                right: self.overflow_rect.right - 2.0,
                                bottom: self.overflow_rect.bottom - 4.0,
                            },
                            radiusX: 5.0,
                            radiusY: 5.0,
                        };
                        unsafe { target.FillRoundedRectangle(&rounded, hover) };
                    }
                }
                let brush = if highlighted {
                    self.text.as_ref().unwrap_or(muted)
                } else {
                    muted
                };
                unsafe {
                    target.DrawText(
                        &glyph,
                        &self.glyph_format,
                        &self.overflow_rect,
                        brush,
                        D2D1_DRAW_TEXT_OPTIONS_NONE,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
            }
        }

        let Some(Hit::Tray(index)) = self.hovered else {
            return;
        };
        let Some(hover) = &self.hover else {
            return;
        };
        let icons_left = self.tray_icon_left();
        let rounded = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: icons_left + index as f32 * TRAY_SLOT,
                top: self.tray_rect.top + 4.0,
                right: icons_left + (index + 1) as f32 * TRAY_SLOT,
                bottom: self.tray_rect.bottom - 4.0,
            },
            radiusX: 5.0,
            radiusY: 5.0,
        };
        unsafe { target.FillRoundedRectangle(&rounded, hover) };
    }

    fn update_tooltip(&mut self, hit: Option<Hit>) {
        let text = match hit {
            Some(Hit::Tray(index)) => crate::tray::tip_at(index),
            Some(Hit::Clock) => {
                let (year, month, day) = crate::calendar::today();
                Some(crate::calendar::long_date(year, month, day))
            }
            Some(Hit::TrayOverflow) => Some("Show hidden icons".to_string()),
            Some(Hit::QuickSettings) => Some("Network, volume and battery".to_string()),
            Some(Hit::Notifications) => Some("Notifications".to_string()),
            Some(Hit::TaskView) => Some("Task view".to_string()),
            Some(Hit::Language) => Some(format!("Input language: {}", self.language_label)),
            _ => None,
        };
        if text == self.tooltip_text {
            return;
        }
        self.tooltip_text = text.clone();
        unsafe {
            match text {
                Some(label) if !label.is_empty() => crate::tooltip::show_timed(&label),
                _ => crate::tooltip::hide(),
            }
        }
    }

    fn mouse_dips(&self, lparam: LPARAM) -> (f32, f32) {
        let packed = lparam.0 as usize;
        let x = (packed & 0xFFFF) as u16 as i16 as f32;
        let y = ((packed >> 16) & 0xFFFF) as u16 as i16 as f32;
        let scale = unsafe { GetDpiForWindow(self.hwnd).max(96) as f32 } / 96.0;
        (x / scale, y / scale)
    }

    fn hit_test(&self, x: f32, y: f32) -> Option<Hit> {
        if contains(self.start_rect, x, y) {
            return Some(Hit::Start);
        }
        if self.search_rect.right > self.search_rect.left && contains(self.search_rect, x, y) {
            return Some(Hit::Search);
        }
        if crate::settings::current().show_desktop
            && self.show_desktop_rect.right > self.show_desktop_rect.left
            && contains(self.show_desktop_rect, x, y)
        {
            return Some(Hit::ShowDesktop);
        }
        for (index, group) in self.groups.iter().enumerate() {
            if group.rect.right > group.rect.left && contains(group.rect, x, y) {
                return Some(Hit::Group(index));
            }
        }
        if !crate::settings::current().hide_clock
            && self.clock_rect.right > self.clock_rect.left
            && contains(self.clock_rect, x, y)
        {
            return Some(Hit::Clock);
        }
        if self.overflow_rect.right > self.overflow_rect.left && contains(self.overflow_rect, x, y)
        {
            return Some(Hit::TrayOverflow);
        }
        if self.notify_rect.right > self.notify_rect.left && contains(self.notify_rect, x, y) {
            return Some(Hit::Notifications);
        }
        if self.quicksettings_rect.right > self.quicksettings_rect.left
            && contains(self.quicksettings_rect, x, y)
        {
            return Some(Hit::QuickSettings);
        }
        if crate::settings::current().show_task_view
            && self.taskview_rect.right > self.taskview_rect.left
            && contains(self.taskview_rect, x, y)
        {
            return Some(Hit::TaskView);
        }
        if self.language_rect.right > self.language_rect.left && contains(self.language_rect, x, y)
        {
            return Some(Hit::Language);
        }
        if self.tray_rect.right > self.tray_rect.left && contains(self.tray_rect, x, y) {
            let slot = ((x - self.tray_icon_left()) / TRAY_SLOT) as usize;
            if let Some(index) = self.tray_slots.get(slot) {
                return Some(Hit::Tray(*index));
            }
        }
        None
    }

    fn tray_icon_left(&self) -> f32 {
        if self.overflow_rect.right > self.overflow_rect.left {
            self.tray_rect.left + TRAY_OVERFLOW_SLOT
        } else {
            self.tray_rect.left
        }
    }

    fn screen_rect(&self, rect: D2D_RECT_F) -> RECT {
        let mut window = RECT::default();
        let _ = unsafe { GetWindowRect(self.hwnd, &mut window) };
        let scale = unsafe { GetDpiForWindow(self.hwnd).max(96) as f32 } / 96.0;
        RECT {
            left: window.left + (rect.left * scale).round() as i32,
            top: window.top + (rect.top * scale).round() as i32,
            right: window.left + (rect.right * scale).round() as i32,
            bottom: window.top + (rect.bottom * scale).round() as i32,
        }
    }

    /// `WM_DROPFILES`: launching the app behind the button with the dropped
    /// files, which is what dropping a document on a taskbar button does.
    fn handle_drop(&mut self, hdrop: HDROP) {
        let mut point = POINT::default();
        let inside = unsafe { DragQueryPoint(hdrop, &mut point) }.as_bool();
        let count = unsafe { DragQueryFileW(hdrop, u32::MAX, None) };
        let mut files = Vec::new();
        for index in 0..count {
            let length = unsafe { DragQueryFileW(hdrop, index, None) };
            if length == 0 {
                continue;
            }
            let mut buffer = vec![0u16; length as usize + 1];
            let written = unsafe { DragQueryFileW(hdrop, index, Some(&mut buffer)) };
            if written > 0 {
                files.push(String::from_utf16_lossy(&buffer[..written as usize]));
            }
        }
        unsafe { DragFinish(hdrop) };
        if !inside || files.is_empty() {
            return;
        }
        let scale = unsafe { GetDpiForWindow(self.hwnd).max(96) as f32 } / 96.0;
        let (x, y) = (point.x as f32 / scale, point.y as f32 / scale);
        let Some(Hit::Group(index)) = self.hit_test(x, y) else {
            return;
        };
        let Some(group) = self.groups.get(index) else {
            return;
        };
        let Some(exe) = group.launch.clone().or_else(|| {
            group
                .key
                .to_lowercase()
                .ends_with(".exe")
                .then(|| group.key.clone())
        }) else {
            crate::trace::line("taskbar: drop on a group without an executable");
            return;
        };
        let parameters = files
            .iter()
            .map(|file| format!("\"{file}\""))
            .collect::<Vec<_>>()
            .join(" ");
        crate::trace::line(&format!(
            "taskbar: dropped {} file(s) on {exe}",
            files.len()
        ));
        open_detached(exe, Some(parameters), SW_SHOWNORMAL);
    }

    fn show_tray_menu(&mut self) {
        let count = crate::tray::count();
        if count == 0 {
            return;
        }

        // Overflow lists everything, including icons the app marked hidden.
        let mut items = Vec::new();
        let mut actions: Vec<usize> = Vec::new();
        for index in 0..count {
            let hidden = crate::tray::is_hidden(index);
            let label = crate::tray::tip_at(index)
                .filter(|tip| !tip.is_empty())
                .unwrap_or_else(|| format!("Icon {}", index + 1));
            let label = if hidden {
                format!("(hidden) {label}")
            } else {
                label
            };
            match crate::tray::icon_at(index) {
                Some(icon) => items.push(crate::menu::Item::with_icon(label, icon)),
                None => items.push(crate::menu::Item::new(label)),
            }
            actions.push(index);
        }

        let anchor = self.screen_rect(self.overflow_rect);
        let dpi = unsafe {
            crate::gfx::dpi_at(POINT {
                x: anchor.left,
                y: anchor.top,
            })
        }
        .max(96.0) as u32;
        let callback = Box::new(move |chosen: usize| unsafe {
            if let Some(index) = actions.get(chosen) {
                crate::tray::activate(*index, false);
            }
        });
        unsafe {
            crate::menu::show(anchor, dpi, items, callback);
        }
    }

    fn show_group_menu(&mut self, index: usize) {
        let started = std::time::Instant::now();
        let Some(group) = self.groups.get(index) else {
            return;
        };
        let anchor = self.screen_rect(group.rect);
        let dpi = unsafe {
            crate::gfx::dpi_at(POINT {
                x: anchor.left,
                y: anchor.top,
            })
        }
        .max(96.0) as u32;

        let mut items = Vec::new();
        let mut actions = Vec::new();
        let foreground = self.foreground;
        for window in group.windows.iter().take(12) {
            let mut label = truncate(&window.title, 46);
            if window.hwnd == foreground {
                label.push_str("  \u{2022}");
            }
            items.push(crate::menu::Item::new(label));
            actions.push(GroupAction::Activate(window.hwnd));
        }
        if group.windows.len() > 12 {
            items.push(crate::menu::Item::disabled(format!(
                "…and {} more",
                group.windows.len() - 12
            )));
            actions.push(GroupAction::None);
        }

        // Recent documents (the jump list "Recent" section).
        let mut recent_count = 0;
        if let Some(exe) = crate::jumplist::exe_name(&group.key) {
            for recent in crate::jumplist::cached_recent(&exe, 6) {
                let label = truncate(&recent.name, 44);
                items.push(crate::menu::Item::new(label).with_separator_first(recent_count == 0));
                actions.push(GroupAction::Open(recent.path));
                recent_count += 1;
            }
        }

        items.push(crate::menu::Item::new("Minimize all").with_separator());
        actions.push(GroupAction::MinimizeAll);
        items.push(crate::menu::Item::new("Restore all"));
        actions.push(GroupAction::RestoreAll);
        let close_label = if group.windows.len() > 1 {
            format!("Close all windows ({})", group.windows.len())
        } else {
            "Close window".to_string()
        };
        items.push(crate::menu::Item::new(close_label).with_separator());
        actions.push(GroupAction::CloseAll);

        let pin_key = group.key.clone();
        let pin_name = if crate::pins::is_own_executable(&pin_key) {
            "RustShell Files".to_string()
        } else {
            crate::names::app_name(&pin_key)
        };
        let pin_icon = group
            .windows
            .get(group.display_index(foreground))
            .and_then(|window| window.icon)
            .or(group.pinned_icon);
        let pinnable = pin_key.to_lowercase().ends_with(".exe");
        let pinned = self.pins.borrow().is_taskbar_pinned(&pin_key);
        let pin_label = if !pinnable {
            "Pin to taskbar (desktop apps only)"
        } else if pinned {
            "Unpin from taskbar"
        } else {
            "Pin to taskbar"
        };
        let pin_item = match pin_icon {
            Some(icon) => crate::menu::Item::with_icon(pin_label, icon),
            None => crate::menu::Item::new(pin_label),
        };
        if pinnable {
            items.push(pin_item);
            actions.push(GroupAction::TogglePin);
        } else {
            items.push(crate::menu::Item::disabled(pin_label));
            actions.push(GroupAction::None);
        }
        items.push(crate::menu::Item::new("End task").with_separator());
        actions.push(GroupAction::EndTask);

        let targets: Vec<HWND> = group.windows.iter().map(|window| window.hwnd).collect();
        let item_count = items.len();
        let shared = self.pins.clone();
        let callback = Box::new(move |chosen: usize| {
            if let Some(action) = actions.get(chosen) {
                if matches!(action, GroupAction::TogglePin) {
                    let mut store = shared.borrow_mut();
                    let pinned_now = if store.is_taskbar_pinned(&pin_key) {
                        store.unpin_taskbar(&pin_key);
                        false
                    } else {
                        store.pin_taskbar(&pin_name, &pin_key);
                        true
                    };
                    drop(store);
                    crate::trace::line(&format!("taskbar: pin {pin_key} = {pinned_now}"));
                    unsafe { refresh_bars() };
                    return;
                }
                unsafe { run_group_action(action.clone(), &targets) };
            }
        });
        unsafe {
            crate::menu::show(anchor, dpi, items, callback);
            crate::trace::line(&format!(
                "taskbar: group menu built in {} ms",
                started.elapsed().as_millis()
            ));
            crate::trace::line(&format!("taskbar: {} menu items", item_count));
        }
    }

    /// Minimises everything on this monitor, or restores what we minimised.
    fn toggle_show_desktop(&mut self) {
        unsafe { crate::peek::hide() };
        unsafe {
            let mut previously =
                MINIMIZED.with(|list| list.borrow_mut().drain(..).collect::<Vec<_>>());
            if !previously.is_empty() {
                for hwnd in previously.drain(..) {
                    let _ = show_window(hwnd, SW_RESTORE);
                }
                crate::trace::line("taskbar: show desktop -> restore");
                return;
            }

            let mut context = DesktopContext {
                monitor: self.monitor,
                process_id: std::process::id(),
                items: Vec::new(),
            };
            let _ = EnumWindows(
                Some(collect_desktop_window),
                LPARAM(&mut context as *mut DesktopContext as isize),
            );
            for hwnd in &context.items {
                if show_window(*hwnd, SW_MINIMIZE).as_bool() {
                    MINIMIZED.with(|list| list.borrow_mut().push(*hwnd));
                }
            }
            crate::trace::line(&format!(
                "taskbar: show desktop -> minimised {}",
                context.items.len()
            ));
        }
    }

    /// Win+X: the quick links Windows offers when the Start button is
    /// right-clicked.
    fn show_admin_menu(&mut self) {
        let mut bar = RECT::default();
        let _ = unsafe { GetWindowRect(self.hwnd, &mut bar) };
        let dpi = unsafe { GetDpiForWindow(self.hwnd).max(96) as u32 };
        let entries: Vec<(&str, &str)> = vec![
            ("System", "ms-settings:about"),
            ("Device Manager", "devmgmt.msc"),
            ("Network connections", "ncpa.cpl"),
            ("Disk Management", "diskmgmt.msc"),
            ("Computer Management", "compmgmt.msc"),
            ("Terminal", "wt.exe"),
            ("Task Manager", "taskmgr.exe"),
            ("Settings", "ms-settings:"),
            ("File Explorer", "explorer.exe"),
            ("Desktop", ""),
            ("Shut down or sign out", ""),
        ];
        let mut items = Vec::new();
        for (index, (label, _command)) in entries.iter().enumerate() {
            let item = if index == 7 {
                crate::menu::Item::new(*label).with_separator()
            } else {
                crate::menu::Item::new(*label)
            };
            items.push(item);
        }
        let commands: Vec<String> = entries
            .iter()
            .map(|(_label, command)| command.to_string())
            .collect();
        let labels: Vec<String> = entries.iter().map(|(label, _)| label.to_string()).collect();
        let callback = Box::new(move |chosen: usize| unsafe {
            let Some(label) = labels.get(chosen) else {
                return;
            };
            match label.as_str() {
                "Desktop" => crate::taskbar::minimize_all_bars(),
                "Shut down or sign out" => crate::taskbar::show_power_menu(),
                _ => {
                    let command = commands.get(chosen).cloned().unwrap_or_default();
                    if !command.is_empty() {
                        crate::taskbar::open_detached(command, None, SW_SHOWNORMAL);
                    }
                }
            }
        });
        unsafe {
            crate::menu::show(bar, dpi, items, callback);
        }
    }

    fn show_shell_menu(&mut self) {
        let mut bar = RECT::default();
        let _ = unsafe { GetWindowRect(self.hwnd, &mut bar) };
        let mut cursor = POINT::default();
        let _ = unsafe { GetCursorPos(&mut cursor) };
        let anchor = RECT {
            left: cursor.x.max(bar.left),
            top: bar.top,
            right: cursor.x.max(bar.left),
            bottom: bar.bottom,
        };
        let dpi = unsafe { crate::gfx::dpi_at(cursor).max(96.0) as u32 };
        // Windows 11 shows Task Manager and taskbar settings here; the file
        // manager is RustShell's own app, so it sits between them.
        let items = vec![
            crate::menu::Item::new("Task Manager"),
            crate::menu::Item::new("File manager"),
            crate::menu::Item::new("Taskbar settings"),
            crate::menu::Item::new("Refresh buttons").with_separator(),
            crate::menu::Item::new("Exit RustShell"),
        ];
        let callback = Box::new(|chosen: usize| unsafe {
            match chosen {
                0 => open_detached("taskmgr.exe".to_string(), None, SW_SHOWNORMAL),
                1 => {
                    let _ = crate::files::open(None);
                }
                2 => open_detached("ms-settings:taskbar".to_string(), None, SW_SHOWNORMAL),
                3 => refresh_bars(),
                4 => close_all_bars(),
                _ => {}
            }
        });
        unsafe {
            crate::menu::show(anchor, dpi, items, callback);
        }
    }

    unsafe fn activate_group(&mut self, index: usize) {
        let Some(group) = self.groups.get(index) else {
            return;
        };
        let members: Vec<HWND> = group.windows.iter().map(|window| window.hwnd).collect();
        if members.is_empty() {
            // A pinned app with no window: launch it, like Windows does.
            if let Some(target) = group.launch.clone() {
                if target.to_lowercase().ends_with(".exe") {
                    if crate::pins::is_own_executable(&target) {
                        // Never spawn a second rustshell.exe (that would be a
                        // second taskbar): the shell's own app is the file manager.
                        let _ = crate::files::open(None);
                    } else {
                        launch(&target);
                    }
                }
            }
            return;
        }

        let foreground = GetForegroundWindow();
        if let Some(position) = members.iter().position(|hwnd| *hwnd == foreground) {
            if members.len() == 1 {
                activate_window(members[0]);
            } else {
                let next = members[(position + 1) % members.len()];
                if let Some(group) = self.groups.get_mut(index) {
                    group.last_active = next;
                }
                activate_window(next);
            }
            refresh_bars();
            return;
        }

        let mut target = group.last_active;
        if !members.contains(&target) {
            target = members[0];
        }
        if let Some(group) = self.groups.get_mut(index) {
            group.last_active = target;
        }
        activate_window(target);
        refresh_bars();
    }

    /// Starts the hover timer for window previews.
    fn schedule_preview(&mut self, index: Option<usize>) {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_millis() as u64)
            .unwrap_or(0);
        match index {
            Some(index)
                if self
                    .groups
                    .get(index)
                    .map(|group| group.windows.len())
                    .unwrap_or(0)
                    > 0 =>
            {
                crate::trace::line(&format!("taskbar: preview armed for group {index}"));
                self.hover_started = Some((index, now));
                unsafe {
                    let _ = SetTimer(Some(self.hwnd), PREVIEW_TIMER, PREVIEW_DELAY_MS, None);
                }
            }
            _ => {
                if self.hover_started.is_some() {
                    crate::trace::line("taskbar: preview canceled");
                }
                self.hover_started = None;
                unsafe {
                    let _ = KillTimer(Some(self.hwnd), PREVIEW_TIMER);
                }
                unsafe {
                    crate::previews::hide();
                }
            }
        }
    }

    /// Called by the preview timer: shows the flyout if the pointer is still there.
    unsafe fn fire_preview(&mut self) {
        let Some((index, started)) = self.hover_started else {
            return;
        };
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_millis() as u64)
            .unwrap_or(0);
        if now.saturating_sub(started) < PREVIEW_DELAY_MS as u64 {
            return;
        }
        let Some(group) = self.groups.get(index) else {
            return;
        };
        if group.windows.is_empty() {
            return;
        }

        let members: Vec<(HWND, String)> = group
            .windows
            .iter()
            .map(|window| (window.hwnd, window.title.clone()))
            .collect();
        let anchor = self.screen_rect(group.rect);
        let dpi = GetDpiForWindow(self.hwnd).max(96) as u32;
        crate::previews::show(anchor, dpi, self.config.edge, &members);
        let _ = KillTimer(Some(self.hwnd), PREVIEW_TIMER);
    }

    /// Opens a second instance of the application behind a group.
    unsafe fn new_instance(&mut self, index: usize) {
        let Some(group) = self.groups.get(index) else {
            return;
        };
        let key = group.key.clone();
        if !key.to_lowercase().ends_with(".exe") {
            // Packaged apps have no launchable path here; fall back to activation.
            self.activate_group(index);
            return;
        }
        if crate::pins::is_own_executable(&key) {
            let _ = crate::files::open(None);
            return;
        }
        crate::trace::line(&format!("taskbar: new instance of {key}"));
        open_detached(key, None, SW_SHOWNORMAL);
    }

    /// True once the pointer left the click slop of the press that started a drag.
    fn drag_moved(&self, x: f32, y: f32) -> bool {
        const SLOP: f32 = 4.0;
        match self.drag_origin {
            Some((ox, oy)) => (x - ox).abs() >= SLOP || (y - oy).abs() >= SLOP,
            None => false,
        }
    }

    /// Moves a dragged group to `target` and persists the new order.
    fn finish_drag(&mut self) {
        if let (Some(from), Some(to)) = (self.dragging, self.drag_target) {
            if from != to && from < self.groups.len() && to < self.groups.len() {
                let group = self.groups.remove(from);
                self.groups.insert(to, group);
                crate::trace::line(&format!("taskbar: group moved {from} -> {to}"));
                let order: Vec<String> = self
                    .groups
                    .iter()
                    .filter(|group| group.pinned)
                    .map(|group| group.key.clone())
                    .collect();
                self.pins.borrow_mut().set_taskbar_order(&order);
            }
        }
        self.dragging = None;
        self.drag_target = None;
        self.drag_origin = None;
    }

    /// Slides the bar out of the screen edge (auto-hide) or back in.
    unsafe fn set_hidden(&mut self, hidden: bool) {
        if !self.autohide || self.hidden == hidden {
            return;
        }
        self.hidden = hidden;
        let mut rect = RECT::default();
        if GetWindowRect(self.hwnd, &mut rect).is_err() {
            return;
        }
        let height = rect.bottom - rect.top;
        let peek = (2.0 * GetDpiForWindow(self.hwnd).max(96) as f32 / 96.0) as i32;
        let mut target = rect;
        match self.config.edge {
            ABE_TOP => {
                target.top = if hidden { -height + peek } else { 0 };
                target.bottom = target.top + height;
            }
            _ => {
                target.top = if hidden { rect.bottom - peek } else { rect.top };
                target.bottom = target.top + height;
            }
        }
        let _ = SetWindowPos(
            self.hwnd,
            Some(HWND_TOPMOST),
            target.left,
            target.top,
            0,
            0,
            SWP_NOSIZE | SWP_NOACTIVATE,
        );
    }

    /// Restores the bar when the cursor touches the screen edge.
    /// Hides the bar while a fullscreen application owns the monitor, the way
    /// Windows 11 does for games and video players.
    unsafe fn update_fullscreen(&mut self) -> bool {
        if !self.config.hide_fullscreen {
            return false;
        }
        let active = monitor_is_fullscreen(self.monitor);
        if active == self.fullscreen_hidden {
            return false;
        }
        self.fullscreen_hidden = active;
        if active {
            crate::tooltip::hide();
            let _ = ShowWindow(self.hwnd, SW_HIDE);
            crate::trace::line("taskbar: fullscreen app, bar hidden");
        } else {
            self.position();
            let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            let _ = InvalidateRect(Some(self.hwnd), None, false);
            refresh_bars();
            crate::trace::line("taskbar: fullscreen ended, bar shown");
        }
        true
    }

    unsafe fn autohide_tick(&mut self) {
        if !self.autohide {
            return;
        }
        let mut point = POINT::default();
        if GetCursorPos(&mut point).is_err() {
            return;
        }
        let mut rect = RECT::default();
        if GetWindowRect(self.hwnd, &mut rect).is_err() {
            return;
        }
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !GetMonitorInfoW(self.monitor, &mut info).as_bool() {
            return;
        }
        let edge = if self.config.edge == ABE_TOP {
            info.rcMonitor.top
        } else {
            info.rcMonitor.bottom
        };
        let near_edge = match self.config.edge {
            ABE_TOP => point.y <= edge + 2,
            _ => point.y >= edge - 2,
        };
        let inside_monitor = point.x >= info.rcMonitor.left && point.x < info.rcMonitor.right;

        if self.hidden && near_edge && inside_monitor {
            self.set_hidden(false);
            let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
        } else if !self.hidden && !inside_bar(rect, point) && !crate::previews::contains_pointer() {
            self.set_hidden(true);
        }
    }

    fn refresh_clock(&mut self) -> bool {
        let clock = current_clock();
        let date = current_date();
        let changed = clock != self.last_clock || date != self.last_date;
        self.last_clock = clock;
        self.last_date = date;
        changed
    }

    /// Keyboard navigation: `Left`/`Right` walk the items, `Enter` activates,
    /// `Escape` leaves navigation mode.
    unsafe fn handle_key(&mut self, key: u16) -> bool {
        let items = self.groups.len() + 4; // groups + tray + notifications + quick settings + task view
        match key {
            k if k == VK_ESCAPE.0 => {
                let had_focus = self.focused.is_some();
                self.focused = None;
                let _ = SetFocus(None);
                let _ = InvalidateRect(Some(self.hwnd), None, false);
                had_focus
            }
            k if k == VK_LEFT.0 => {
                self.focused = Some(match self.focused {
                    Some(0) | None => items - 1,
                    Some(index) => index - 1,
                });
                let _ = InvalidateRect(Some(self.hwnd), None, false);
                true
            }
            k if k == VK_RIGHT.0 => {
                self.focused = Some(match self.focused {
                    Some(index) if index + 1 < items => index + 1,
                    _ => 0,
                });
                let _ = InvalidateRect(Some(self.hwnd), None, false);
                true
            }
            k if k == VK_RETURN.0 || k == VK_SPACE.0 => {
                match self.focused {
                    Some(index) if index < self.groups.len() => self.activate_group(index),
                    _ => {}
                }
                true
            }
            k if k == VK_APPS.0 || (k == VK_F10.0 && GetKeyState(VK_SHIFT.0 as i32) < 0) => {
                if let Some(Hit::Group(index)) = self.hovered {
                    self.show_group_menu(index);
                }
                true
            }
            _ => false,
        }
    }

    fn draw_focus(&self, target: &ID2D1HwndRenderTarget) {
        let Some(index) = self.focused else {
            return;
        };
        let Some(brush) = &self.accent else {
            return;
        };
        let rect = if index < self.groups.len() {
            self.groups[index].rect
        } else {
            self.tray_rect
        };
        if rect.right <= rect.left {
            return;
        }
        unsafe {
            let rounded = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: rect.left + 1.0,
                    top: rect.top + 2.0,
                    right: rect.right - 1.0,
                    bottom: rect.bottom - 2.0,
                },
                radiusX: 4.0,
                radiusY: 4.0,
            };
            target.DrawRoundedRectangle(&rounded, brush, 1.5, None);
        }
    }
}

impl Drop for Taskbar {
    fn drop(&mut self) {
        unsafe {
            crate::menu::close();
            crate::tooltip::hide();
            let last = BARS.with(|bars| {
                let mut bars = bars.borrow_mut();
                bars.retain(|(hwnd, _)| *hwnd != self.hwnd.0 as isize);
                bars.is_empty()
            });
            if last {
                remove_hooks();
                // Never leave the user without a taskbar when the shell exits.
                show_native_taskbars();
            }
            if self.timer != 0 {
                let _ = KillTimer(Some(self.hwnd), TIMER_ID);
                self.timer = 0;
            }
            self.unregister_appbar();
        }
    }
}

struct PositionGuard;

impl PositionGuard {
    fn enter() -> Option<Self> {
        POSITIONING.with(|flag| {
            if flag.get() {
                None
            } else {
                flag.set(true);
                Some(Self)
            }
        })
    }
}

impl Drop for PositionGuard {
    fn drop(&mut self) {
        POSITIONING.with(|flag| flag.set(false));
    }
}

/// A zero-sized rectangle: how "this part of the bar is not there" is spelled.
fn empty_rect() -> D2D_RECT_F {
    D2D_RECT_F {
        left: 0.0,
        top: 0.0,
        right: 0.0,
        bottom: 0.0,
    }
}

/// `--preview-demo`: opens the window previews for the first group with a
/// window, so the flyout and its close button can be driven from a script.
pub fn preview_demo() {
    for hwnd in bar_handles() {
        let Some(taskbar) = (unsafe { state(hwnd) }) else {
            continue;
        };
        if !taskbar.is_primary {
            continue;
        }
        let Some((index, group)) = taskbar
            .groups
            .iter()
            .enumerate()
            .find(|(_, group)| !group.windows.is_empty())
        else {
            continue;
        };
        let members: Vec<(HWND, String)> = group
            .windows
            .iter()
            .map(|window| (window.hwnd, window.title.clone()))
            .collect();
        let anchor = taskbar.screen_rect(group.rect);
        let dpi = unsafe { GetDpiForWindow(hwnd).max(96) as u32 };
        crate::trace::line(&format!("taskbar: preview demo for group {index}"));
        unsafe { crate::previews::show(anchor, dpi, taskbar.config.edge, &members) };
        return;
    }
    crate::trace::line("taskbar: preview demo found no window");
}

/// `--peek-demo`: shows Aero Peek for a few seconds so it can be screenshotted.
pub fn peek_demo() {
    unsafe { crate::peek::show(primary_monitor()) };
    std::thread::spawn(|| {
        std::thread::sleep(std::time::Duration::from_secs(8));
        unsafe { crate::peek::hide() };
    });
}

fn contains(rect: D2D_RECT_F, x: f32, y: f32) -> bool {
    x >= rect.left && x < rect.right && y >= rect.top && y < rect.bottom
}

fn inside_bar(rect: RECT, point: POINT) -> bool {
    point.x >= rect.left && point.x < rect.right && point.y >= rect.top && point.y < rect.bottom
}

unsafe fn close_all_bars() {
    let bars: Vec<isize> = BARS.with(|bars| bars.borrow().iter().map(|(hwnd, _)| *hwnd).collect());
    for target in bars {
        let _ = DestroyWindow(HWND(target as *mut _));
    }
}

// Explorer's taskbar windows we hid, so they can be restored on exit.
thread_local! {
    static NATIVE_BARS: RefCell<Vec<HWND>> = const { RefCell::new(Vec::new()) };
}

unsafe extern "system" fn collect_native_bar(hwnd: HWND, _lparam: LPARAM) -> BOOL {
    let mut class = [0u16; 64];
    let length = GetClassNameW(hwnd, &mut class);
    if length <= 0 {
        return BOOL(1);
    }
    let name = String::from_utf16_lossy(&class[..length as usize]);
    if name == "Shell_TrayWnd" || name == "Shell_SecondaryTrayWnd" {
        // Remember it for the restore on exit, but hide it every time it comes
        // back: Explorer re-shows the secondary bars whenever the primary one
        // changes state.
        let known = NATIVE_BARS.with(|bars| {
            let mut bars = bars.borrow_mut();
            if bars.contains(&hwnd) {
                true
            } else {
                bars.push(hwnd);
                false
            }
        });
        if IsWindowVisible(hwnd).as_bool() {
            let _ = show_window(hwnd, SW_HIDE);
            if !known {
                crate::trace::line(&format!("replace: hid native bar {hwnd:?} ({name})"));
            }
        }
    }
    BOOL(1)
}

/// Hides Explorer's taskbar and every secondary bar. Idempotent and cheap
/// enough to run from the once-per-second tick: it only touches a bar that is
/// visible again (Explorer re-shows it after a settings change).
pub unsafe fn hide_native_taskbars() {
    let _ = EnumWindows(Some(collect_native_bar), LPARAM(0));
}

/// Brings Explorer's taskbar back. Called when the shell exits, so a crash of
/// our process never leaves the user without a bar.
pub unsafe fn show_native_taskbars() {
    let bars: Vec<HWND> = NATIVE_BARS.with(|bars| bars.borrow_mut().drain(..).collect());
    for hwnd in &bars {
        if IsWindow(Some(*hwnd)).as_bool() {
            let _ = show_window(*hwnd, SW_SHOWNOACTIVATE);
        }
    }
    if !bars.is_empty() {
        crate::trace::line(&format!("replace: restored {} native bar(s)", bars.len()));
    }
}

/// Shows every Explorer taskbar on the machine, even one hidden by an earlier
/// process that died. Backs `--restore-taskbar`.
pub unsafe fn force_show_native_taskbars() -> usize {
    NATIVE_BARS.with(|bars| bars.borrow_mut().clear());
    let mut shown = 0usize;
    let mut after = HWND::default();
    while let Ok(hwnd) = FindWindowExW(None, Some(after), w!("Shell_TrayWnd"), PCWSTR::null()) {
        if show_window(hwnd, SW_SHOWNOACTIVATE).as_bool() || !IsWindowVisible(hwnd).as_bool() {
            shown += 1;
        }
        after = hwnd;
    }
    let mut after = HWND::default();
    while let Ok(hwnd) = FindWindowExW(
        None,
        Some(after),
        w!("Shell_SecondaryTrayWnd"),
        PCWSTR::null(),
    ) {
        if IsWindow(Some(hwnd)).as_bool() {
            let _ = show_window(hwnd, SW_SHOWNOACTIVATE);
            shown += 1;
        }
        after = hwnd;
    }
    shown
}

unsafe fn install_hooks() {
    let flags = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS;
    let foreground = SetWinEventHook(
        EVENT_SYSTEM_FOREGROUND,
        EVENT_SYSTEM_FOREGROUND,
        None,
        Some(win_event_proc),
        0,
        0,
        flags,
    );
    let objects = SetWinEventHook(
        EVENT_OBJECT_CREATE,
        EVENT_OBJECT_NAMECHANGE,
        None,
        Some(win_event_proc),
        0,
        0,
        flags,
    );
    let moves = SetWinEventHook(
        EVENT_SYSTEM_MOVESIZEEND,
        EVENT_SYSTEM_MOVESIZEEND,
        None,
        Some(win_event_proc),
        0,
        0,
        flags,
    );
    HOOKS.with(|hooks| hooks.set([foreground.0 as isize, objects.0 as isize, moves.0 as isize]));
}

unsafe fn remove_hooks() {
    let hooks = HOOKS.with(|hooks| hooks.replace([0; 3]));
    for value in hooks {
        if value != 0 {
            let _ = UnhookWinEvent(HWINEVENTHOOK(value as *mut _));
        }
    }
}

pub unsafe fn enumerate_monitors() -> Vec<HMONITOR> {
    let mut monitors: Vec<HMONITOR> = Vec::new();
    let result = EnumDisplayMonitors(
        None,
        None,
        Some(collect_monitor),
        LPARAM(&mut monitors as *mut Vec<HMONITOR> as isize),
    );
    if !result.as_bool() || monitors.is_empty() {
        let primary = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
        if !primary.0.is_null() {
            monitors.push(primary);
        }
    }
    monitors
}

unsafe fn monitor_dpi(monitor: HMONITOR) -> f32 {
    crate::gfx::monitor_dpi(monitor)
}

unsafe extern "system" fn collect_monitor(
    monitor: HMONITOR,
    _hdc: HDC,
    _rect: *mut RECT,
    lparam: LPARAM,
) -> BOOL {
    let monitors = &mut *(lparam.0 as *mut Vec<HMONITOR>);
    monitors.push(monitor);
    BOOL(1)
}

pub fn set_host(hwnd: HWND) {
    HOST_HWND.store(hwnd.0 as isize, Ordering::Relaxed);
}

pub fn bar_count() -> usize {
    BARS.with(|bars| bars.borrow().len())
}

pub unsafe fn sync_monitors() {
    let monitors = enumerate_monitors();
    let existing: Vec<(isize, isize)> = BARS.with(|bars| bars.borrow().clone());

    for (hwnd, monitor) in &existing {
        if !monitors
            .iter()
            .any(|candidate| candidate.0 as isize == *monitor)
        {
            let _ = DestroyWindow(HWND(*hwnd as *mut _));
        }
    }

    for monitor in &monitors {
        let exists = BARS.with(|bars| {
            bars.borrow()
                .iter()
                .any(|(_, current)| *current == monitor.0 as isize)
        });
        if !exists {
            if let Ok(hwnd) = create_window(*monitor) {
                let _ = initialize(hwnd);
                let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                let _ = UpdateWindow(hwnd);
            }
        }
    }

    let bars: Vec<isize> = BARS.with(|bars| bars.borrow().iter().map(|(hwnd, _)| *hwnd).collect());
    for hwnd in bars {
        if let Some(taskbar) = state(HWND(hwnd as *mut _)) {
            taskbar.position();
        }
    }
}

pub unsafe fn create_window(monitor: HMONITOR) -> windows::core::Result<HWND> {
    PENDING_MONITOR.with(|slot| slot.set(monitor.0 as isize));
    let instance = GetModuleHandleW(None)?;
    CreateWindowExW(
        WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
        crate::CLASS_NAME,
        crate::WINDOW_TITLE,
        WS_POPUP,
        0,
        0,
        0,
        0,
        None,
        None,
        Some(HINSTANCE(instance.0)),
        None,
    )
}

/// Shows a window with `command` without waiting on a foreign message loop.
///
/// `ShowWindow` sends the show and position messages synchronously to the
/// window's thread; on a hung application it blocked forever, which froze the
/// whole taskbar when its button, a preview card or "Show desktop" touched it.
/// Foreign windows get `ShowWindowAsync`, which only posts the request, while
/// our own windows keep the synchronous call.
pub(crate) unsafe fn show_window(window: HWND, command: SHOW_WINDOW_CMD) -> BOOL {
    let mut owner = 0u32;
    GetWindowThreadProcessId(window, Some(&mut owner));
    if owner == std::process::id() {
        ShowWindow(window, command)
    } else {
        ShowWindowAsync(window, command)
    }
}

unsafe extern "system" fn enum_window(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let context = &mut *(lparam.0 as *mut EnumContext);

    if hwnd == context.taskbar || !IsWindowVisible(hwnd).as_bool() {
        return BOOL(1);
    }

    let mut bounds = RECT::default();
    if GetWindowRect(hwnd, &mut bounds).is_err()
        || bounds.right <= bounds.left
        || bounds.bottom <= bounds.top
    {
        return BOOL(1);
    }

    if !context.all_monitors
        && MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST).0 != context.monitor.0
    {
        return BOOL(1);
    }

    let class = window_class(hwnd);
    if matches!(
        class.as_str(),
        "Shell_TrayWnd" | "Shell_SecondaryTrayWnd" | "Progman" | "WorkerW"
    ) {
        return BOOL(1);
    }

    let mut process_id = 0u32;
    GetWindowThreadProcessId(hwnd, Some(&mut process_id));
    // The shell skips its own process so bars and flyouts never become buttons.
    // RustShell Files is a real application window that happens to live in the
    // shell process, so let it through like any other app.
    if process_id == context.process_id && class != "RustShellFiles" {
        return BOOL(1);
    }

    let ex_style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
    if ex_style & WS_EX_TOOLWINDOW.0 != 0 {
        return BOOL(1);
    }
    let owned = GetWindow(hwnd, GW_OWNER)
        .map(|owner| !owner.is_invalid())
        .unwrap_or(false);
    if owned && ex_style & WS_EX_APPWINDOW.0 == 0 {
        return BOOL(1);
    }

    let mut cloaked = 0u32;
    if DwmGetWindowAttribute(
        hwnd,
        DWMWA_CLOAKED,
        &mut cloaked as *mut u32 as *mut _,
        size_of::<u32>() as u32,
    )
    .is_ok()
        && cloaked != 0
    {
        return BOOL(1);
    }

    let mut title_buffer = [0u16; 512];
    let copied = GetWindowTextW(hwnd, &mut title_buffer);
    if copied <= 0 {
        return BOOL(1);
    }
    let title = String::from_utf16_lossy(&title_buffer[..copied as usize])
        .trim()
        .to_string();
    if title.is_empty() {
        return BOOL(1);
    }

    context.items.push((hwnd, title));
    BOOL(1)
}

unsafe fn process_key(hwnd: HWND) -> String {
    let mut class_buffer = [0u16; 256];
    let class_len = GetClassNameW(hwnd, &mut class_buffer);
    if class_len > 0 {
        let class = String::from_utf16_lossy(&class_buffer[..class_len as usize]);
        if class == "ApplicationFrameWindow" {
            return format!("hwnd:{}", hwnd.0 as isize);
        }
    }

    let mut process_id = 0u32;
    GetWindowThreadProcessId(hwnd, Some(&mut process_id));
    if let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process_id) {
        let mut buffer = [0u16; 1024];
        let mut size = buffer.len() as u32;
        let result = QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            PWSTR(buffer.as_mut_ptr()),
            &mut size,
        );
        let _ = CloseHandle(process);
        if result.is_ok() {
            return String::from_utf16_lossy(&buffer[..size as usize]).to_lowercase();
        }
    }
    format!("pid:{process_id}")
}

unsafe extern "system" fn win_event_proc(
    _hook: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    id_object: i32,
    id_child: i32,
    _thread: u32,
    _time: u32,
) {
    if id_object != 0 || id_child != 0 {
        return;
    }
    if !matches!(
        event,
        EVENT_OBJECT_CREATE
            | EVENT_OBJECT_DESTROY
            | EVENT_OBJECT_SHOW
            | EVENT_OBJECT_HIDE
            | EVENT_OBJECT_NAMECHANGE
            | EVENT_SYSTEM_FOREGROUND
            | EVENT_SYSTEM_MOVESIZEEND
    ) {
        return;
    }

    let targets: Vec<isize> =
        BARS.with(|bars| bars.borrow().iter().map(|(hwnd, _)| *hwnd).collect());
    if targets.is_empty() || targets.contains(&(hwnd.0 as isize)) {
        return;
    }

    if !REFRESH_PENDING.swap(true, Ordering::Relaxed) {
        for target in targets {
            let _ = PostMessageW(
                Some(HWND(target as *mut _)),
                WM_APP_REFRESH,
                WPARAM(0),
                LPARAM(0),
            );
        }
    }
}

#[derive(Clone)]
enum GroupAction {
    None,
    Open(String),
    Activate(HWND),
    MinimizeAll,
    RestoreAll,
    CloseAll,
    EndTask,
    TogglePin,
}

unsafe fn run_group_action(action: GroupAction, targets: &[HWND]) {
    match action {
        GroupAction::None | GroupAction::TogglePin => {}
        GroupAction::Open(path) => {
            crate::jumplist::open(&path);
        }
        GroupAction::Activate(hwnd) => activate_window(hwnd),
        GroupAction::MinimizeAll => {
            for target in targets {
                let _ = show_window(*target, SW_MINIMIZE);
            }
        }
        GroupAction::RestoreAll => {
            for target in targets {
                if IsIconic(*target).as_bool() {
                    let _ = show_window(*target, SW_RESTORE);
                }
            }
        }
        GroupAction::CloseAll => {
            for target in targets {
                let _ = PostMessageW(Some(*target), WM_CLOSE, WPARAM(0), LPARAM(0));
            }
        }
        GroupAction::EndTask => end_task(targets),
    }
    // Own-process windows (RustShell Files) generate no WinEvents for the hook
    // (`WINEVENT_SKIPOWNPROCESS`), so update the bar buttons explicitly.
    refresh_bars();
}

/// "End task": ask every window to close, then kill whatever is still there.
///
/// This is the task manager behaviour Windows 11 puts in the taskbar menu: a
/// hung application cannot ignore it, but a well behaved one still gets the
/// chance to save its work first.
unsafe fn end_task(targets: &[HWND]) {
    for target in targets {
        let _ = PostMessageW(Some(*target), WM_CLOSE, WPARAM(0), LPARAM(0));
    }
    let handles: Vec<isize> = targets.iter().map(|hwnd| hwnd.0 as isize).collect();
    std::thread::spawn(move || unsafe {
        std::thread::sleep(std::time::Duration::from_millis(END_TASK_GRACE_MS));
        let own = std::process::id();
        let mut killed = 0;
        for raw in handles {
            let hwnd = HWND(raw as *mut _);
            if !IsWindow(Some(hwnd)).as_bool() {
                continue;
            }
            let mut process_id = 0u32;
            let _ = GetWindowThreadProcessId(hwnd, Some(&mut process_id));
            if process_id == 0 || process_id == own {
                continue;
            }
            // The UWP host owns every packaged window, so killing it would take
            // the whole AppFrame down with this one app.
            if process_image(process_id).ends_with("applicationframehost.exe") {
                crate::trace::line("taskbar: end task skipped the UWP host");
                continue;
            }
            let Ok(process) = OpenProcess(PROCESS_TERMINATE, false, process_id) else {
                continue;
            };
            if TerminateProcess(process, 1).is_ok() {
                killed += 1;
            }
            let _ = CloseHandle(process);
        }
        crate::trace::line(&format!("taskbar: end task killed {killed} process(es)"));
    });
}

/// Lowercase image path of a process; empty when it cannot be read.
fn process_image(process_id: u32) -> String {
    unsafe {
        let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process_id) else {
            return String::new();
        };
        let mut buffer = [0u16; 1024];
        let mut size = buffer.len() as u32;
        let result = QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            PWSTR(buffer.as_mut_ptr()),
            &mut size,
        );
        let _ = CloseHandle(process);
        if result.is_ok() {
            return String::from_utf16_lossy(&buffer[..size as usize]).to_lowercase();
        }
        String::new()
    }
}

fn truncate(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_string();
    }
    let mut shortened: String = text.chars().take(limit.saturating_sub(1)).collect();
    shortened.push('\u{2026}');
    shortened
}

/// Opens a shell target (executable, document, URI, `shell:` path) on a
/// short-lived worker thread.
///
/// `ShellExecuteW` can wait seconds for a DDE conversation timeout, a slow
/// protocol handler or a busy shell, and it ran on the UI thread — one slow
/// launch froze the whole taskbar. The worker initialises its own COM apartment
/// because shell extensions expect one.
pub(crate) fn open_detached(target: String, parameters: Option<String>, show: SHOW_WINDOW_CMD) {
    use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
    std::thread::spawn(move || unsafe {
        let initialized = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
        let target_wide: Vec<u16> = target.encode_utf16().chain(Some(0)).collect();
        let parameters_wide: Option<Vec<u16>> = parameters
            .as_ref()
            .map(|value| value.encode_utf16().chain(Some(0)).collect());
        let result = ShellExecuteW(
            None,
            w!("open"),
            PCWSTR(target_wide.as_ptr()),
            parameters_wide
                .as_ref()
                .map_or(PCWSTR::null(), |wide| PCWSTR(wide.as_ptr())),
            PCWSTR::null(),
            show,
        );
        crate::trace::line(&format!("launch: {target} -> {}", result.0 as isize));
        if initialized {
            CoUninitialize();
        }
    });
}

/// Launches an executable for a pinned app that has no window yet.
unsafe fn launch(path: &str) {
    crate::trace::line(&format!("taskbar: launch {path}"));
    open_detached(path.to_string(), None, SW_SHOWNORMAL);
}

/// "Show desktop" from the Win+X menu: minimises every bar's monitor.
pub unsafe fn minimize_all_bars() {
    let handles: Vec<isize> =
        BARS.with(|bars| bars.borrow().iter().map(|(hwnd, _)| *hwnd).collect());
    for handle in handles {
        if let Some(taskbar) = state(HWND(handle as *mut _)) {
            taskbar.toggle_show_desktop();
        }
    }
}

/// Power actions shared by the Start footer and the Win+X menu.
pub unsafe fn show_power_menu() {
    let items = vec![
        crate::menu::Item::new("Sleep"),
        crate::menu::Item::new("Restart"),
        crate::menu::Item::new("Shut down"),
        crate::menu::Item::new("Sign out").with_separator_first(true),
    ];
    let callback = Box::new(|chosen: usize| unsafe {
        match chosen {
            0 => {
                let _ = windows::Win32::System::Power::SetSuspendState(0, 0, 0);
            }
            choice => {
                let command = match choice {
                    1 => "shutdown /r /t 0",
                    2 => "shutdown /s /t 0",
                    _ => "shutdown /l",
                };
                open_detached("cmd.exe".to_string(), Some(command.to_string()), SW_HIDE);
            }
        }
    });
    let mut cursor = POINT::default();
    let _ = GetCursorPos(&mut cursor);
    let dpi = crate::gfx::dpi_at(cursor).max(96.0) as u32;
    let anchor = RECT {
        left: cursor.x,
        top: cursor.y,
        right: cursor.x + 1,
        bottom: cursor.y + 1,
    };
    crate::menu::show(anchor, dpi, items, callback);
}

/// `--progress-demo`: reports progress for the first grouped window so the
/// badge and the progress bar can be verified without a cooperating app.
pub unsafe fn apply_progress_demo() {
    let Some(hwnd) = existing_bar() else {
        return;
    };
    let Some(taskbar) = state(hwnd) else {
        return;
    };
    let Some(group) = taskbar
        .groups
        .iter()
        .find(|group| !group.windows.is_empty())
    else {
        crate::trace::line("progress: nothing to attach the demo to");
        return;
    };
    let target = group.windows[0].hwnd;
    crate::progress::set(
        target,
        crate::progress::Progress {
            completed: 30,
            total: 100,
            state: 1,
            badge: Some("3".to_string()),
        },
    );
    crate::trace::line(&format!("progress: demo on {:?}", target.0));
}

/// Repaints every bar from a background thread (used after a prefetch).
pub fn repaint_bars_async() {
    unsafe { refresh_bars() };
}

/// Re-enumerates windows on every bar.
pub unsafe fn refresh_bars() {
    let targets: Vec<isize> =
        BARS.with(|bars| bars.borrow().iter().map(|(hwnd, _)| *hwnd).collect());
    for target in targets {
        let _ = PostMessageW(
            Some(HWND(target as *mut _)),
            WM_APP_REFRESH,
            WPARAM(0),
            LPARAM(0),
        );
    }
}

/// Opens the notification panel from the first bar (used by the toast).
pub unsafe fn open_notifications() {
    toggle_notifications();
}

/// Same, exposed so `--panel-demo` and `--qs-demo` can show a flyout without
/// a mouse (screen coordinates are DPI dependent, a CLI flag is not).
pub unsafe fn toggle_notifications() {
    let Some(hwnd) = existing_bar() else {
        return;
    };
    let Some(taskbar) = state(hwnd) else {
        return;
    };
    let mut bar = RECT::default();
    if GetWindowRect(hwnd, &mut bar).is_ok() {
        crate::notify::toggle_panel(bar, taskbar.config.edge, GetDpiForWindow(hwnd));
    }
}

/// Opens Quick Settings from the first bar, for `--qs-demo`.
pub unsafe fn toggle_quick_settings() {
    let Some(hwnd) = existing_bar() else {
        return;
    };
    let Some(taskbar) = state(hwnd) else {
        return;
    };
    let mut bar = RECT::default();
    if GetWindowRect(hwnd, &mut bar).is_ok() {
        crate::quicksettings::toggle(bar, taskbar.config.edge, GetDpiForWindow(hwnd));
        crate::trace::line("quicksettings: demo toggle");
    }
}

fn existing_bar() -> Option<HWND> {
    let target = BARS.with(|bars| bars.borrow().first().map(|(hwnd, _)| *hwnd));
    target.map(|handle| HWND(handle as *mut _))
}

/// Moves the keyboard focus to the first bar and enters navigation mode.
pub unsafe fn focus_bar(tray: bool) {
    let Some(hwnd) = existing_bar() else {
        return;
    };
    let Some(taskbar) = state(hwnd) else {
        return;
    };
    taskbar.hidden = false;
    taskbar.position();
    let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    SwitchToThisWindow(hwnd, true);
    let _ = SetForegroundWindow(hwnd);
    let _ = SetFocus(Some(hwnd));
    taskbar.focused = Some(if tray { taskbar.groups.len() } else { 0 });
    let _ = InvalidateRect(Some(hwnd), None, false);
    crate::trace::line(&format!("keyboard: focus bar tray={tray}"));
}

/// Activates the nth group as `Win+1..9` would.
pub unsafe fn activate_pinned(index: usize) {
    for hwnd in bar_handles() {
        if let Some(taskbar) = state(hwnd) {
            if index < taskbar.groups.len() {
                taskbar.activate_group(index);
            }
            return;
        }
    }
}

fn bar_handles() -> Vec<HWND> {
    BARS.with(|bars| {
        bars.borrow()
            .iter()
            .map(|(hwnd, _)| HWND(*hwnd as *mut _))
            .collect()
    })
}

/// Repaints every bar without re-enumerating windows.
pub unsafe fn repaint_bars() {
    let targets: Vec<isize> =
        BARS.with(|bars| bars.borrow().iter().map(|(hwnd, _)| *hwnd).collect());
    for target in targets {
        let _ = InvalidateRect(Some(HWND(target as *mut _)), None, false);
    }
}

unsafe fn activate_window(target: HWND) {
    if target.is_invalid() {
        return;
    }

    let foreground = GetForegroundWindow();
    if target == foreground {
        if IsIconic(target).as_bool() {
            let _ = show_window(target, SW_RESTORE);
        } else {
            let _ = show_window(target, SW_MINIMIZE);
        }
        return;
    }

    if IsIconic(target).as_bool() {
        let _ = show_window(target, SW_RESTORE);
    }

    // SwitchToThisWindow ignores the foreground lock, so a click on the
    // taskbar behaves like Alt+Tab even though this process is in the
    // background.
    SwitchToThisWindow(target, true);

    if GetForegroundWindow() != target {
        let foreground_thread = GetWindowThreadProcessId(GetForegroundWindow(), None);
        let current_thread = GetCurrentThreadId();
        let mut attached = false;
        if foreground_thread != 0 && foreground_thread != current_thread {
            attached = AttachThreadInput(current_thread, foreground_thread, true).as_bool();
        }
        // Not `BringWindowToTop`: it sends the position messages synchronously to
        // the target window and blocked the whole bar whenever that application
        // was hung. `SetForegroundWindow` only asks the window manager.
        let _ = SetForegroundWindow(target);
        if attached {
            let _ = AttachThreadInput(current_thread, foreground_thread, false);
        }
    }
}

fn current_clock() -> String {
    let time = unsafe { GetLocalTime() };
    if crate::settings::current().clock_seconds {
        format!("{:02}:{:02}:{:02}", time.wHour, time.wMinute, time.wSecond)
    } else {
        format!("{:02}:{:02}", time.wHour, time.wMinute)
    }
}

fn current_date() -> String {
    let time = unsafe { GetLocalTime() };
    format!("{:02}.{:02}.{}", time.wDay, time.wMonth, time.wYear)
}

/// True when another visible taskbar (Explorer's) occupies a monitor edge.
/// AppBars must dock to a monitor edge to reserve space, so with Explorer alive
/// the bottom edge is taken and we have to use the top one.
#[allow(dead_code)] // used when deciding where to dock on multi-monitor setups
pub unsafe fn bottom_edge_taken() -> bool {
    struct Search {
        found: bool,
    }
    unsafe extern "system" fn callback(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let search = &mut *(lparam.0 as *mut Search);
        if !IsWindowVisible(hwnd).as_bool() {
            return true.into();
        }
        let mut class = [0u16; 128];
        let length = GetClassNameW(hwnd, &mut class);
        let name = String::from_utf16_lossy(&class[..length as usize]);
        if name == "Shell_TrayWnd" || name == "Shell_SecondaryTrayWnd" {
            search.found = true;
            return false.into();
        }
        true.into()
    }

    let mut search = Search { found: false };
    let _ = EnumWindows(Some(callback), LPARAM(&mut search as *mut Search as isize));
    search.found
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

unsafe fn state(hwnd: HWND) -> Option<&'static mut Taskbar> {
    let pointer = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Taskbar;
    if pointer.is_null() {
        None
    } else {
        Some(&mut *pointer)
    }
}

pub unsafe fn initialize(hwnd: HWND) -> windows::core::Result<()> {
    match state(hwnd) {
        Some(taskbar) => {
            taskbar.attach();
            Ok(())
        }
        None => Err(windows::core::Error::from_thread()),
    }
}

pub unsafe extern "system" fn wndproc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_CREATE => {
            let configuration = config();
            let monitor = {
                let value = PENDING_MONITOR.with(|slot| slot.get());
                if value == 0 {
                    MonitorFromWindow(hwnd, MONITOR_DEFAULTTOPRIMARY)
                } else {
                    HMONITOR(value as *mut _)
                }
            };
            match Taskbar::new(hwnd, configuration, monitor) {
                Ok(taskbar) => {
                    let pointer = Box::into_raw(Box::new(taskbar));
                    SetWindowLongPtrW(hwnd, GWLP_USERDATA, pointer as isize);
                    LRESULT(0)
                }
                Err(_) => LRESULT(-1),
            }
        }
        WM_PAINT => {
            if let Some(taskbar) = state(hwnd) {
                taskbar.paint();
            }
            LRESULT(0)
        }
        WM_TIMER => {
            if wparam.0 == TIMER_ID {
                if let Some(taskbar) = state(hwnd) {
                    let clock = taskbar.refresh_clock();
                    let language = crate::input::refresh();
                    crate::peek::watchdog();
                    if clock || language {
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                    taskbar.update_fullscreen();
                    // Explorer re-shows its taskbar after some settings changes.
                    if taskbar.config.replace_native {
                        hide_native_taskbars();
                    }
                }
            } else if wparam.0 == PREVIEW_TIMER {
                if let Some(taskbar) = state(hwnd) {
                    taskbar.fire_preview();
                }
            } else if wparam.0 == AUTOHIDE_TIMER {
                if let Some(taskbar) = state(hwnd) {
                    taskbar.autohide_tick();
                }
            }
            LRESULT(0)
        }
        WM_APP_REFRESH => {
            REFRESH_PENDING.store(false, Ordering::Relaxed);
            // Windows settings may have changed (watched key) or the Start menu
            // may have written new pins; re-read both, then re-lay out.
            let previous = crate::settings::current();
            let settings = crate::settings::reload();
            if settings != previous {
                crate::trace::line(&format!(
                    "settings: size={} centered={} taskview={} autotray={} seconds={} hideClock={}",
                    settings.size_index,
                    settings.centered,
                    settings.show_task_view,
                    settings.auto_tray,
                    settings.clock_seconds,
                    settings.hide_clock
                ));
            }
            if let Some(taskbar) = state(hwnd) {
                taskbar.refresh_windows();
                if settings.bar_height() != previous.bar_height()
                    && !taskbar.config.height_from_flag
                {
                    taskbar.position();
                }
            }
            let _ = InvalidateRect(Some(hwnd), None, false);
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            if let Some(taskbar) = state(hwnd) {
                let (x, y) = taskbar.mouse_dips(lparam);
                if taskbar.dragging.is_some() {
                    // A press only becomes a drag after the pointer really moves.
                    if !taskbar.drag_moved(x, y) {
                        return LRESULT(0);
                    }
                    if let Some(Hit::Group(index)) = taskbar.hit_test(x, y) {
                        if taskbar.drag_target != Some(index) {
                            taskbar.drag_target = Some(index);
                            let _ = InvalidateRect(Some(hwnd), None, false);
                        }
                    }
                    return LRESULT(0);
                }
                let hit = taskbar.hit_test(x, y);
                if hit != taskbar.hovered {
                    crate::trace::line(&format!("taskbar: hover {x},{y} -> {hit:?}"));
                    taskbar.hovered = hit;
                    let _ = InvalidateRect(Some(hwnd), None, false);
                    taskbar.update_tooltip(hit);
                    match hit {
                        Some(Hit::Group(index)) => taskbar.schedule_preview(Some(index)),
                        _ => taskbar.schedule_preview(None),
                    }
                    // Aero Peek: hovering the show-desktop strip reveals the
                    // desktop through every window without minimising anything.
                    if hit == Some(Hit::ShowDesktop) {
                        crate::peek::show(taskbar.monitor);
                    } else {
                        crate::peek::hide();
                    }
                }
                if !taskbar.tracking_mouse {
                    let mut track = TRACKMOUSEEVENT {
                        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    if TrackMouseEvent(&mut track).is_ok() {
                        taskbar.tracking_mouse = true;
                    }
                }
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE_MESSAGE => {
            if let Some(taskbar) = state(hwnd) {
                taskbar.tracking_mouse = false;
                if taskbar.hovered.take().is_some() {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
                taskbar.tooltip_text = None;
                crate::tooltip::hide();
                crate::peek::hide();
                // The preview flyout may sit under the pointer; do not close it.
                if !crate::previews::contains_pointer() {
                    taskbar.schedule_preview(None);
                }
            }
            LRESULT(0)
        }
        WM_MBUTTONUP => {
            if let Some(taskbar) = state(hwnd) {
                let (x, y) = taskbar.mouse_dips(lparam);
                if let Some(Hit::Group(index)) = taskbar.hit_test(x, y) {
                    taskbar.new_instance(index);
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            if let Some(taskbar) = state(hwnd) {
                let (x, y) = taskbar.mouse_dips(lparam);
                if let Some(Hit::Tray(index)) = taskbar.hit_test(x, y) {
                    // Dragging a tray icon onto the chevron hides it, the same
                    // gesture Explorer accepts.
                    taskbar.tray_drag = Some((index, x, y));
                }
                if let Some(Hit::Group(index)) = taskbar.hit_test(x, y) {
                    taskbar.dragging = Some(index);
                    taskbar.drag_target = Some(index);
                    taskbar.drag_origin = Some((x, y));
                    let _ = SetCapture(hwnd);
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            if let Some(taskbar) = state(hwnd) {
                let (x, y) = taskbar.mouse_dips(lparam);
                if let Some((index, start_x, start_y)) = taskbar.tray_drag.take() {
                    let moved = (x - start_x).abs() > 6.0 || (y - start_y).abs() > 6.0;
                    if moved {
                        let over_chevron = taskbar.overflow_rect.right > taskbar.overflow_rect.left
                            && contains(taskbar.overflow_rect, x, y);
                        if over_chevron {
                            crate::tray::set_user_hidden(index, true);
                            crate::trace::line(&format!(
                                "taskbar: tray icon {} moved to hidden",
                                index + 1
                            ));
                        }
                        let _ = InvalidateRect(Some(hwnd), None, false);
                        return LRESULT(0);
                    }
                }
                let hit = taskbar.hit_test(x, y);
                crate::trace::line(&format!("click {x},{y} -> {hit:?}"));
                // Mouse input ends keyboard navigation, so drop the focus ring.
                taskbar.focused = None;

                if taskbar.dragging.take().is_some() {
                    let _ = ReleaseCapture();
                    let dragged = taskbar.drag_moved(x, y);
                    taskbar.finish_drag();
                    let _ = InvalidateRect(Some(hwnd), None, false);
                    if dragged {
                        return LRESULT(0);
                    }
                    // A plain click keeps the normal activation path below.
                }
                taskbar.schedule_preview(None);

                match hit {
                    Some(Hit::Start) | Some(Hit::Search) => {
                        let mut bar = RECT::default();
                        if GetWindowRect(hwnd, &mut bar).is_ok() {
                            crate::launcher::toggle(crate::launcher::Anchor {
                                bar,
                                edge: taskbar.config.edge,
                                dpi: GetDpiForWindow(hwnd),
                            });
                        }
                    }
                    Some(Hit::Group(index)) => {
                        if GetKeyState(VK_SHIFT.0 as i32) < 0
                            || GetKeyState(VK_CONTROL.0 as i32) < 0
                        {
                            taskbar.new_instance(index);
                        } else {
                            taskbar.activate_group(index);
                        }
                    }
                    Some(Hit::Tray(index)) => crate::tray::activate(index, false),
                    Some(Hit::ShowDesktop) => taskbar.toggle_show_desktop(),
                    Some(Hit::TrayOverflow) => {
                        let anchor = taskbar.screen_rect(taskbar.overflow_rect);
                        let dpi = crate::gfx::dpi_at(POINT {
                            x: anchor.left + 1,
                            y: anchor.top + 1,
                        })
                        .max(96.0) as u32;
                        crate::overflow::toggle(anchor, taskbar.config.edge, dpi);
                    }
                    Some(Hit::Notifications) => {
                        let mut bar = RECT::default();
                        if GetWindowRect(hwnd, &mut bar).is_ok() {
                            crate::notify::toggle_panel(
                                bar,
                                taskbar.config.edge,
                                GetDpiForWindow(hwnd),
                            );
                        }
                    }
                    Some(Hit::QuickSettings) => {
                        let mut bar = RECT::default();
                        if GetWindowRect(hwnd, &mut bar).is_ok() {
                            crate::quicksettings::toggle(
                                bar,
                                taskbar.config.edge,
                                GetDpiForWindow(hwnd),
                            );
                        }
                    }
                    Some(Hit::TaskView) => crate::taskview::show(),
                    Some(Hit::Language) => crate::input::cycle(),
                    Some(Hit::Clock) => {
                        let mut bar = RECT::default();
                        if GetWindowRect(hwnd, &mut bar).is_ok() {
                            // Windows 11 opens the notification panel (with the
                            // calendar next to it) from the clock.
                            crate::notify::toggle_panel(
                                bar,
                                taskbar.config.edge,
                                GetDpiForWindow(hwnd),
                            );
                        }
                    }
                    None => {}
                }
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            if let Some(taskbar) = state(hwnd) {
                if taskbar.handle_key(wparam.0 as u16) {
                    return LRESULT(0);
                }
            }
            DefWindowProcW(hwnd, message, wparam, lparam)
        }
        // Touch and pen arrive as pointer messages; treat them as a click.
        WM_POINTERDOWN => {
            if let Some(taskbar) = state(hwnd) {
                let x = (wparam.0 & 0xFFFF) as f32;
                let y = ((wparam.0 >> 16) & 0xFFFF) as f32;
                let (dip_x, dip_y) =
                    taskbar.mouse_dips(LPARAM(((y as i32) << 16 | (x as i32 & 0xFFFF)) as isize));
                if let Some(Hit::Group(index)) = taskbar.hit_test(dip_x, dip_y) {
                    taskbar.activate_group(index);
                } else if taskbar.hit_test(dip_x, dip_y) == Some(Hit::Start) {
                    let mut bar = RECT::default();
                    if GetWindowRect(hwnd, &mut bar).is_ok() {
                        crate::launcher::toggle(crate::launcher::Anchor {
                            bar,
                            edge: taskbar.config.edge,
                            dpi: GetDpiForWindow(hwnd),
                        });
                    }
                }
            }
            LRESULT(0)
        }
        WM_SETFOCUS => {
            if let Some(taskbar) = state(hwnd) {
                if taskbar.focused.is_none() {
                    taskbar.focused = Some(0);
                }
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            LRESULT(0)
        }
        WM_KILLFOCUS => {
            if let Some(taskbar) = state(hwnd) {
                taskbar.focused = None;
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            LRESULT(0)
        }
        WM_SIZE => {
            let _ = InvalidateRect(Some(hwnd), None, false);
            LRESULT(0)
        }
        WM_DPICHANGED => {
            if let Some(taskbar) = state(hwnd) {
                taskbar.dpi_hint = ((wparam.0 >> 16) & 0xFFFF).max(96) as f32;
                taskbar.position();
            }
            LRESULT(0)
        }
        WM_DISPLAYCHANGE => {
            // A mode change rebuilds every DXGI swap chain; throw the target away
            // so the repaint below draws into a fresh one.
            if let Some(taskbar) = state(hwnd) {
                taskbar.reset_target();
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            let host = HOST_HWND.load(Ordering::Relaxed);
            if host != 0 {
                let _ = PostMessageW(
                    Some(HWND(host as *mut _)),
                    WM_APP_SYNC_MONITORS,
                    WPARAM(0),
                    LPARAM(0),
                );
            } else if let Some(taskbar) = state(hwnd) {
                taskbar.position();
            }
            LRESULT(0)
        }
        WM_POWERBROADCAST => {
            match wparam.0 {
                // Resuming from sleep is the classic moment for DXGI to hand
                // back a removed device. Waiting for EndDraw to notice would
                // leave the bar black until something else repainted it.
                PBT_APMRESUMEAUTOMATIC | PBT_APMRESUMESUSPEND | PBT_APMRESUMECRITICAL => {
                    if let Some(taskbar) = state(hwnd) {
                        crate::trace::line("taskbar: resume, rebuilding the render target");
                        taskbar.reset_target();
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                    LRESULT(1)
                }
                _ => LRESULT(1),
            }
        }
        WM_DWMCOMPOSITIONCHANGED => {
            if let Some(taskbar) = state(hwnd) {
                taskbar.reset_target();
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_SETTINGCHANGE | WM_THEMECHANGED => {
            crate::theme::refresh_flyout();
            let theme = crate::theme::Theme::effective();
            if let Some(taskbar) = state(hwnd) {
                if theme != taskbar.theme {
                    taskbar.theme = theme;
                    // Brushes hold the old colours; recreate the whole target.
                    taskbar.target = None;
                    taskbar.gdi = None;
                    crate::trace::line(&format!(
                        "taskbar: theme switched to {}",
                        if theme.dark { "dark" } else { "light" }
                    ));
                }
            }
            let _ = InvalidateRect(Some(hwnd), None, false);
            LRESULT(0)
        }
        WM_RBUTTONUP => {
            if let Some(taskbar) = state(hwnd) {
                let (x, y) = taskbar.mouse_dips(lparam);
                match taskbar.hit_test(x, y) {
                    Some(Hit::Group(index)) => taskbar.show_group_menu(index),
                    Some(Hit::Tray(index)) => crate::tray::activate(index, true),
                    Some(Hit::TrayOverflow) => taskbar.show_tray_menu(),
                    Some(Hit::Notifications) => crate::notify::clear(),
                    Some(Hit::QuickSettings) => crate::quicksettings::toggle(
                        {
                            let mut bar = RECT::default();
                            let _ = GetWindowRect(hwnd, &mut bar);
                            bar
                        },
                        taskbar.config.edge,
                        GetDpiForWindow(hwnd),
                    ),
                    Some(Hit::TaskView) => crate::taskview::show(),
                    Some(Hit::Start) => taskbar.show_admin_menu(),
                    Some(Hit::Clock) => taskbar.show_shell_menu(),
                    None => taskbar.show_shell_menu(),
                    Some(Hit::ShowDesktop) | Some(Hit::Search) | Some(Hit::Language) => {}
                }
            }
            LRESULT(0)
        }
        WM_DROPFILES => {
            match state(hwnd) {
                Some(taskbar) => taskbar.handle_drop(HDROP(wparam.0 as *mut _)),
                None => DragFinish(HDROP(wparam.0 as *mut _)),
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            close_all_bars();
            LRESULT(0)
        }
        WM_DESTROY => {
            let pointer = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Taskbar;
            if !pointer.is_null() {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                drop(Box::from_raw(pointer));
            }
            let remaining = BARS.with(|bars| !bars.borrow().is_empty());
            if !remaining {
                PostQuitMessage(0);
            }
            LRESULT(0)
        }
        _ => {
            if let Some(taskbar) = state(hwnd) {
                if message == taskbar.callback_message && wparam.0 as u32 == ABN_POSCHANGED {
                    taskbar.position();
                    return LRESULT(0);
                }
            }
            DefWindowProcW(hwnd, message, wparam, lparam)
        }
    }
}

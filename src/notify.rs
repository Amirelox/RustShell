#![allow(unsafe_op_in_unsafe_fn)]

//! Notification center.
//!
//! Applications already reach us through the tray host: `Shell_NotifyIcon`
//! with `NIF_INFO` is how classic apps raise balloons. Those arrive here,
//! become a toast in the corner and stay in a scrollable history panel.

use std::cell::RefCell;
use std::mem::size_of;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU64, AtomicUsize, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dwm::{
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    BeginPaint, EndPaint, GetMonitorInfoW, InvalidateRect, MONITOR_DEFAULTTONEAREST, MONITORINFO,
    MonitorFromRect, PAINTSTRUCT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{SetFocus, VK_ESCAPE};
use windows::Win32::UI::Shell::{ABE_BOTTOM, ABE_TOP};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

const CLASS_NAME: PCWSTR = w!("RustShellNotifications");
const WINDOW_TITLE: PCWSTR = w!("RustShell Notifications");
const TOAST_CLASS: PCWSTR = w!("RustShellToast");

// Two columns exactly like the Windows 11 notification centre: the list on the
// left, the calendar with the day header and the focus footer on the right.
const PANEL_WIDTH: f32 = 640.0;
const COLUMN_WIDTH: f32 = 300.0;
const COLUMN_GAP: f32 = 16.0;
const DAY_HEADER: f32 = 26.0;
const CALENDAR_HEADER: f32 = 32.0;
const WEEKDAY_ROW: f32 = 20.0;
const CALENDAR_CELL: f32 = 28.0;
const CALENDAR_ROWS: f32 = 6.0;
const FOCUS_FOOTER: f32 = 36.0;
const CALENDAR_HEIGHT: f32 =
    DAY_HEADER + CALENDAR_HEADER + WEEKDAY_ROW + CALENDAR_ROWS * CALENDAR_CELL + FOCUS_FOOTER;
const PANEL_HEADER: f32 = 46.0;
const ENTRY_HEIGHT: f32 = 74.0;
const PANEL_PADDING: f32 = 14.0;
const FOCUS_STEP_MINUTES: i32 = 30;
const MAX_VISIBLE: usize = 5;
const MAX_HISTORY: usize = 40;

const TOAST_WIDTH: f32 = 340.0;
const TOAST_HEIGHT: f32 = 88.0;
const TOAST_TIMER: usize = 1;
const TOAST_LIFETIME: u32 = 6000;
const CLOSE_GUARD_MILLIS: u64 = 300;

const BORDER: D2D1_COLOR_F = D2D1_COLOR_F {
    r: 0.22,
    g: 0.23,
    b: 0.26,
    a: 1.0,
};
const PANEL_BG: D2D1_COLOR_F = D2D1_COLOR_F {
    r: 0.14,
    g: 0.145,
    b: 0.16,
    a: 1.0,
};
const HOVER: D2D1_COLOR_F = D2D1_COLOR_F {
    r: 0.19,
    g: 0.195,
    b: 0.215,
    a: 1.0,
};
const TEXT: D2D1_COLOR_F = D2D1_COLOR_F {
    r: 0.94,
    g: 0.94,
    b: 0.95,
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
const LOCALE: PCWSTR = w!("pl-PL");

const TITLE_EMPTY: &str = "No notifications";

#[derive(Clone, Copy, PartialEq, Eq)]
enum CalendarHit {
    Arrow(i32),
    Day(u32),
    /// Start or stop a focus session.
    FocusToggle,
    /// Add or remove 30 minutes from the focus session length.
    FocusStep(i32),
}

/// Focus session state, shared by the panel and the taskbar.
static FOCUS_UNTIL: AtomicU64 = AtomicU64::new(0);

/// True while a focus (do-not-disturb) session runs.
pub fn focus_active() -> bool {
    let until = FOCUS_UNTIL.load(Ordering::Relaxed);
    until > now_secs()
}

/// Minutes left in the running focus session.
pub fn focus_minutes_left() -> u64 {
    let until = FOCUS_UNTIL.load(Ordering::Relaxed);
    until.saturating_sub(now_secs()).div_ceil(60)
}

/// Ends a running focus session, or starts one of `minutes` minutes.
pub fn toggle_focus(minutes: u64) {
    if focus_active() {
        FOCUS_UNTIL.store(0, Ordering::Relaxed);
        crate::trace::line("notify: focus off");
    } else {
        let until = now_secs() + minutes * 60;
        FOCUS_UNTIL.store(until, Ordering::Relaxed);
        crate::trace::line(&format!("notify: focus on for {minutes} min"));
    }
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

fn current_year() -> i32 {
    crate::calendar::today().0
}

fn current_month() -> u32 {
    crate::calendar::today().1
}
const TITLE_HEADER: &str = "Notifications";
const CLEAR_LABEL: &str = "Clear all";

#[derive(Clone)]
pub struct Entry {
    pub title: String,
    pub body: String,
    pub time: u64,
}

thread_local! {
    static HISTORY: RefCell<Vec<Entry>> = const { RefCell::new(Vec::new()) };
}

static UNREAD: AtomicUsize = AtomicUsize::new(0);
static PANEL_HWND: AtomicIsize = AtomicIsize::new(0);
static TOAST_HWND: AtomicIsize = AtomicIsize::new(0);
static PANEL_VISIBLE: AtomicBool = AtomicBool::new(false);
static PANEL_CLASS: AtomicBool = AtomicBool::new(false);
static TOAST_CLASS_REGISTERED: AtomicBool = AtomicBool::new(false);
static LAST_CLOSED_MS: AtomicUsize = AtomicUsize::new(0);

pub fn unread() -> usize {
    UNREAD.load(Ordering::Relaxed)
}

pub fn count() -> usize {
    HISTORY.with(|history| history.borrow().len())
}

pub fn is_open() -> bool {
    PANEL_VISIBLE.load(Ordering::Relaxed)
}

pub fn entries() -> Vec<Entry> {
    HISTORY.with(|history| history.borrow().clone())
}

pub fn clear() {
    HISTORY.with(|history| history.borrow_mut().clear());
    UNREAD.store(0, Ordering::Relaxed);
    unsafe {
        crate::taskbar::repaint_bars();
        if let Some(hwnd) = existing(&PANEL_HWND) {
            let _ = InvalidateRect(Some(hwnd), None, false);
        }
    }
}

fn now_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

/// Adds a notification to the history and shows a toast.
pub unsafe fn push(title: &str, body: &str) {
    let entry = Entry {
        title: if title.trim().is_empty() {
            "Notification".to_string()
        } else {
            title.trim().to_string()
        },
        body: body.trim().to_string(),
        time: now_seconds(),
    };

    HISTORY.with(|history| {
        let mut history = history.borrow_mut();
        history.insert(0, entry.clone());
        history.truncate(MAX_HISTORY);
    });
    UNREAD.fetch_add(1, Ordering::Relaxed);
    crate::trace::line(&format!("notify: {} — {}", entry.title, entry.body));

    show_toast(&entry);
    crate::taskbar::repaint_bars();
    if let Some(hwnd) = existing(&PANEL_HWND) {
        let _ = InvalidateRect(Some(hwnd), None, false);
    }
}

pub fn relative_time(time: u64) -> String {
    let now = now_seconds();
    let delta = now.saturating_sub(time);
    match delta {
        0..=59 => "now".to_string(),
        60..=3599 => format!("{} min ago", delta / 60),
        3600..=86_399 => format!("{} h ago", delta / 3600),
        86_400..=172_799 => "yesterday".to_string(),
        _ => format!("{} days ago", delta / 86_400),
    }
}

struct Toast {
    hwnd: HWND,
    d2d: ID2D1Factory,
    target: Option<ID2D1HwndRenderTarget>,
    background: Option<ID2D1SolidColorBrush>,
    border: Option<ID2D1SolidColorBrush>,
    text: Option<ID2D1SolidColorBrush>,
    muted: Option<ID2D1SolidColorBrush>,
    accent: Option<ID2D1SolidColorBrush>,
    title_format: IDWriteTextFormat,
    body_format: IDWriteTextFormat,
    time_format: IDWriteTextFormat,
    entry: Entry,
}

impl Toast {
    unsafe fn new(hwnd: HWND) -> windows::core::Result<Self> {
        let (d2d, dwrite) = crate::gfx::factories()?;
        Ok(Self {
            hwnd,
            d2d,
            target: None,
            background: None,
            border: None,
            text: None,
            muted: None,
            accent: None,
            title_format: format(&dwrite, 13.5, DWRITE_FONT_WEIGHT_SEMI_BOLD)?,
            body_format: format(&dwrite, 12.0, DWRITE_FONT_WEIGHT_NORMAL)?,
            time_format: format(&dwrite, 10.5, DWRITE_FONT_WEIGHT_NORMAL)?,
            entry: Entry {
                title: String::new(),
                body: String::new(),
                time: 0,
            },
        })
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
                    usage: D2D1_RENDER_TARGET_USAGE_NONE,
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
                self.text = Some(target.CreateSolidColorBrush(&TEXT, None)?);
                self.muted = Some(target.CreateSolidColorBrush(&MUTED, None)?);
                self.accent =
                    Some(target.CreateSolidColorBrush(&crate::theme::flyout_accent(), None)?);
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
                crate::trace::line("notify: render target lost on resize, rebuilding");
                self.target = None;
            }
            return Err(error);
        }
        Ok(())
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

        if let Some(border) = &self.border {
            let rounded = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: 0.5,
                    top: 0.5,
                    right: size.width - 0.5,
                    bottom: size.height - 0.5,
                },
                radiusX: 10.0,
                radiusY: 10.0,
            };
            target.DrawRoundedRectangle(&rounded, border, 1.0, None);
        }

        if let Some(accent) = &self.accent {
            let stripe = D2D_RECT_F {
                left: 0.0,
                top: 14.0,
                right: 3.0,
                bottom: size.height - 14.0,
            };
            target.FillRectangle(&stripe, accent);
        }

        let title: Vec<u16> = self.entry.title.encode_utf16().collect();
        if let Some(brush) = &self.text {
            target.PushAxisAlignedClip(
                &D2D_RECT_F {
                    left: 0.0,
                    top: 0.0,
                    right: size.width,
                    bottom: size.height,
                },
                D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
            );
            target.DrawText(
                &title,
                &self.title_format,
                &D2D_RECT_F {
                    left: PANEL_PADDING + 4.0,
                    top: 8.0,
                    right: size.width - PANEL_PADDING - 60.0,
                    bottom: 32.0,
                },
                brush,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
                DWRITE_MEASURING_MODE_NATURAL,
            );
            target.PopAxisAlignedClip();
        }

        let time: Vec<u16> = relative_time(self.entry.time).encode_utf16().collect();
        if let Some(brush) = &self.muted {
            target.DrawText(
                &time,
                &self.time_format,
                &D2D_RECT_F {
                    left: size.width - PANEL_PADDING - 60.0,
                    top: 10.0,
                    right: size.width - PANEL_PADDING,
                    bottom: 30.0,
                },
                brush,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }

        let body: Vec<u16> = self.entry.body.encode_utf16().collect();
        if let Some(brush) = &self.muted {
            target.PushAxisAlignedClip(
                &D2D_RECT_F {
                    left: 0.0,
                    top: 0.0,
                    right: size.width,
                    bottom: size.height,
                },
                D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
            );
            target.DrawText(
                &body,
                &self.body_format,
                &D2D_RECT_F {
                    left: PANEL_PADDING + 4.0,
                    top: 34.0,
                    right: size.width - PANEL_PADDING,
                    bottom: size.height - 10.0,
                },
                brush,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
                DWRITE_MEASURING_MODE_NATURAL,
            );
            target.PopAxisAlignedClip();
        }

        if crate::gfx::end_frame(&target) {
            crate::trace::line("notify: display device lost, rebuilding target");
            self.target = None;
        }
    }
}

struct Panel {
    hwnd: HWND,
    d2d: ID2D1Factory,
    target: Option<ID2D1HwndRenderTarget>,
    background: Option<ID2D1SolidColorBrush>,
    border: Option<ID2D1SolidColorBrush>,
    panel: Option<ID2D1SolidColorBrush>,
    hover: Option<ID2D1SolidColorBrush>,
    text: Option<ID2D1SolidColorBrush>,
    muted: Option<ID2D1SolidColorBrush>,
    accent: Option<ID2D1SolidColorBrush>,
    header_format: IDWriteTextFormat,
    title_format: IDWriteTextFormat,
    body_format: IDWriteTextFormat,
    time_format: IDWriteTextFormat,
    hint_format: IDWriteTextFormat,
    hovered_clear: bool,
    view_year: i32,
    view_month: u32,
    hovered_day: Option<u32>,
    hovered_month_arrow: Option<i32>,
    hovered_focus: Option<&'static str>,
    focus_minutes: u64,
    anchor: RECT,
    edge: u32,
    dpi: u32,
}

impl Panel {
    unsafe fn new(hwnd: HWND) -> windows::core::Result<Self> {
        let (d2d, dwrite) = crate::gfx::factories()?;
        Ok(Self {
            hwnd,
            d2d,
            target: None,
            background: None,
            border: None,
            panel: None,
            hover: None,
            text: None,
            muted: None,
            accent: None,
            header_format: format(&dwrite, 15.0, DWRITE_FONT_WEIGHT_SEMI_BOLD)?,
            title_format: format(&dwrite, 12.5, DWRITE_FONT_WEIGHT_SEMI_BOLD)?,
            body_format: format(&dwrite, 11.5, DWRITE_FONT_WEIGHT_NORMAL)?,
            time_format: format(&dwrite, 10.0, DWRITE_FONT_WEIGHT_NORMAL)?,
            hint_format: format(&dwrite, 12.5, DWRITE_FONT_WEIGHT_NORMAL)?,
            hovered_clear: false,
            view_year: current_year(),
            view_month: current_month(),
            hovered_day: None,
            hovered_month_arrow: None,
            hovered_focus: None,
            focus_minutes: FOCUS_STEP_MINUTES as u64 * 2,
            anchor: RECT::default(),
            edge: ABE_BOTTOM,
            dpi: 96,
        })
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
                    usage: D2D1_RENDER_TARGET_USAGE_NONE,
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
                self.panel = Some(target.CreateSolidColorBrush(&PANEL_BG, None)?);
                self.hover = Some(target.CreateSolidColorBrush(&HOVER, None)?);
                self.text = Some(target.CreateSolidColorBrush(&TEXT, None)?);
                self.muted = Some(target.CreateSolidColorBrush(&MUTED, None)?);
                self.accent =
                    Some(target.CreateSolidColorBrush(&crate::theme::flyout_accent(), None)?);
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
                crate::trace::line("notify: render target lost on resize, rebuilding");
                self.target = None;
            }
            return Err(error);
        }
        Ok(())
    }

    fn height_dips(&self) -> f32 {
        let shown = count().clamp(1, MAX_VISIBLE) as f32;
        let list = shown * ENTRY_HEIGHT;
        PANEL_HEADER + list.max(CALENDAR_HEIGHT) + PANEL_PADDING
    }

    /// Left column (notifications) and right column (calendar).
    fn columns(&self, size: D2D_SIZE_F) -> (D2D_RECT_F, D2D_RECT_F) {
        let left = D2D_RECT_F {
            left: PANEL_PADDING,
            top: PANEL_HEADER,
            right: PANEL_PADDING + COLUMN_WIDTH,
            bottom: size.height - PANEL_PADDING,
        };
        let right = D2D_RECT_F {
            left: left.right + COLUMN_GAP,
            top: PANEL_HEADER,
            right: size.width - PANEL_PADDING,
            bottom: size.height - PANEL_PADDING,
        };
        (left, right)
    }

    unsafe fn place(&mut self) {
        let scale = self.dpi.max(96) as f32 / 96.0;
        let width = (PANEL_WIDTH * scale).round() as i32;
        let height = (self.height_dips() * scale).round() as i32;
        let gap = (8.0 * scale).round() as i32;

        let monitor = MonitorFromRect(&self.anchor, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !GetMonitorInfoW(monitor, &mut info).as_bool() {
            return;
        }
        let work = info.rcWork;

        let x = (self.anchor.right - width)
            .max(work.left)
            .min(work.right - width);
        let y = if self.edge == ABE_TOP {
            self.anchor.bottom + gap
        } else {
            self.anchor.top - height - gap
        };
        let y = y.max(work.top).min(work.bottom - height);

        let _ = SetWindowPos(
            self.hwnd,
            Some(HWND_TOPMOST),
            x,
            y,
            width,
            height,
            SWP_NOACTIVATE,
        );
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

    /// Calendar below the notification list, like the Windows 11 flyout.
    /// Calendar column: day header, month with arrows, weekday row, the grid
    /// and the focus footer — the contents of the Windows 11 panel.
    unsafe fn draw_calendar(&self, target: &ID2D1HwndRenderTarget, size: D2D_SIZE_F) {
        let (_, column) = self.columns(size);
        let left = column.left;
        let right = column.right;
        let cell_width = (right - left) / 7.0;

        let (year, month, day) = crate::calendar::today();
        let day_label: Vec<u16> = crate::calendar::long_date(year, month, day)
            .encode_utf16()
            .collect();
        if let Some(brush) = self.text.as_ref() {
            target.DrawText(
                &day_label,
                &self.title_format,
                &D2D_RECT_F {
                    left,
                    top: column.top,
                    right,
                    bottom: column.top + DAY_HEADER,
                },
                brush,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }

        let month_top = column.top + DAY_HEADER;
        let header: Vec<u16> = format!(
            "{} {}",
            crate::calendar::month_name(self.view_month),
            self.view_year
        )
        .encode_utf16()
        .collect();
        if let Some(brush) = self.text.as_ref() {
            target.DrawText(
                &header,
                &self.header_format,
                &D2D_RECT_F {
                    left: left + 30.0,
                    top: month_top,
                    right: right - 30.0,
                    bottom: month_top + CALENDAR_HEADER,
                },
                brush,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }

        for (direction, x) in [(-1.0f32, left), (1.0, right - 26.0)] {
            if self.hovered_month_arrow == Some(direction as i32) {
                if let Some(hover) = self.hover.as_ref() {
                    let rounded = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: x,
                            top: month_top + 2.0,
                            right: x + 26.0,
                            bottom: month_top + CALENDAR_HEADER - 2.0,
                        },
                        radiusX: 6.0,
                        radiusY: 6.0,
                    };
                    target.FillRoundedRectangle(&rounded, hover);
                }
            }
            let glyph: Vec<u16> = if direction < 0.0 {
                "\u{2039}".encode_utf16().collect()
            } else {
                "\u{203A}".encode_utf16().collect()
            };
            if let Some(brush) = self.muted.as_ref() {
                target.DrawText(
                    &glyph,
                    &self.header_format,
                    &D2D_RECT_F {
                        left: x,
                        top: month_top,
                        right: x + 26.0,
                        bottom: month_top + CALENDAR_HEADER,
                    },
                    brush,
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }
        }

        let weekday_top = month_top + CALENDAR_HEADER;
        for (index, label) in crate::calendar::WEEKDAYS_SHORT.iter().enumerate() {
            let glyphs: Vec<u16> = label.encode_utf16().collect();
            if let Some(brush) = self.muted.as_ref() {
                target.DrawText(
                    &glyphs,
                    &self.time_format,
                    &D2D_RECT_F {
                        left: left + index as f32 * cell_width,
                        top: weekday_top,
                        right: left + (index + 1) as f32 * cell_width,
                        bottom: weekday_top + WEEKDAY_ROW,
                    },
                    brush,
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }
        }

        let grid_top = weekday_top + WEEKDAY_ROW;
        let first = crate::calendar::days_from_civil(self.view_year, self.view_month, 1);
        let offset = crate::calendar::weekday(first) as u32;
        let total = crate::calendar::days_in_month(self.view_year, self.view_month);
        let is_current = year == self.view_year && month == self.view_month;

        for slot in 0..42u32 {
            let day_number = slot as i32 - offset as i32 + 1;
            if day_number < 1 || day_number as u32 > total {
                continue;
            }
            let day_number = day_number as u32;
            let row = (slot / 7) as f32;
            let cell = (slot % 7) as f32;
            let rect = D2D_RECT_F {
                left: left + cell * cell_width + 2.0,
                top: grid_top + row * CALENDAR_CELL,
                right: left + (cell + 1.0) * cell_width - 2.0,
                bottom: grid_top + (row + 1.0) * CALENDAR_CELL,
            };
            let is_today = is_current && day_number == day;
            if is_today {
                if let Some(accent) = self.accent.as_ref() {
                    let rounded = D2D1_ROUNDED_RECT {
                        rect,
                        radiusX: 6.0,
                        radiusY: 6.0,
                    };
                    target.FillRoundedRectangle(&rounded, accent);
                }
            } else if self.hovered_day == Some(day_number) {
                if let Some(hover) = self.hover.as_ref() {
                    let rounded = D2D1_ROUNDED_RECT {
                        rect,
                        radiusX: 6.0,
                        radiusY: 6.0,
                    };
                    target.FillRoundedRectangle(&rounded, hover);
                }
            }
            let glyphs: Vec<u16> = day_number.to_string().encode_utf16().collect();
            let brush = if is_today {
                self.background.as_ref()
            } else {
                self.text.as_ref()
            };
            if let Some(brush) = brush {
                target.DrawText(
                    &glyphs,
                    &self.time_format,
                    &rect,
                    brush,
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }
        }

        let footer = focus_rect(size);
        if focus_active() {
            let mut label = String::from("Focus active");
            label.push(' ');
            label.push('\u{2022}');
            label.push_str(&format!(" {} min ", focus_minutes_left()));
            label.push('\u{2014}');
            label.push_str(" click to stop");
            let units: Vec<u16> = label.encode_utf16().collect();
            if let Some(brush) = self.accent.as_ref() {
                target.DrawText(
                    &units,
                    &self.time_format,
                    &footer,
                    brush,
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }
        } else {
            for (glyph, rect) in [
                ("\u{2212}", focus_minus_rect(size)),
                ("+", focus_plus_rect(size)),
            ] {
                let hovered = self.hovered_focus == Some(glyph);
                if hovered && let Some(hover) = self.hover.as_ref() {
                    let rounded = D2D1_ROUNDED_RECT {
                        rect,
                        radiusX: 6.0,
                        radiusY: 6.0,
                    };
                    target.FillRoundedRectangle(&rounded, hover);
                }
                let glyphs: Vec<u16> = glyph.encode_utf16().collect();
                if let Some(brush) = self.muted.as_ref() {
                    target.DrawText(
                        &glyphs,
                        &self.header_format,
                        &rect,
                        brush,
                        D2D1_DRAW_TEXT_OPTIONS_NONE,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
            }
            let label: Vec<u16> = format!("Focus {} min", self.focus_minutes)
                .encode_utf16()
                .collect();
            if let Some(brush) = self.muted.as_ref() {
                target.DrawText(
                    &label,
                    &self.time_format,
                    &D2D_RECT_F {
                        left: footer.left + 34.0,
                        top: footer.top,
                        right: footer.right - 34.0,
                        bottom: footer.bottom,
                    },
                    brush,
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }
        }
    }

    fn calendar_hit(&self, size: D2D_SIZE_F, x: f32, y: f32) -> Option<CalendarHit> {
        let (_, column) = self.columns(size);
        if x < column.left || x > column.right || y < column.top {
            return None;
        }
        let left = column.left;
        let right = column.right;
        let cell_width = (right - left) / 7.0;
        let month_top = column.top + DAY_HEADER;

        let footer = focus_rect(size);
        if y >= footer.top {
            if crate::notify::focus_active() {
                return Some(CalendarHit::FocusToggle);
            }
            if contains(focus_minus_rect(size), x, y) {
                return Some(CalendarHit::FocusStep(-1));
            }
            if contains(focus_plus_rect(size), x, y) {
                return Some(CalendarHit::FocusStep(1));
            }
            if contains(footer, x, y) {
                return Some(CalendarHit::FocusToggle);
            }
            return None;
        }

        if y < month_top + CALENDAR_HEADER && y >= month_top {
            if x >= left && x < left + 30.0 {
                return Some(CalendarHit::Arrow(-1));
            }
            if x >= right - 30.0 && x <= right {
                return Some(CalendarHit::Arrow(1));
            }
            return None;
        }

        let grid_top = month_top + CALENDAR_HEADER + WEEKDAY_ROW;
        if y < grid_top {
            return None;
        }
        let row = ((y - grid_top) / CALENDAR_CELL) as usize;
        let cell = ((x - left) / cell_width) as usize;
        if row >= CALENDAR_ROWS as usize || cell >= 7 {
            return None;
        }
        let first = crate::calendar::days_from_civil(self.view_year, self.view_month, 1);
        let offset = crate::calendar::weekday(first) as i32;
        let day = (row * 7 + cell) as i32 - offset + 1;
        let total = crate::calendar::days_in_month(self.view_year, self.view_month) as i32;
        (day >= 1 && day <= total).then_some(CalendarHit::Day(day as u32))
    }

    fn shift_month(&mut self, delta: i32) {
        let total = self.view_year * 12 + self.view_month as i32 - 1 + delta;
        self.view_year = total.div_euclid(12);
        self.view_month = total.rem_euclid(12) as u32 + 1;
        self.hovered_day = None;
    }

    unsafe fn draw(&mut self) {
        let Some(target) = self.target.clone() else {
            return;
        };
        target.BeginDraw();
        target.Clear(Some(&crate::theme::flyout()));
        let size = target.GetSize();

        if let Some(border) = &self.border {
            let rounded = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: 0.5,
                    top: 0.5,
                    right: size.width - 0.5,
                    bottom: size.height - 0.5,
                },
                radiusX: 10.0,
                radiusY: 10.0,
            };
            target.DrawRoundedRectangle(&rounded, border, 1.0, None);
        }

        let (list_column, calendar_column) = self.columns(size);
        let header: Vec<u16> = TITLE_HEADER.encode_utf16().collect();
        if let Some(brush) = &self.text {
            target.DrawText(
                &header,
                &self.header_format,
                &D2D_RECT_F {
                    left: list_column.left,
                    top: 6.0,
                    right: list_column.right - 130.0,
                    bottom: PANEL_HEADER,
                },
                brush,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
        let _ = calendar_column;

        let entries = entries();
        let shown: Vec<&Entry> = entries.iter().take(MAX_VISIBLE).collect();

        if shown.is_empty() {
            let hint: Vec<u16> = TITLE_EMPTY.encode_utf16().collect();
            if let Some(brush) = &self.muted {
                target.DrawText(
                    &hint,
                    &self.hint_format,
                    &D2D_RECT_F {
                        left: list_column.left,
                        top: PANEL_HEADER,
                        right: list_column.right,
                        bottom: PANEL_HEADER + ENTRY_HEIGHT,
                    },
                    brush,
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }
        }

        for (index, entry) in shown.iter().enumerate() {
            let top = PANEL_HEADER + index as f32 * ENTRY_HEIGHT;
            let rect = D2D_RECT_F {
                left: list_column.left,
                top,
                right: list_column.right,
                bottom: top + ENTRY_HEIGHT - 4.0,
            };
            if let Some(panel) = &self.panel {
                let rounded = D2D1_ROUNDED_RECT {
                    rect,
                    radiusX: 8.0,
                    radiusY: 8.0,
                };
                target.FillRoundedRectangle(&rounded, panel);
            }
            if let Some(accent) = &self.accent {
                let stripe = D2D_RECT_F {
                    left: rect.left + 10.0,
                    top: rect.top + 12.0,
                    right: rect.left + 13.0,
                    bottom: rect.bottom - 12.0,
                };
                target.FillRectangle(&stripe, accent);
            }

            target.PushAxisAlignedClip(&rect, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);

            let title: Vec<u16> = entry.title.encode_utf16().collect();
            if let Some(brush) = &self.text {
                target.DrawText(
                    &title,
                    &self.title_format,
                    &D2D_RECT_F {
                        left: rect.left + 20.0,
                        top: rect.top + 8.0,
                        right: rect.right - 60.0,
                        bottom: rect.top + 26.0,
                    },
                    brush,
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }

            let time: Vec<u16> = relative_time(entry.time).encode_utf16().collect();
            if let Some(brush) = &self.muted {
                target.DrawText(
                    &time,
                    &self.time_format,
                    &D2D_RECT_F {
                        left: rect.right - 66.0,
                        top: rect.top + 9.0,
                        right: rect.right - 10.0,
                        bottom: rect.top + 26.0,
                    },
                    brush,
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }

            let body: Vec<u16> = entry.body.encode_utf16().collect();
            if let Some(brush) = &self.muted {
                target.DrawText(
                    &body,
                    &self.body_format,
                    &D2D_RECT_F {
                        left: rect.left + 20.0,
                        top: rect.top + 28.0,
                        right: rect.right - 10.0,
                        bottom: rect.bottom - 6.0,
                    },
                    brush,
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }

            target.PopAxisAlignedClip();
        }

        self.draw_calendar(&target, size);

        // "Clear all" lives in the list header, as in Windows 11.
        let footer = clear_rect(size);
        if self.hovered_clear {
            if let Some(hover) = &self.hover {
                let rounded = D2D1_ROUNDED_RECT {
                    rect: footer,
                    radiusX: 8.0,
                    radiusY: 8.0,
                };
                target.FillRoundedRectangle(&rounded, hover);
            }
        }
        let label: Vec<u16> = CLEAR_LABEL.encode_utf16().collect();
        if let Some(brush) = &self.text {
            target.DrawText(
                &label,
                &self.hint_format,
                &footer,
                brush,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }

        if crate::gfx::end_frame(&target) {
            crate::trace::line("notify: display device lost, rebuilding target");
            self.target = None;
        }
    }
}

fn clear_rect(size: D2D_SIZE_F) -> D2D_RECT_F {
    let _ = size;
    D2D_RECT_F {
        left: PANEL_PADDING + COLUMN_WIDTH - 108.0,
        top: 10.0,
        right: PANEL_PADDING + COLUMN_WIDTH,
        bottom: PANEL_HEADER - 6.0,
    }
}

fn existing(slot: &AtomicIsize) -> Option<HWND> {
    let handle = slot.load(Ordering::Relaxed);
    if handle == 0 {
        None
    } else {
        Some(HWND(handle as *mut _))
    }
}

pub unsafe fn toggle_panel(anchor: RECT, edge: u32, dpi: u32) {
    let hwnd = match ensure_panel() {
        Ok(hwnd) => hwnd,
        Err(_) => return,
    };

    if IsWindowVisible(hwnd).as_bool() {
        hide_panel(hwnd);
        return;
    }

    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as usize)
        .unwrap_or(0);
    if now.saturating_sub(LAST_CLOSED_MS.load(Ordering::Relaxed)) < CLOSE_GUARD_MILLIS as usize {
        return;
    }

    if let Some(panel) = state(hwnd) {
        panel.anchor = anchor;
        panel.edge = edge;
        panel.dpi = dpi;
        panel.hovered_clear = false;
        panel.place();
    }

    let _ = ShowWindow(hwnd, SW_SHOW);
    SwitchToThisWindow(hwnd, true);
    let _ = SetForegroundWindow(hwnd);
    let _ = SetFocus(Some(hwnd));
    PANEL_VISIBLE.store(true, Ordering::Relaxed);
    UNREAD.store(0, Ordering::Relaxed);
    crate::taskbar::repaint_bars();
    let _ = InvalidateRect(Some(hwnd), None, false);
}

unsafe fn hide_panel(hwnd: HWND) {
    let _ = ShowWindow(hwnd, SW_HIDE);
    PANEL_VISIBLE.store(false, Ordering::Relaxed);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as usize)
        .unwrap_or(0);
    LAST_CLOSED_MS.store(now, Ordering::Relaxed);
}

unsafe fn ensure_panel() -> windows::core::Result<HWND> {
    if let Some(hwnd) = existing(&PANEL_HWND) {
        return Ok(hwnd);
    }

    let instance = GetModuleHandleW(None)?;
    if !PANEL_CLASS.swap(true, Ordering::Relaxed) {
        let window_class = WNDCLASSW {
            lpfnWndProc: Some(panel_wndproc),
            hInstance: HINSTANCE(instance.0),
            lpszClassName: CLASS_NAME,
            ..Default::default()
        };
        if RegisterClassW(&window_class) == 0 {
            return Err(windows::core::Error::from_thread());
        }
    }

    let hwnd = CreateWindowExW(
        WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
        CLASS_NAME,
        WINDOW_TITLE,
        WS_POPUP,
        0,
        0,
        PANEL_WIDTH as i32,
        200,
        None,
        None,
        Some(HINSTANCE(instance.0)),
        None,
    )?;

    let _ = DwmSetWindowAttribute(
        hwnd,
        DWMWA_WINDOW_CORNER_PREFERENCE,
        &DWMWCP_ROUND as *const _ as *const std::ffi::c_void,
        size_of::<i32>() as u32,
    );

    PANEL_HWND.store(hwnd.0 as isize, Ordering::Relaxed);
    Ok(hwnd)
}

unsafe fn show_toast(entry: &Entry) {
    let Ok(hwnd) = ensure_toast() else {
        return;
    };
    let Some(toast) = toast_state(hwnd) else {
        return;
    };
    toast.entry = entry.clone();
    place_toast(hwnd);
    let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    let _ = SetWindowPos(
        hwnd,
        Some(HWND_TOPMOST),
        0,
        0,
        0,
        0,
        SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
    );
    let _ = InvalidateRect(Some(hwnd), None, false);
    let _ = KillTimer(Some(hwnd), TOAST_TIMER);
    let _ = SetTimer(Some(hwnd), TOAST_TIMER, TOAST_LIFETIME, None);
}

unsafe fn place_toast(hwnd: HWND) {
    // The toast follows the cursor, so its size comes from that monitor's DPI,
    // not from the window DPI (still the primary monitor's at creation).
    let mut cursor = windows::Win32::Foundation::POINT::default();
    let _ = GetCursorPos(&mut cursor);
    let scale = crate::gfx::dpi_at(cursor) / 96.0;
    let width = (TOAST_WIDTH * scale).round() as i32;
    let height = (TOAST_HEIGHT * scale).round() as i32;

    let monitor = windows::Win32::Graphics::Gdi::MonitorFromPoint(cursor, MONITOR_DEFAULTTONEAREST);
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let work = if GetMonitorInfoW(monitor, &mut info).as_bool() {
        info.rcWork
    } else {
        RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        }
    };

    crate::trace::line(&format!(
        "toast: scale={scale} cursor={},{} size={}x{}",
        cursor.x, cursor.y, width, height
    ));
    let margin = (16.0 * scale).round() as i32;
    let _ = SetWindowPos(
        hwnd,
        Some(HWND_TOPMOST),
        work.right - width - margin,
        work.bottom - height - margin,
        width,
        height,
        SWP_NOACTIVATE,
    );
}

unsafe fn ensure_toast() -> windows::core::Result<HWND> {
    if let Some(hwnd) = existing(&TOAST_HWND) {
        return Ok(hwnd);
    }

    let instance = GetModuleHandleW(None)?;
    if !TOAST_CLASS_REGISTERED.swap(true, Ordering::Relaxed) {
        let window_class = WNDCLASSW {
            lpfnWndProc: Some(toast_wndproc),
            hInstance: HINSTANCE(instance.0),
            lpszClassName: TOAST_CLASS,
            ..Default::default()
        };
        if RegisterClassW(&window_class) == 0 {
            return Err(windows::core::Error::from_thread());
        }
    }

    let hwnd = CreateWindowExW(
        WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
        TOAST_CLASS,
        WINDOW_TITLE,
        WS_POPUP,
        0,
        0,
        TOAST_WIDTH as i32,
        TOAST_HEIGHT as i32,
        None,
        None,
        Some(HINSTANCE(instance.0)),
        None,
    )?;

    let _ = DwmSetWindowAttribute(
        hwnd,
        DWMWA_WINDOW_CORNER_PREFERENCE,
        &DWMWCP_ROUND as *const _ as *const std::ffi::c_void,
        size_of::<i32>() as u32,
    );

    TOAST_HWND.store(hwnd.0 as isize, Ordering::Relaxed);
    Ok(hwnd)
}

unsafe fn state(hwnd: HWND) -> Option<&'static mut Panel> {
    let pointer = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Panel;
    if pointer.is_null() {
        None
    } else {
        Some(&mut *pointer)
    }
}

unsafe fn toast_state(hwnd: HWND) -> Option<&'static mut Toast> {
    let pointer = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Toast;
    if pointer.is_null() {
        None
    } else {
        Some(&mut *pointer)
    }
}

unsafe extern "system" fn panel_wndproc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_CREATE => match Panel::new(hwnd) {
            Ok(panel) => {
                let pointer = Box::into_raw(Box::new(panel));
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, pointer as isize);
                LRESULT(0)
            }
            Err(_) => LRESULT(-1),
        },
        WM_PAINT => {
            if let Some(panel) = state(hwnd) {
                panel.paint();
            }
            LRESULT(0)
        }
        WM_SIZE => {
            let _ = InvalidateRect(Some(hwnd), None, false);
            LRESULT(0)
        }
        WM_ACTIVATE => {
            if (wparam.0 & 0xFFFF) as u32 == WA_INACTIVE {
                hide_panel(hwnd);
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            if wparam.0 as u16 == VK_ESCAPE.0 {
                hide_panel(hwnd);
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            if let Some(panel) = state(hwnd) {
                let (x, y) = mouse_dips(hwnd, lparam);
                let size = panel
                    .target
                    .as_ref()
                    .map(|target| target.GetSize())
                    .unwrap_or_default();
                let hovered = size.width > 0.0 && contains(clear_rect(size), x, y);
                if hovered != panel.hovered_clear {
                    panel.hovered_clear = hovered;
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let mut clear_now = false;
            let mut hovered_focus = None;
            if let Some(panel) = state(hwnd) {
                let (x, y) = mouse_dips(hwnd, lparam);
                let size = panel
                    .target
                    .as_ref()
                    .map(|target| target.GetSize())
                    .unwrap_or_default();
                match panel.calendar_hit(size, x, y) {
                    Some(CalendarHit::Arrow(direction)) => {
                        panel.shift_month(direction);
                        panel.place();
                    }
                    Some(CalendarHit::Day(_)) => {}
                    Some(CalendarHit::FocusToggle) => {
                        let minutes = panel.focus_minutes;
                        toggle_focus(minutes);
                    }
                    Some(CalendarHit::FocusStep(direction)) => {
                        let step = FOCUS_STEP_MINUTES as i64 * direction as i64;
                        panel.focus_minutes =
                            (panel.focus_minutes as i64 + step).clamp(30, 480) as u64;
                    }
                    None => {
                        clear_now = size.width > 0.0 && contains(clear_rect(size), x, y);
                        hovered_focus = focus_hover(size, x, y);
                    }
                }
            }
            if let Some(panel) = state(hwnd) {
                panel.hovered_focus = hovered_focus;
                panel.place();
            }
            if clear_now {
                clear();
                if let Some(panel) = state(hwnd) {
                    panel.place();
                }
            }
            let _ = InvalidateRect(Some(hwnd), None, false);
            LRESULT(0)
        }
        WM_DPICHANGED => {
            if let Some(panel) = state(hwnd) {
                panel.dpi = ((wparam.0 >> 16) & 0xFFFF).max(96) as u32;
                panel.place();
            }
            let _ = InvalidateRect(Some(hwnd), None, false);
            LRESULT(0)
        }
        WM_CLOSE => {
            hide_panel(hwnd);
            LRESULT(0)
        }
        WM_DESTROY => {
            let pointer = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Panel;
            if !pointer.is_null() {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                drop(Box::from_raw(pointer));
            }
            PANEL_HWND.store(0, Ordering::Relaxed);
            PANEL_VISIBLE.store(false, Ordering::Relaxed);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, message, wparam, lparam),
    }
}

unsafe extern "system" fn toast_wndproc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_CREATE => match Toast::new(hwnd) {
            Ok(toast) => {
                let pointer = Box::into_raw(Box::new(toast));
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, pointer as isize);
                LRESULT(0)
            }
            Err(_) => LRESULT(-1),
        },
        WM_PAINT => {
            if let Some(toast) = toast_state(hwnd) {
                toast.paint();
            }
            LRESULT(0)
        }
        WM_TIMER => {
            if wparam.0 == TOAST_TIMER {
                let _ = KillTimer(Some(hwnd), TOAST_TIMER);
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let _ = ShowWindow(hwnd, SW_HIDE);
            let panel = existing(&PANEL_HWND);
            if panel.is_none() {
                crate::taskbar::open_notifications();
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            let pointer = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Toast;
            if !pointer.is_null() {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                drop(Box::from_raw(pointer));
            }
            TOAST_HWND.store(0, Ordering::Relaxed);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, message, wparam, lparam),
    }
}

fn mouse_dips(hwnd: HWND, lparam: LPARAM) -> (f32, f32) {
    let packed = lparam.0 as usize;
    let x = (packed & 0xFFFF) as u16 as i16 as f32;
    let y = ((packed >> 16) & 0xFFFF) as u16 as i16 as f32;
    let scale = unsafe { GetDpiForWindow(hwnd).max(96) as f32 } / 96.0;
    (x / scale, y / scale)
}

/// Focus footer of the calendar column.
fn focus_rect(size: D2D_SIZE_F) -> D2D_RECT_F {
    let left = PANEL_PADDING + COLUMN_WIDTH + COLUMN_GAP;
    D2D_RECT_F {
        left,
        top: size.height - PANEL_PADDING - FOCUS_FOOTER,
        right: size.width - PANEL_PADDING,
        bottom: size.height - PANEL_PADDING,
    }
}

fn focus_minus_rect(size: D2D_SIZE_F) -> D2D_RECT_F {
    let footer = focus_rect(size);
    D2D_RECT_F {
        left: footer.left,
        top: footer.top + 4.0,
        right: footer.left + 28.0,
        bottom: footer.bottom - 4.0,
    }
}

fn focus_plus_rect(size: D2D_SIZE_F) -> D2D_RECT_F {
    let footer = focus_rect(size);
    D2D_RECT_F {
        left: footer.right - 28.0,
        top: footer.top + 4.0,
        right: footer.right,
        bottom: footer.bottom - 4.0,
    }
}

/// Which focus control the pointer is over, if any.
fn focus_hover(size: D2D_SIZE_F, x: f32, y: f32) -> Option<&'static str> {
    if focus_active() {
        return contains(focus_rect(size), x, y).then_some("stop");
    }
    if contains(focus_minus_rect(size), x, y) {
        return Some("\u{2212}");
    }
    if contains(focus_plus_rect(size), x, y) {
        return Some("+");
    }
    None
}

fn contains(rect: D2D_RECT_F, x: f32, y: f32) -> bool {
    x >= rect.left && x < rect.right && y >= rect.top && y < rect.bottom
}

unsafe fn format(
    factory: &IDWriteFactory,
    size: f32,
    weight: DWRITE_FONT_WEIGHT,
) -> windows::core::Result<IDWriteTextFormat> {
    let format = factory
        .CreateTextFormat(
            FONT_PRIMARY,
            None::<&IDWriteFontCollection>,
            weight,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            size,
            LOCALE,
        )
        .or_else(|_| {
            factory.CreateTextFormat(
                FONT_FALLBACK,
                None::<&IDWriteFontCollection>,
                weight,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size,
                LOCALE,
            )
        })?;
    format.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING)?;
    format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
    format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
    Ok(format)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_time_buckets() {
        let now = now_seconds();
        assert_eq!(relative_time(now), "now");
        assert_eq!(relative_time(now - 120), "2 min ago");
        assert_eq!(relative_time(now - 7200), "2 h ago");
        assert_eq!(relative_time(now - 90_000), "yesterday");
        assert_eq!(relative_time(now - 3 * 86_400), "3 days ago");
    }

    #[test]
    fn history_is_capped_and_newest_first() {
        clear();
        for index in 0..(MAX_HISTORY + 5) {
            let entry = Entry {
                title: format!("T{index}"),
                body: "b".to_string(),
                time: now_seconds(),
            };
            HISTORY.with(|history| {
                let mut history = history.borrow_mut();
                history.insert(0, entry);
                history.truncate(MAX_HISTORY);
            });
        }
        assert_eq!(count(), MAX_HISTORY);
        assert_eq!(entries()[0].title, format!("T{}", MAX_HISTORY + 4));
        clear();
        assert_eq!(count(), 0);
    }
}

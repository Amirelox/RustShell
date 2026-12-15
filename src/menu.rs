#![allow(unsafe_op_in_unsafe_fn)]

//! Custom Direct2D context menu.
//!
//! A single hidden popup window is reused for every menu. Rows are measured
//! with DirectWrite so the panel is exactly as wide as the longest label.

use std::mem::size_of;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};

use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dwm::{
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    BeginPaint, EndPaint, GetMonitorInfoW, InvalidateRect, MONITOR_DEFAULTTONEAREST, MONITORINFO,
    MonitorFromPoint, PAINTSTRUCT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, SetCapture, SetFocus, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_ESCAPE,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{Interface, PCWSTR, w};

const CLASS_NAME: PCWSTR = w!("RustShellMenu");
const WINDOW_TITLE: PCWSTR = w!("RustShell Menu");
const WM_MOUSELEAVE_MESSAGE: u32 = 0x02A3;

const ITEM_HEIGHT: f32 = 32.0;
const SEPARATOR_HEIGHT: f32 = 9.0;
const PADDING: f32 = 5.0;
const TEXT_PADDING: f32 = 14.0;
const ICON_COLUMN: f32 = 26.0;
const ICON_SIZE: f32 = 16.0;
const MIN_WIDTH: f32 = 190.0;
const MAX_WIDTH: f32 = 420.0;

const BORDER: D2D1_COLOR_F = D2D1_COLOR_F {
    r: 0.24,
    g: 0.25,
    b: 0.28,
    a: 1.0,
};
const HOVER: D2D1_COLOR_F = D2D1_COLOR_F {
    r: 0.20,
    g: 0.21,
    b: 0.24,
    a: 1.0,
};
const TEXT: D2D1_COLOR_F = D2D1_COLOR_F {
    r: 0.94,
    g: 0.94,
    b: 0.95,
    a: 1.0,
};
const MUTED: D2D1_COLOR_F = D2D1_COLOR_F {
    r: 0.55,
    g: 0.57,
    b: 0.61,
    a: 1.0,
};

const FONT_PRIMARY: PCWSTR = w!("Segoe UI Variable Text");
const FONT_FALLBACK: PCWSTR = w!("Segoe UI");
const LOCALE: PCWSTR = w!("pl-PL");

static MENU_HWND: AtomicIsize = AtomicIsize::new(0);
/// Window that had the focus when the menu opened, restored when it closes.
static PREVIOUS_FOREGROUND: AtomicIsize = AtomicIsize::new(0);
static CLASS_REGISTERED: AtomicBool = AtomicBool::new(false);

/// One menu entry. `separator` draws a divider line above the row.
pub struct Item {
    pub label: String,
    pub enabled: bool,
    pub separator: bool,
    pub icon: Option<HICON>,
}

impl Item {
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            enabled: true,
            separator: false,
            icon: None,
        }
    }

    pub fn with_icon(label: impl Into<String>, icon: HICON) -> Self {
        Self {
            label: label.into(),
            enabled: true,
            separator: false,
            icon: Some(icon),
        }
    }

    pub fn disabled(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            enabled: false,
            separator: false,
            icon: None,
        }
    }

    pub fn with_separator(mut self) -> Self {
        self.separator = true;
        self
    }

    pub fn with_separator_first(mut self, separator: bool) -> Self {
        self.separator = separator;
        self
    }
}

struct Row {
    label: Vec<u16>,
    rect: D2D_RECT_F,
    separator_y: Option<f32>,
    enabled: bool,
    icon: Option<HICON>,
}

pub struct Menu {
    hwnd: HWND,
    d2d: ID2D1Factory,
    dwrite: IDWriteFactory,
    target: Option<ID2D1HwndRenderTarget>,
    gdi: Option<ID2D1GdiInteropRenderTarget>,
    background: Option<ID2D1SolidColorBrush>,
    border: Option<ID2D1SolidColorBrush>,
    hover: Option<ID2D1SolidColorBrush>,
    text: Option<ID2D1SolidColorBrush>,
    muted: Option<ID2D1SolidColorBrush>,
    accent: Option<ID2D1SolidColorBrush>,
    format: IDWriteTextFormat,
    rows: Vec<Row>,
    hovered: Option<usize>,
    callback: Option<Box<dyn FnMut(usize)>>,
    tracking_mouse: bool,
    width: f32,
    height: f32,
    anchor: RECT,
    dpi: u32,
    has_icons: bool,
}

impl Menu {
    unsafe fn new(hwnd: HWND) -> windows::core::Result<Self> {
        let (d2d, dwrite) = crate::gfx::factories()?;
        let format = text_format(&dwrite, 13.0)?;
        Ok(Self {
            hwnd,
            d2d,
            dwrite,
            target: None,
            gdi: None,
            background: None,
            border: None,
            hover: None,
            text: None,
            muted: None,
            accent: None,
            format,
            rows: Vec::new(),
            hovered: None,
            callback: None,
            tracking_mouse: false,
            width: MIN_WIDTH,
            height: ITEM_HEIGHT + PADDING * 2.0,
            anchor: RECT::default(),
            dpi: 96,
            has_icons: false,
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
                self.hover = Some(target.CreateSolidColorBrush(&HOVER, None)?);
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
                crate::trace::line("menu: render target lost on resize, rebuilding");
                self.target = None;
            }
            return Err(error);
        }
        Ok(())
    }

    fn measure(&self, text: &[u16]) -> f32 {
        unsafe {
            let Ok(layout) = self
                .dwrite
                .CreateTextLayout(text, &self.format, 10000.0, 100.0)
            else {
                return 0.0;
            };
            let mut metrics = DWRITE_TEXT_METRICS::default();
            if layout.GetMetrics(&mut metrics).is_err() {
                return 0.0;
            }
            metrics.width
        }
    }

    unsafe fn build(&mut self, items: Vec<Item>) {
        let mut widest = 0.0f32;
        let mut rows = Vec::new();
        let mut y = PADDING;
        let mut has_icons = false;
        for (index, item) in items.into_iter().enumerate() {
            let label: Vec<u16> = item.label.encode_utf16().collect();
            widest = widest.max(self.measure(&label));
            has_icons |= item.icon.is_some();
            let separator = item.separator && index > 0;
            let separator_y = if separator {
                y += SEPARATOR_HEIGHT;
                Some(y - SEPARATOR_HEIGHT * 0.5)
            } else {
                None
            };
            rows.push(Row {
                label,
                rect: D2D_RECT_F {
                    left: PADDING,
                    top: y,
                    right: PADDING,
                    bottom: y + ITEM_HEIGHT,
                },
                separator_y,
                enabled: item.enabled,
                icon: item.icon,
            });
            y += ITEM_HEIGHT;
        }

        let icon_column = if has_icons { ICON_COLUMN } else { 0.0 };
        let width = (widest + TEXT_PADDING * 2.0 + icon_column).clamp(MIN_WIDTH, MAX_WIDTH);
        for row in &mut rows {
            row.rect.right = PADDING + width;
        }
        self.rows = rows;
        self.hovered = None;
        self.width = width;
        self.height = y + PADDING;
        self.has_icons = has_icons;
    }

    unsafe fn place(&mut self, anchor: RECT, dpi: u32) {
        self.anchor = anchor;
        self.dpi = dpi;
        let scale = dpi.max(96) as f32 / 96.0;
        let width = (self.width * scale).round() as i32;
        let height = (self.height * scale).round() as i32;
        let gap = (4.0 * scale).round() as i32;

        let monitor = MonitorFromPoint(
            POINT {
                x: anchor.left,
                y: anchor.top,
            },
            MONITOR_DEFAULTTONEAREST,
        );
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

        let mut x = anchor.left;
        let mut y = anchor.top - height - gap;
        if y < work.top {
            y = anchor.bottom + gap;
        }
        x = x.max(work.left).min(work.right - width);
        y = y.max(work.top).min(work.bottom - height);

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
                radiusX: 8.0,
                radiusY: 8.0,
            };
            target.DrawRoundedRectangle(&rounded, border, 1.0, None);
        }

        for (index, row) in self.rows.iter().enumerate() {
            if let Some(y) = row.separator_y {
                if let Some(border) = &self.border {
                    let line = D2D_RECT_F {
                        left: PADDING + 6.0,
                        top: y,
                        right: size.width - PADDING - 6.0,
                        bottom: y + 1.0,
                    };
                    target.FillRectangle(&line, border);
                }
            }

            if self.hovered == Some(index) && row.enabled {
                if let Some(hover) = &self.hover {
                    let rounded = D2D1_ROUNDED_RECT {
                        rect: row.rect,
                        radiusX: 5.0,
                        radiusY: 5.0,
                    };
                    target.FillRoundedRectangle(&rounded, hover);
                }
            }

            let brush = if row.enabled {
                self.text.as_ref()
            } else {
                self.muted.as_ref()
            };
            let Some(brush) = brush else {
                continue;
            };
            let layout = D2D_RECT_F {
                left: row.rect.left + TEXT_PADDING + if self.has_icons { ICON_COLUMN } else { 0.0 },
                top: row.rect.top,
                right: row.rect.right - TEXT_PADDING * 0.5,
                bottom: row.rect.bottom,
            };
            target.PushAxisAlignedClip(&row.rect, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            target.DrawText(
                &row.label,
                &self.format,
                &layout,
                brush,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
                DWRITE_MEASURING_MODE_NATURAL,
            );
            target.PopAxisAlignedClip();
        }

        self.draw_row_icons(&target);

        if crate::gfx::end_frame(&target) {
            crate::trace::line("menu: display device lost, rebuilding target");
            self.target = None;
        }
    }

    unsafe fn draw_row_icons(&self, target: &ID2D1HwndRenderTarget) {
        let _ = target;
        let Some(gdi) = &self.gdi else {
            return;
        };
        let scale = GetDpiForWindow(self.hwnd).max(96) as f32 / 96.0;
        let Ok(hdc) = gdi.GetDC(D2D1_DC_INITIALIZE_MODE_COPY) else {
            return;
        };
        for row in &self.rows {
            let Some(icon) = row.icon else {
                continue;
            };
            let pixels = (ICON_SIZE * scale).round().max(1.0) as i32;
            let x = ((row.rect.left + 9.0) * scale).round() as i32;
            let y =
                (((row.rect.top + row.rect.bottom) * 0.5 - ICON_SIZE * 0.5) * scale).round() as i32;
            let _ = DrawIconEx(hdc, x, y, icon, pixels, pixels, 0, None, DI_NORMAL);
        }
        let _ = gdi.ReleaseDC(None);
    }

    fn row_at(&self, x: f32, y: f32) -> Option<usize> {
        self.rows.iter().position(|row| {
            x >= row.rect.left && x < row.rect.right && y >= row.rect.top && y < row.rect.bottom
        })
    }

    fn mouse_dips(&self, lparam: LPARAM) -> (f32, f32) {
        let packed = lparam.0 as usize;
        let x = (packed & 0xFFFF) as u16 as i16 as f32;
        let y = ((packed >> 16) & 0xFFFF) as u16 as i16 as f32;
        let scale = unsafe { GetDpiForWindow(self.hwnd).max(96) as f32 } / 96.0;
        (x / scale, y / scale)
    }
}

unsafe fn hide(hwnd: HWND) {
    let _ = ReleaseCapture();
    let _ = ShowWindow(hwnd, SW_HIDE);
    // Only take the focus back when nothing else claimed it (picking a window
    // row activates another app, and that must win).
    let previous = PREVIOUS_FOREGROUND.swap(0, Ordering::Relaxed);
    if previous != 0 && GetForegroundWindow() == hwnd {
        let _ = SetForegroundWindow(HWND(previous as *mut _));
    }
    if let Some(menu) = state(hwnd) {
        menu.callback = None;
        menu.rows.clear();
        menu.hovered = None;
    }
}

/// Closes the menu if it is open (used when the taskbar starts another action).
pub unsafe fn close() {
    let hwnd = MENU_HWND.load(Ordering::Relaxed);
    if hwnd != 0 {
        hide(HWND(hwnd as *mut _));
    }
}

/// Shows `items` attached to `anchor` (screen pixels). `callback` receives the
/// index of the chosen row.
pub unsafe fn show(anchor: RECT, dpi: u32, items: Vec<Item>, callback: Box<dyn FnMut(usize)>) {
    // A previous menu may still hold the mouse capture.
    close();
    let hwnd = match ensure_window() {
        Ok(hwnd) => hwnd,
        Err(_) => return,
    };
    let Some(menu) = state(hwnd) else {
        return;
    };

    menu.build(items);
    menu.callback = Some(callback);
    menu.place(anchor, dpi);
    let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    crate::anim::fade_in(hwnd);
    let _ = SetWindowPos(
        hwnd,
        Some(HWND_TOPMOST),
        0,
        0,
        0,
        0,
        SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
    );
    let _ = InvalidateRect(Some(hwnd), None, false);
    // A popup menu takes the focus: that is what lets Esc work and what makes
    // "click on another window" close it through WM_ACTIVATE. The mouse capture
    // stays as the fallback for clicks that do not activate anything.
    let previous = GetForegroundWindow();
    if previous != hwnd && !previous.is_invalid() {
        PREVIOUS_FOREGROUND.store(previous.0 as isize, Ordering::Relaxed);
    }
    let _ = SetForegroundWindow(hwnd);
    let _ = SetFocus(Some(hwnd));
    let _ = SetCapture(hwnd);
}

unsafe fn ensure_window() -> windows::core::Result<HWND> {
    let existing = MENU_HWND.load(Ordering::Relaxed);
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

    let hwnd = CreateWindowExW(
        WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
        CLASS_NAME,
        WINDOW_TITLE,
        WS_POPUP,
        0,
        0,
        10,
        10,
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

    MENU_HWND.store(hwnd.0 as isize, Ordering::Relaxed);
    Ok(hwnd)
}

unsafe fn state(hwnd: HWND) -> Option<&'static mut Menu> {
    let pointer = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Menu;
    if pointer.is_null() {
        None
    } else {
        Some(&mut *pointer)
    }
}

unsafe extern "system" fn wndproc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if crate::anim::handle(hwnd, message, wparam) {
        return LRESULT(0);
    }
    match message {
        WM_CREATE => match Menu::new(hwnd) {
            Ok(menu) => {
                let pointer = Box::into_raw(Box::new(menu));
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, pointer as isize);
                LRESULT(0)
            }
            Err(_) => LRESULT(-1),
        },
        WM_PAINT => {
            if let Some(menu) = state(hwnd) {
                menu.paint();
            }
            LRESULT(0)
        }
        WM_SIZE => {
            let _ = InvalidateRect(Some(hwnd), None, false);
            LRESULT(0)
        }
        WM_DPICHANGED => {
            let new_dpi = ((wparam.0 >> 16) & 0xFFFF).max(96) as u32;
            if let Some(menu) = state(hwnd) {
                if menu.anchor.right > menu.anchor.left {
                    let anchor = menu.anchor;
                    menu.place(anchor, new_dpi);
                } else {
                    crate::gfx::apply_dpi_suggestion(hwnd, lparam);
                }
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_MOUSEMOVE => {
            if let Some(menu) = state(hwnd) {
                let (x, y) = menu.mouse_dips(lparam);
                let hovered = menu.row_at(x, y).filter(|index| menu.rows[*index].enabled);
                if hovered != menu.hovered {
                    menu.hovered = hovered;
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
                if !menu.tracking_mouse {
                    let mut track = TRACKMOUSEEVENT {
                        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    if TrackMouseEvent(&mut track).is_ok() {
                        menu.tracking_mouse = true;
                    }
                }
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE_MESSAGE => {
            if let Some(menu) = state(hwnd) {
                menu.tracking_mouse = false;
                if menu.hovered.take().is_some() {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let mut chosen = None;
            let mut callback = None;
            if let Some(menu) = state(hwnd) {
                let (x, y) = menu.mouse_dips(lparam);
                if let Some(index) = menu.row_at(x, y) {
                    if menu.rows[index].enabled {
                        chosen = Some(index);
                    }
                }
                callback = menu.callback.take();
            }
            hide(hwnd);
            if let (Some(index), Some(mut callback)) = (chosen, callback) {
                callback(index);
            }
            LRESULT(0)
        }
        WM_RBUTTONDOWN | WM_MBUTTONDOWN => {
            hide(hwnd);
            LRESULT(0)
        }
        // The menu is shown without activation, so "click somewhere else" is
        // caught through the mouse capture it takes. Anything that steals the
        // capture (activating another app, a modal dialog) takes the click with
        // it, and without this the menu would stay on screen for ever.
        WM_CAPTURECHANGED => {
            hide(hwnd);
            LRESULT(0)
        }
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            let key = wparam.0 as u16;
            if key == VK_ESCAPE.0 {
                hide(hwnd);
                return LRESULT(0);
            }
            LRESULT(0)
        }
        WM_ACTIVATE => {
            if (wparam.0 & 0xFFFF) as u32 == WA_INACTIVE {
                hide(hwnd);
            }
            LRESULT(0)
        }
        WM_KILLFOCUS => {
            hide(hwnd);
            LRESULT(0)
        }
        WM_CLOSE => {
            hide(hwnd);
            LRESULT(0)
        }
        WM_DESTROY => {
            let pointer = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Menu;
            if !pointer.is_null() {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                drop(Box::from_raw(pointer));
            }
            MENU_HWND.store(0, Ordering::Relaxed);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, message, wparam, lparam),
    }
}

unsafe fn text_format(
    factory: &IDWriteFactory,
    size: f32,
) -> windows::core::Result<IDWriteTextFormat> {
    let format = factory
        .CreateTextFormat(
            FONT_PRIMARY,
            None::<&IDWriteFontCollection>,
            DWRITE_FONT_WEIGHT_NORMAL,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            size,
            LOCALE,
        )
        .or_else(|_| {
            factory.CreateTextFormat(
                FONT_FALLBACK,
                None::<&IDWriteFontCollection>,
                DWRITE_FONT_WEIGHT_NORMAL,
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

#![allow(unsafe_op_in_unsafe_fn)]

use std::cell::Cell;
use std::mem::size_of;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    BeginPaint, EndPaint, GetMonitorInfoW, InvalidateRect, MONITOR_DEFAULTTOPRIMARY, MONITORINFO,
    MonitorFromWindow, PAINTSTRUCT,
};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Shell::{
    ABE_BOTTOM, ABE_LEFT, ABE_RIGHT, ABE_TOP, ABM_NEW, ABM_REMOVE, ABM_SETPOS, ABN_POSCHANGED,
    APPBARDATA, SHAppBarMessage,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

const BASE_HEIGHT_DIPS: f32 = 48.0;
const TIMER_ID: usize = 1;

const BG: D2D1_COLOR_F = D2D1_COLOR_F {
    r: 0.098,
    g: 0.102,
    b: 0.110,
    a: 1.0,
};
const BORDER: D2D1_COLOR_F = D2D1_COLOR_F {
    r: 0.20,
    g: 0.21,
    b: 0.23,
    a: 1.0,
};
const TEXT: D2D1_COLOR_F = D2D1_COLOR_F {
    r: 0.96,
    g: 0.96,
    b: 0.96,
    a: 1.0,
};
const MUTED: D2D1_COLOR_F = D2D1_COLOR_F {
    r: 0.72,
    g: 0.74,
    b: 0.78,
    a: 1.0,
};

const FONT_PRIMARY: PCWSTR = w!("Segoe UI Variable Text");
const FONT_FALLBACK: PCWSTR = w!("Segoe UI");
const LOCALE: PCWSTR = w!("en-US");

#[derive(Clone, Copy, Debug)]
pub struct Config {
    pub edge: u32,
    pub reserve_space: bool,
    pub height_dips: f32,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            edge: ABE_BOTTOM,
            reserve_space: true,
            height_dips: BASE_HEIGHT_DIPS,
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
                _ => {
                    if let Some(value) = arg.strip_prefix("--height=") {
                        if let Ok(height) = value.parse::<f32>() {
                            config.height_dips = height.clamp(24.0, 96.0);
                        }
                    }
                }
            }
        }
        config
    }
}

thread_local! {
    static CONFIG: Cell<Config> = const { Cell::new(Config {
        edge: ABE_BOTTOM,
        reserve_space: true,
        height_dips: BASE_HEIGHT_DIPS,
    }) };
}

pub fn set_config(config: Config) {
    CONFIG.with(|slot| slot.set(config));
}

fn config() -> Config {
    CONFIG.with(|slot| slot.get())
}

pub struct Taskbar {
    hwnd: HWND,
    config: Config,
    d2d: ID2D1Factory,
    target: Option<ID2D1HwndRenderTarget>,
    background: Option<ID2D1SolidColorBrush>,
    border: Option<ID2D1SolidColorBrush>,
    text: Option<ID2D1SolidColorBrush>,
    muted: Option<ID2D1SolidColorBrush>,
    clock_format: IDWriteTextFormat,
    label_format: IDWriteTextFormat,
    callback_message: u32,
    appbar_registered: bool,
    timer: usize,
    last_clock: String,
}

impl Taskbar {
    unsafe fn new(hwnd: HWND, config: Config) -> windows::core::Result<Self> {
        let d2d: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
        let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
        let clock_format = text_format(&dwrite, 14.0, DWRITE_TEXT_ALIGNMENT_TRAILING)?;
        let label_format = text_format(&dwrite, 14.0, DWRITE_TEXT_ALIGNMENT_LEADING)?;

        Ok(Self {
            hwnd,
            config,
            d2d,
            target: None,
            background: None,
            border: None,
            text: None,
            muted: None,
            clock_format,
            label_format,
            callback_message: RegisterWindowMessageW(w!("RustShellTaskbarAppBar")),
            appbar_registered: false,
            timer: 0,
            last_clock: String::new(),
        })
    }

    unsafe fn attach(&mut self) {
        self.last_clock = current_clock();
        self.register_appbar();
        self.position();
        self.timer = SetTimer(Some(self.hwnd), TIMER_ID, 1000, None);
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
    }

    unsafe fn position(&mut self) {
        let Some(_guard) = PositionGuard::enter() else {
            return;
        };
        let dpi = GetDpiForWindow(self.hwnd).max(96) as f32;
        let height = (self.config.height_dips * dpi / 96.0).round().max(24.0) as i32;

        let monitor = MonitorFromWindow(self.hwnd, MONITOR_DEFAULTTOPRIMARY);
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !GetMonitorInfoW(monitor, &mut info).as_bool() {
            return;
        }

        // The work area already excludes every registered appbar, this one
        // included. Add our own strip back so repeated calls stay idempotent.
        let mut base = info.rcWork;
        let mut current = RECT::default();
        let current_rect_known = GetWindowRect(self.hwnd, &mut current).is_ok();
        if current_rect_known {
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

        if self.appbar_registered {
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
            let _ = target.SetDpi(dpi, dpi);
        }
        let _ = InvalidateRect(Some(self.hwnd), None, false);
    }
    unsafe fn ensure_target(&mut self) -> windows::core::Result<()> {
        let dpi = GetDpiForWindow(self.hwnd).max(96) as f32;
        let mut client = RECT::default();
        GetClientRect(self.hwnd, &mut client)?;
        let width = (client.right - client.left).max(1) as u32;
        let height = (client.bottom - client.top).max(1) as u32;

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
                self.background = Some(target.CreateSolidColorBrush(&BG, None)?);
                self.border = Some(target.CreateSolidColorBrush(&BORDER, None)?);
                self.text = Some(target.CreateSolidColorBrush(&TEXT, None)?);
                self.muted = Some(target.CreateSolidColorBrush(&MUTED, None)?);
                self.target = Some(target);
            }
            Some(target) => {
                let size = target.GetPixelSize();
                if size.width != width || size.height != height {
                    target.Resize(&D2D_SIZE_U { width, height })?;
                }
                let _ = target.SetDpi(dpi, dpi);
            }
        }

        Ok(())
    }

    unsafe fn paint(&mut self) {
        let mut paint = PAINTSTRUCT::default();
        let _ = BeginPaint(self.hwnd, &mut paint);
        if self.ensure_target().is_ok() {
            self.draw();
        }
        let _ = EndPaint(self.hwnd, &paint);
    }

    unsafe fn draw(&self) {
        let Some(target) = &self.target else {
            return;
        };

        target.BeginDraw();
        let _ = target.Clear(Some(&BG));

        let size = target.GetSize();
        if let Some(border) = &self.border {
            let line = D2D_RECT_F {
                left: 0.0,
                top: 0.0,
                right: size.width,
                bottom: 1.0,
            };
            let _ = target.FillRectangle(&line, border);
        }

        let middle = (size.width * 0.5).max(1.0);

        if let Some(text) = &self.text {
            let label: Vec<u16> = "RustShell".encode_utf16().collect();
            let layout = D2D_RECT_F {
                left: 16.0,
                top: 0.0,
                right: middle,
                bottom: size.height,
            };
            let _ = target.DrawText(
                &label,
                &self.label_format,
                &layout,
                text,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }

        if let Some(muted) = &self.muted {
            let clock: Vec<u16> = self.last_clock.encode_utf16().collect();
            let layout = D2D_RECT_F {
                left: middle,
                top: 0.0,
                right: (size.width - 16.0).max(middle),
                bottom: size.height,
            };
            let _ = target.DrawText(
                &clock,
                &self.clock_format,
                &layout,
                muted,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }

        let _ = target.EndDraw(None, None);
    }

    fn refresh_clock(&mut self) -> bool {
        let clock = current_clock();
        if clock != self.last_clock {
            self.last_clock = clock;
            true
        } else {
            false
        }
    }
}

impl Drop for Taskbar {
    fn drop(&mut self) {
        unsafe {
            if self.timer != 0 {
                let _ = KillTimer(Some(self.hwnd), TIMER_ID);
                self.timer = 0;
            }
            self.unregister_appbar();
        }
    }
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

thread_local! {
    static POSITIONING: Cell<bool> = const { Cell::new(false) };
}

fn current_clock() -> String {
    let time = unsafe { GetLocalTime() };
    format!("{:02}:{:02}", time.wHour, time.wMinute)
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
            match Taskbar::new(hwnd, configuration) {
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
                    if taskbar.refresh_clock() {
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                }
            }
            LRESULT(0)
        }
        WM_SIZE => {
            let _ = InvalidateRect(Some(hwnd), None, false);
            LRESULT(0)
        }
        WM_DPICHANGED | WM_DISPLAYCHANGE => {
            if let Some(taskbar) = state(hwnd) {
                taskbar.position();
            }
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_RBUTTONUP => {
            let _ = DestroyWindow(hwnd);
            LRESULT(0)
        }
        WM_DESTROY => {
            let pointer = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Taskbar;
            if !pointer.is_null() {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                drop(Box::from_raw(pointer));
            }
            PostQuitMessage(0);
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

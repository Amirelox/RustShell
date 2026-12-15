#![allow(unsafe_op_in_unsafe_fn)]

//! Minimal single line tooltip popup (tray icons, truncated task titles).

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
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, InvalidateRect, PAINTSTRUCT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

const CLASS_NAME: PCWSTR = w!("RustShellTooltip");
const WINDOW_TITLE: PCWSTR = w!("RustShell Tooltip");
const HEIGHT: f32 = 28.0;
const PADDING: f32 = 10.0;
const TIMER_ID: usize = 1;
const LIFETIME_MILLIS: u32 = 6_000;

const BG: D2D1_COLOR_F = D2D1_COLOR_F {
    r: 0.16,
    g: 0.165,
    b: 0.18,
    a: 1.0,
};
const BORDER: D2D1_COLOR_F = D2D1_COLOR_F {
    r: 0.28,
    g: 0.29,
    b: 0.32,
    a: 1.0,
};
const TEXT: D2D1_COLOR_F = D2D1_COLOR_F {
    r: 0.95,
    g: 0.95,
    b: 0.96,
    a: 1.0,
};

const FONT_PRIMARY: PCWSTR = w!("Segoe UI Variable Text");
const FONT_FALLBACK: PCWSTR = w!("Segoe UI");
const LOCALE: PCWSTR = w!("pl-PL");

static TOOLTIP_HWND: AtomicIsize = AtomicIsize::new(0);
static CLASS_REGISTERED: AtomicBool = AtomicBool::new(false);
static VISIBLE: AtomicBool = AtomicBool::new(false);

struct Tooltip {
    hwnd: HWND,
    d2d: ID2D1Factory,
    dwrite: IDWriteFactory,
    target: Option<ID2D1HwndRenderTarget>,
    background: Option<ID2D1SolidColorBrush>,
    border: Option<ID2D1SolidColorBrush>,
    text: Option<ID2D1SolidColorBrush>,
    format: IDWriteTextFormat,
    label: Vec<u16>,
}

impl Tooltip {
    unsafe fn new(hwnd: HWND) -> windows::core::Result<Self> {
        let (d2d, dwrite) = crate::gfx::factories()?;
        let text_format = format(&dwrite)?;
        Ok(Self {
            hwnd,
            d2d,
            dwrite,
            target: None,
            background: None,
            border: None,
            text: None,
            format: text_format,
            label: Vec::new(),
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
                self.background = Some(target.CreateSolidColorBrush(&BG, None)?);
                self.border = Some(target.CreateSolidColorBrush(&BORDER, None)?);
                self.text = Some(target.CreateSolidColorBrush(&TEXT, None)?);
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
                crate::trace::line("tooltip: render target lost on resize, rebuilding");
                self.target = None;
            }
            return Err(error);
        }
        Ok(())
    }

    fn measure(&self) -> f32 {
        unsafe {
            let Ok(layout) = self
                .dwrite
                .CreateTextLayout(&self.label, &self.format, 4000.0, 100.0)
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
        target.Clear(Some(&BG));
        let size = target.GetSize();

        if let Some(border) = &self.border {
            let rounded = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: 0.5,
                    top: 0.5,
                    right: size.width - 0.5,
                    bottom: size.height - 0.5,
                },
                radiusX: 6.0,
                radiusY: 6.0,
            };
            target.DrawRoundedRectangle(&rounded, border, 1.0, None);
        }

        if let Some(brush) = &self.text {
            let layout = D2D_RECT_F {
                left: PADDING,
                top: 0.0,
                right: (size.width - PADDING).max(PADDING),
                bottom: size.height,
            };
            target.DrawText(
                &self.label,
                &self.format,
                &layout,
                brush,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }

        if crate::gfx::end_frame(&target) {
            crate::trace::line("tooltip: display device lost, rebuilding target");
            self.target = None;
        }
    }
}

pub unsafe fn show(label: &str) {
    if label.is_empty() {
        hide();
        return;
    }
    let Ok(hwnd) = ensure_window() else {
        return;
    };
    let Some(tooltip) = state(hwnd) else {
        return;
    };

    tooltip.label = label.encode_utf16().collect();
    let mut cursor = POINT::default();
    let _ = GetCursorPos(&mut cursor);
    let scale = (crate::gfx::dpi_at(cursor) / 96.0).max(1.0);
    let width = ((tooltip.measure() + PADDING * 2.0) * scale).round() as i32;
    let height = (HEIGHT * scale).round() as i32;

    let mut cursor = POINT::default();
    let _ = GetCursorPos(&mut cursor);
    let work = crate::gfx::work_area_at(cursor);

    let gap = (10.0 * scale).round() as i32;
    let x = (cursor.x + gap).min(work.right - width).max(work.left);
    let y = (cursor.y - height - gap).max(work.top);

    let _ = SetWindowPos(
        hwnd,
        Some(HWND_TOPMOST),
        x,
        y,
        width,
        height,
        SWP_NOACTIVATE,
    );
    let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    let _ = InvalidateRect(Some(hwnd), None, false);
    VISIBLE.store(true, Ordering::Relaxed);
}

pub unsafe fn hide() {
    let handle = TOOLTIP_HWND.load(Ordering::Relaxed);
    if handle == 0 {
        return;
    }
    if IsWindowVisible(HWND(handle as *mut _)).as_bool() {
        let _ = ShowWindow(HWND(handle as *mut _), SW_HIDE);
    }
    VISIBLE.store(false, Ordering::Relaxed);
}

unsafe fn ensure_window() -> windows::core::Result<HWND> {
    let existing = TOOLTIP_HWND.load(Ordering::Relaxed);
    if existing != 0 {
        return Ok(HWND(existing as *mut _));
    }

    let instance = GetModuleHandleW(None)?;
    if !CLASS_REGISTERED.swap(true, Ordering::Relaxed) {
        let window_class = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: HINSTANCE(instance.0),
            lpszClassName: CLASS_NAME,
            ..Default::default()
        };
        if RegisterClassW(&window_class) == 0 {
            return Err(windows::core::Error::from_thread());
        }
    }

    let hwnd = CreateWindowExW(
        WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT,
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

    TOOLTIP_HWND.store(hwnd.0 as isize, Ordering::Relaxed);
    Ok(hwnd)
}

unsafe fn state(hwnd: HWND) -> Option<&'static mut Tooltip> {
    let pointer = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Tooltip;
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
    match message {
        WM_CREATE => match Tooltip::new(hwnd) {
            Ok(tooltip) => {
                let pointer = Box::into_raw(Box::new(tooltip));
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, pointer as isize);
                LRESULT(0)
            }
            Err(_) => LRESULT(-1),
        },
        WM_PAINT => {
            if let Some(tooltip) = state(hwnd) {
                tooltip.paint();
            }
            LRESULT(0)
        }
        WM_TIMER => {
            if wparam.0 == TIMER_ID {
                let _ = KillTimer(Some(hwnd), TIMER_ID);
                let _ = ShowWindow(hwnd, SW_HIDE);
                VISIBLE.store(false, Ordering::Relaxed);
            }
            LRESULT(0)
        }
        WM_DPICHANGED => {
            crate::gfx::apply_dpi_suggestion(hwnd, lparam);
            let _ = InvalidateRect(Some(hwnd), None, false);
            LRESULT(0)
        }
        WM_DESTROY => {
            let pointer = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Tooltip;
            if !pointer.is_null() {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                drop(Box::from_raw(pointer));
            }
            TOOLTIP_HWND.store(0, Ordering::Relaxed);
            VISIBLE.store(false, Ordering::Relaxed);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, message, wparam, lparam),
    }
}

/// Shows the tooltip and (re)arms the auto hide timer.
pub unsafe fn show_timed(label: &str) {
    show(label);
    let handle = TOOLTIP_HWND.load(Ordering::Relaxed);
    if handle != 0 {
        let hwnd = HWND(handle as *mut _);
        let _ = KillTimer(Some(hwnd), TIMER_ID);
        let _ = SetTimer(Some(hwnd), TIMER_ID, LIFETIME_MILLIS, None);
    }
}

unsafe fn format(factory: &IDWriteFactory) -> windows::core::Result<IDWriteTextFormat> {
    let format = factory
        .CreateTextFormat(
            FONT_PRIMARY,
            None::<&IDWriteFontCollection>,
            DWRITE_FONT_WEIGHT_NORMAL,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            12.0,
            LOCALE,
        )
        .or_else(|_| {
            factory.CreateTextFormat(
                FONT_FALLBACK,
                None::<&IDWriteFontCollection>,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                12.0,
                LOCALE,
            )
        })?;
    format.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
    format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
    format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
    Ok(format)
}

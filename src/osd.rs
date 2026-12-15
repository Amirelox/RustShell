#![allow(unsafe_op_in_unsafe_fn)]

//! On-screen display for volume and brightness.
//!
//! A single small always-on-top window is reused; media keys are grabbed with
//! `RegisterHotKey` and handled here, which is what a shell does instead of
//! letting the keys fall through to nothing.

use std::mem::size_of;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};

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
    MonitorFromPoint, PAINTSTRUCT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, RegisterHotKey, VK_DOWN, VK_UP, VK_VOLUME_DOWN,
    VK_VOLUME_MUTE, VK_VOLUME_UP,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

const CLASS_NAME: PCWSTR = w!("RustShellOsd");
const WINDOW_TITLE: PCWSTR = w!("RustShell OSD");
const HOTKEY_CLASS: PCWSTR = w!("RustShellHotkeys");
const HOTKEY_TITLE: PCWSTR = w!("RustShell Hotkeys");

const WIDTH: f32 = 320.0;
const HEIGHT: f32 = 78.0;
const PADDING: f32 = 16.0;
const BAR_HEIGHT: f32 = 6.0;
const TIMER_ID: usize = 1;
const LIFETIME_MILLIS: u32 = 1600;
const VOLUME_STEP: i32 = 2;

const HOTKEY_VOLUME_UP: i32 = 1;
const HOTKEY_VOLUME_DOWN: i32 = 2;
const HOTKEY_VOLUME_MUTE: i32 = 3;
const HOTKEY_BRIGHTNESS_UP: i32 = 4;
const HOTKEY_BRIGHTNESS_DOWN: i32 = 5;

const BG: D2D1_COLOR_F = D2D1_COLOR_F {
    r: 0.098,
    g: 0.102,
    b: 0.118,
    a: 0.97,
};
const BORDER: D2D1_COLOR_F = D2D1_COLOR_F {
    r: 0.24,
    g: 0.25,
    b: 0.28,
    a: 1.0,
};
const TRACK: D2D1_COLOR_F = D2D1_COLOR_F {
    r: 0.22,
    g: 0.23,
    b: 0.26,
    a: 1.0,
};
const TEXT: D2D1_COLOR_F = D2D1_COLOR_F {
    r: 0.95,
    g: 0.95,
    b: 0.96,
    a: 1.0,
};
const MUTED: D2D1_COLOR_F = D2D1_COLOR_F {
    r: 0.66,
    g: 0.68,
    b: 0.72,
    a: 1.0,
};
const ACCENT: D2D1_COLOR_F = D2D1_COLOR_F {
    r: 0.30,
    g: 0.76,
    b: 1.0,
    a: 1.0,
};
const WARN: D2D1_COLOR_F = D2D1_COLOR_F {
    r: 0.98,
    g: 0.45,
    b: 0.45,
    a: 1.0,
};

const FONT_PRIMARY: PCWSTR = w!("Segoe UI Variable Text");
const FONT_FALLBACK: PCWSTR = w!("Segoe UI");
const FONT_GLYPHS: PCWSTR = w!("Segoe MDL2 Assets");
const LOCALE: PCWSTR = w!("pl-PL");

const GLYPH_VOLUME: &str = "\u{E767}";
const GLYPH_MUTE: &str = "\u{E74F}";
const GLYPH_BRIGHTNESS: &str = "\u{E706}";

static OSD_HWND: AtomicIsize = AtomicIsize::new(0);
static HOTKEY_HWND: AtomicIsize = AtomicIsize::new(0);
static CLASS_REGISTERED: AtomicBool = AtomicBool::new(false);
static HOTKEY_CLASS_REGISTERED: AtomicBool = AtomicBool::new(false);
static HOTKEYS_INSTALLED: AtomicBool = AtomicBool::new(false);

#[allow(dead_code)]
pub fn is_visible() -> bool {
    let handle = OSD_HWND.load(Ordering::Relaxed);
    handle != 0 && unsafe { IsWindowVisible(HWND(handle as *mut _)).as_bool() }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Volume { muted: bool },
    Brightness,
}

struct Osd {
    hwnd: HWND,
    d2d: ID2D1Factory,
    target: Option<ID2D1HwndRenderTarget>,
    background: Option<ID2D1SolidColorBrush>,
    border: Option<ID2D1SolidColorBrush>,
    track: Option<ID2D1SolidColorBrush>,
    text: Option<ID2D1SolidColorBrush>,
    muted: Option<ID2D1SolidColorBrush>,
    accent: Option<ID2D1SolidColorBrush>,
    warn: Option<ID2D1SolidColorBrush>,
    label_format: IDWriteTextFormat,
    value_format: IDWriteTextFormat,
    glyph_format: IDWriteTextFormat,
    kind: Kind,
    percent: u32,
    active: bool,
}

impl Osd {
    unsafe fn new(hwnd: HWND) -> windows::core::Result<Self> {
        let (d2d, dwrite) = crate::gfx::factories()?;
        Ok(Self {
            hwnd,
            d2d,
            target: None,
            background: None,
            border: None,
            track: None,
            text: None,
            muted: None,
            accent: None,
            warn: None,
            label_format: format(&dwrite, FONT_PRIMARY, 12.5, DWRITE_TEXT_ALIGNMENT_LEADING)?,
            value_format: format(&dwrite, FONT_PRIMARY, 18.0, DWRITE_TEXT_ALIGNMENT_TRAILING)?,
            glyph_format: format(&dwrite, FONT_GLYPHS, 22.0, DWRITE_TEXT_ALIGNMENT_CENTER)?,
            kind: Kind::Volume { muted: false },
            percent: 0,
            active: false,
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
                self.track = Some(target.CreateSolidColorBrush(&TRACK, None)?);
                self.text = Some(target.CreateSolidColorBrush(&TEXT, None)?);
                self.muted = Some(target.CreateSolidColorBrush(&MUTED, None)?);
                self.accent = Some(target.CreateSolidColorBrush(&ACCENT, None)?);
                self.warn = Some(target.CreateSolidColorBrush(&WARN, None)?);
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
                crate::trace::line("osd: render target lost on resize, rebuilding");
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
                radiusX: 10.0,
                radiusY: 10.0,
            };
            target.DrawRoundedRectangle(&rounded, border, 1.0, None);
        }

        let muted = matches!(self.kind, Kind::Volume { muted: true });
        let glyph = match self.kind {
            Kind::Volume { muted: true } => GLYPH_MUTE,
            Kind::Volume { muted: false } => GLYPH_VOLUME,
            Kind::Brightness => GLYPH_BRIGHTNESS,
        };
        let label = match self.kind {
            Kind::Volume { .. } => "Volume",
            Kind::Brightness => "Brightness",
        };

        let glyph_rect = D2D_RECT_F {
            left: PADDING - 4.0,
            top: 8.0,
            right: PADDING + 32.0,
            bottom: 44.0,
        };
        let glyph_glyphs: Vec<u16> = glyph.encode_utf16().collect();
        let glyph_brush = if muted {
            self.warn.as_ref()
        } else {
            self.text.as_ref()
        };
        if let Some(brush) = glyph_brush {
            target.DrawText(
                &glyph_glyphs,
                &self.glyph_format,
                &glyph_rect,
                brush,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }

        let label_glyphs: Vec<u16> = label.encode_utf16().collect();
        if let Some(brush) = &self.muted {
            target.DrawText(
                &label_glyphs,
                &self.label_format,
                &D2D_RECT_F {
                    left: PADDING + 38.0,
                    top: 6.0,
                    right: size.width - PADDING - 60.0,
                    bottom: 30.0,
                },
                brush,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }

        let value_text = if muted {
            "Wyciszono".to_string()
        } else {
            format!("{}%", self.percent)
        };
        let value_glyphs: Vec<u16> = value_text.encode_utf16().collect();
        let value_brush = if muted {
            self.warn.as_ref()
        } else {
            self.text.as_ref()
        };
        if let Some(brush) = value_brush {
            target.DrawText(
                &value_glyphs,
                &self.value_format,
                &D2D_RECT_F {
                    left: size.width - PADDING - 110.0,
                    top: 2.0,
                    right: size.width - PADDING,
                    bottom: 34.0,
                },
                brush,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }

        let track_rect = D2D_RECT_F {
            left: PADDING + 38.0,
            top: size.height - PADDING - BAR_HEIGHT + 6.0,
            right: size.width - PADDING,
            bottom: size.height - PADDING + 6.0,
        };
        if let Some(track) = &self.track {
            let rounded = D2D1_ROUNDED_RECT {
                rect: track_rect,
                radiusX: BAR_HEIGHT * 0.5,
                radiusY: BAR_HEIGHT * 0.5,
            };
            target.FillRoundedRectangle(&rounded, track);
        }

        let fill_width =
            (track_rect.right - track_rect.left) * self.percent.min(100) as f32 / 100.0;
        if fill_width > 0.5 {
            let brush = if muted {
                self.warn.as_ref()
            } else {
                self.accent.as_ref()
            };
            if let Some(brush) = brush {
                let rounded = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        right: track_rect.left + fill_width,
                        ..track_rect
                    },
                    radiusX: BAR_HEIGHT * 0.5,
                    radiusY: BAR_HEIGHT * 0.5,
                };
                target.FillRoundedRectangle(&rounded, brush);
            }
        }

        if crate::gfx::end_frame(&target) {
            crate::trace::line("osd: display device lost, rebuilding target");
            self.target = None;
        }
    }
}

unsafe fn reveal(kind: Kind, percent: u32) {
    let Ok(hwnd) = ensure_window() else {
        return;
    };
    let Some(osd) = state(hwnd) else {
        return;
    };

    osd.kind = kind;
    osd.percent = percent.min(100);
    osd.active = true;
    place(hwnd);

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
    let _ = KillTimer(Some(hwnd), TIMER_ID);
    let _ = SetTimer(Some(hwnd), TIMER_ID, LIFETIME_MILLIS, None);
}

unsafe fn place(hwnd: HWND) {
    // Follows the cursor: use the target monitor's DPI, not the window DPI.
    let mut probe = windows::Win32::Foundation::POINT::default();
    let _ = GetCursorPos(&mut probe);
    let scale = crate::gfx::dpi_at(probe) / 96.0;
    let width = (WIDTH * scale).round() as i32;
    let height = (HEIGHT * scale).round() as i32;

    let mut cursor = windows::Win32::Foundation::POINT::default();
    let _ = GetCursorPos(&mut cursor);
    let monitor = MonitorFromPoint(cursor, MONITOR_DEFAULTTONEAREST);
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

    let margin = (24.0 * scale).round() as i32;
    let x = work.left + (work.right - work.left - width) / 2;
    let y = work.bottom - height - margin;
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

pub unsafe fn show_volume(percent: u32, muted: bool) {
    reveal(Kind::Volume { muted }, percent);
}

pub unsafe fn show_brightness(percent: u32) {
    reveal(Kind::Brightness, percent);
}

unsafe fn adjust_volume(delta: i32) {
    let percent = crate::audio::step(delta);
    let muted = crate::audio::muted();
    show_volume(percent, muted);
}

unsafe fn toggle_mute() {
    crate::audio::toggle_mute();
    let percent = crate::audio::volume().unwrap_or(0);
    let muted = crate::audio::muted();
    show_volume(percent, muted);
}

unsafe fn adjust_brightness(delta: i32) {
    if let Some(percent) = crate::audio::step_brightness(delta) {
        show_brightness(percent);
    } else if let Some(current) = crate::audio::brightness() {
        // DDC/CI refused the write, show the real level instead of a lie.
        show_brightness(current);
    }
}

unsafe fn ensure_window() -> windows::core::Result<HWND> {
    let existing = OSD_HWND.load(Ordering::Relaxed);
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
        WIDTH as i32,
        HEIGHT as i32,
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

    OSD_HWND.store(hwnd.0 as isize, Ordering::Relaxed);
    Ok(hwnd)
}

unsafe fn state(hwnd: HWND) -> Option<&'static mut Osd> {
    let pointer = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Osd;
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
        WM_CREATE => match Osd::new(hwnd) {
            Ok(osd) => {
                let pointer = Box::into_raw(Box::new(osd));
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, pointer as isize);
                LRESULT(0)
            }
            Err(_) => LRESULT(-1),
        },
        WM_PAINT => {
            if let Some(osd) = state(hwnd) {
                osd.paint();
            }
            LRESULT(0)
        }
        WM_TIMER => {
            if wparam.0 == TIMER_ID {
                let _ = KillTimer(Some(hwnd), TIMER_ID);
                if let Some(osd) = state(hwnd) {
                    osd.active = false;
                }
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
            LRESULT(0)
        }
        WM_DPICHANGED => {
            crate::gfx::apply_dpi_suggestion(hwnd, lparam);
            place(hwnd);
            let _ = InvalidateRect(Some(hwnd), None, false);
            LRESULT(0)
        }
        WM_DESTROY => {
            let pointer = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Osd;
            if !pointer.is_null() {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                drop(Box::from_raw(pointer));
            }
            OSD_HWND.store(0, Ordering::Relaxed);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, message, wparam, lparam),
    }
}

unsafe extern "system" fn hotkey_wndproc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == WM_HOTKEY {
        handle_hotkey(wparam.0 as i32);
        return LRESULT(0);
    }
    if message == WM_DESTROY {
        HOTKEY_HWND.store(0, Ordering::Relaxed);
        return LRESULT(0);
    }
    DefWindowProcW(hwnd, message, wparam, lparam)
}

pub unsafe fn handle_hotkey(id: i32) {
    match id {
        HOTKEY_VOLUME_UP => adjust_volume(VOLUME_STEP),
        HOTKEY_VOLUME_DOWN => adjust_volume(-VOLUME_STEP),
        HOTKEY_VOLUME_MUTE => toggle_mute(),
        HOTKEY_BRIGHTNESS_UP => adjust_brightness(3),
        HOTKEY_BRIGHTNESS_DOWN => adjust_brightness(-3),
        _ => {}
    }
}

/// Creates the hidden window that owns the media key registrations.
pub unsafe fn install_hotkeys() -> windows::core::Result<()> {
    if HOTKEYS_INSTALLED.load(Ordering::Relaxed) {
        return Ok(());
    }

    let instance = GetModuleHandleW(None)?;
    if !HOTKEY_CLASS_REGISTERED.swap(true, Ordering::Relaxed) {
        let window_class = WNDCLASSW {
            lpfnWndProc: Some(hotkey_wndproc),
            hInstance: HINSTANCE(instance.0),
            lpszClassName: HOTKEY_CLASS,
            ..Default::default()
        };
        if RegisterClassW(&window_class) == 0 {
            return Err(windows::core::Error::from_thread());
        }
    }

    let hwnd = CreateWindowExW(
        WS_EX_TOOLWINDOW,
        HOTKEY_CLASS,
        HOTKEY_TITLE,
        WS_POPUP,
        0,
        0,
        0,
        0,
        None,
        None,
        Some(HINSTANCE(instance.0)),
        None,
    )?;
    HOTKEY_HWND.store(hwnd.0 as isize, Ordering::Relaxed);

    let modifiers = MOD_NOREPEAT;
    let mut registered = 0;
    let volume_keys = [
        (HOTKEY_VOLUME_UP, VK_VOLUME_UP),
        (HOTKEY_VOLUME_DOWN, VK_VOLUME_DOWN),
        (HOTKEY_VOLUME_MUTE, VK_VOLUME_MUTE),
    ];
    for (id, key) in volume_keys {
        if RegisterHotKey(Some(hwnd), id, modifiers, key.0 as u32).is_ok() {
            registered += 1;
        }
    }

    let combos = [
        (HOTKEY_BRIGHTNESS_UP, MOD_ALT | MOD_CONTROL, VK_UP),
        (HOTKEY_BRIGHTNESS_DOWN, MOD_ALT | MOD_CONTROL, VK_DOWN),
    ];
    for (id, modifier, key) in combos {
        if RegisterHotKey(Some(hwnd), id, modifier | MOD_NOREPEAT, key.0 as u32).is_ok() {
            registered += 1;
        }
    }

    // VK_MUTE exists for volume keys as well; keep the import used on all SDKs.
    let _ = registered;

    HOTKEYS_INSTALLED.store(true, Ordering::Relaxed);
    crate::trace::line(&format!("osd: registered {registered} hotkeys"));
    Ok(())
}

unsafe fn format(
    factory: &IDWriteFactory,
    family: PCWSTR,
    size: f32,
    alignment: DWRITE_TEXT_ALIGNMENT,
) -> windows::core::Result<IDWriteTextFormat> {
    let format = factory
        .CreateTextFormat(
            family,
            None::<&IDWriteFontCollection>,
            DWRITE_FONT_WEIGHT_SEMI_BOLD,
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
    format.SetTextAlignment(alignment)?;
    format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
    format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
    Ok(format)
}

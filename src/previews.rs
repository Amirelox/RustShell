#![allow(unsafe_op_in_unsafe_fn)]

//! Window previews shown above a taskbar button after a short hover.
//!
//! Each card hosts a live DWM thumbnail (`DwmRegisterThumbnail`), so the
//! preview shows real window content. Thumbnails are released as soon as the
//! flyout closes; keeping them alive is what costs tens of megabytes.

use std::mem::size_of;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dwm::{
    DWM_THUMBNAIL_PROPERTIES, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmRegisterThumbnail,
    DwmSetWindowAttribute, DwmUnregisterThumbnail, DwmUpdateThumbnailProperties,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    BeginPaint, EndPaint, GetMonitorInfoW, InvalidateRect, MONITOR_DEFAULTTONEAREST, MONITORINFO,
    MonitorFromRect, PAINTSTRUCT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent};
use windows::Win32::UI::Shell::ABE_TOP;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

const CLASS_NAME: PCWSTR = w!("RustShellPreviews");
const WINDOW_TITLE: PCWSTR = w!("RustShell Previews");

const CARD_WIDTH: f32 = 200.0;
const CARD_HEIGHT: f32 = 132.0;
const CARD_GAP: f32 = 8.0;
const TITLE_HEIGHT: f32 = 22.0;
const PADDING: f32 = 10.0;
const MAX_CARDS: usize = 6;
/// Close button in the card's title strip. DWM composites the thumbnail above
/// our surface, so the button lives beside the title instead of over the image.
const CLOSE_SIZE: f32 = 16.0;
const CLOSE_GLYPH: &str = "\u{E711}";
const FONT_GLYPHS: PCWSTR = w!("Segoe MDL2 Assets");
/// Not exported by the `windows` crate as a constant.
const WM_MOUSELEAVE_MESSAGE: u32 = 0x02A3;

const DWM_TNP_RECTDESTINATION: u32 = 0x0000_0001;
const DWM_TNP_VISIBLE: u32 = 0x0000_0008;
const DWM_TNP_SOURCECLIENTAREAONLY: u32 = 0x0000_0010;

const CARD: D2D1_COLOR_F = D2D1_COLOR_F {
    r: 0.16,
    g: 0.165,
    b: 0.185,
    a: 1.0,
};
const HOVER: D2D1_COLOR_F = D2D1_COLOR_F {
    r: 0.22,
    g: 0.32,
    b: 0.40,
    a: 1.0,
};
const BORDER: D2D1_COLOR_F = D2D1_COLOR_F {
    r: 0.26,
    g: 0.27,
    b: 0.30,
    a: 1.0,
};
const TEXT: D2D1_COLOR_F = D2D1_COLOR_F {
    r: 0.94,
    g: 0.94,
    b: 0.95,
    a: 1.0,
};

const FONT_PRIMARY: PCWSTR = w!("Segoe UI Variable Text");
const FONT_FALLBACK: PCWSTR = w!("Segoe UI");
const LOCALE: PCWSTR = w!("pl-PL");

static WINDOW_HWND: AtomicIsize = AtomicIsize::new(0);
static VISIBLE: AtomicBool = AtomicBool::new(0 == 1);
static CLASS_REGISTERED: AtomicBool = AtomicBool::new(false);
static OPENED_MS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

#[allow(dead_code)]
pub fn is_open() -> bool {
    VISIBLE.load(Ordering::Relaxed)
}

fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

struct Card {
    hwnd: HWND,
    label: Vec<u16>,
    rect: D2D_RECT_F,
    thumb: isize,
}

struct Previews {
    hwnd: HWND,
    d2d: ID2D1Factory,
    target: Option<ID2D1HwndRenderTarget>,
    background: Option<ID2D1SolidColorBrush>,
    card: Option<ID2D1SolidColorBrush>,
    hover: Option<ID2D1SolidColorBrush>,
    border: Option<ID2D1SolidColorBrush>,
    text: Option<ID2D1SolidColorBrush>,
    accent: Option<ID2D1SolidColorBrush>,
    title_format: IDWriteTextFormat,
    close_format: IDWriteTextFormat,
    cards: Vec<Card>,
    hovered: Option<usize>,
    close_hovered: Option<usize>,
    /// Width of the flyout in DIP, so the cards can be centred in it.
    panel_width: f32,
}

impl Previews {
    unsafe fn new(hwnd: HWND) -> windows::core::Result<Self> {
        let (d2d, dwrite) = crate::gfx::factories()?;
        Ok(Self {
            hwnd,
            d2d,
            target: None,
            background: None,
            card: None,
            hover: None,
            border: None,
            text: None,
            accent: None,
            title_format: format(&dwrite)?,
            close_format: glyph_format(&dwrite)?,
            cards: Vec::new(),
            hovered: None,
            close_hovered: None,
            panel_width: 0.0,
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
                self.card = Some(target.CreateSolidColorBrush(&CARD, None)?);
                self.hover = Some(target.CreateSolidColorBrush(&HOVER, None)?);
                self.border = Some(target.CreateSolidColorBrush(&BORDER, None)?);
                self.text = Some(target.CreateSolidColorBrush(&TEXT, None)?);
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
                crate::trace::line("previews: render target lost on resize, rebuilding");
                self.target = None;
            }
            return Err(error);
        }
        Ok(())
    }

    unsafe fn release(&mut self) {
        for card in &mut self.cards {
            if card.thumb != 0 {
                let _ = DwmUnregisterThumbnail(card.thumb);
                card.thumb = 0;
            }
        }
        self.cards.clear();
        self.background = None;
        self.card = None;
        self.hover = None;
        self.border = None;
        self.text = None;
        self.accent = None;
        self.target = None;
    }

    fn layout(&mut self) {
        let count = self.cards.len();
        if count == 0 {
            return;
        }
        let width = CARD_WIDTH * count as f32 + CARD_GAP * (count - 1) as f32;
        let panel = if self.panel_width > 0.0 {
            self.panel_width
        } else {
            CARD_WIDTH * MAX_CARDS as f32 + CARD_GAP * (MAX_CARDS - 1) as f32 + PADDING * 2.0
        };
        let mut x = PADDING + ((panel - PADDING * 2.0) - width) * 0.5;
        for card in &mut self.cards {
            card.rect = D2D_RECT_F {
                left: x,
                top: PADDING,
                right: x + CARD_WIDTH,
                bottom: PADDING + CARD_HEIGHT,
            };
            x += CARD_WIDTH + CARD_GAP;
        }
    }

    unsafe fn update_thumbnails(&mut self) {
        let scale = GetDpiForWindow(self.hwnd).max(96) as f32 / 96.0;
        for card in &self.cards {
            if card.thumb == 0 {
                continue;
            }
            let destination = RECT {
                left: ((card.rect.left + 4.0) * scale).round() as i32,
                top: ((card.rect.top + 4.0) * scale).round() as i32,
                right: ((card.rect.right - 4.0) * scale).round() as i32,
                bottom: ((card.rect.bottom - TITLE_HEIGHT) * scale).round() as i32,
            };
            let properties = DWM_THUMBNAIL_PROPERTIES {
                dwFlags: DWM_TNP_RECTDESTINATION | DWM_TNP_VISIBLE | DWM_TNP_SOURCECLIENTAREAONLY,
                rcDestination: destination,
                rcSource: RECT::default(),
                opacity: 255,
                fVisible: true.into(),
                fSourceClientAreaOnly: true.into(),
            };
            let _ = DwmUpdateThumbnailProperties(card.thumb, &properties);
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

        for (index, card) in self.cards.iter().enumerate() {
            let hovered = self.hovered == Some(index);
            if let Some(brush) = if hovered {
                self.hover.as_ref()
            } else {
                self.card.as_ref()
            } {
                let rounded = D2D1_ROUNDED_RECT {
                    rect: card.rect,
                    radiusX: 6.0,
                    radiusY: 6.0,
                };
                target.FillRoundedRectangle(&rounded, brush);
            }
            if hovered {
                if let Some(brush) = &self.accent {
                    let rounded = D2D1_ROUNDED_RECT {
                        rect: card.rect,
                        radiusX: 6.0,
                        radiusY: 6.0,
                    };
                    target.DrawRoundedRectangle(&rounded, brush, 1.5, None);
                }
            }
            if let Some(brush) = &self.text {
                target.PushAxisAlignedClip(
                    &D2D_RECT_F {
                        left: card.rect.left,
                        top: card.rect.bottom - TITLE_HEIGHT,
                        right: card.rect.right,
                        bottom: card.rect.bottom,
                    },
                    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                );
                target.DrawText(
                    &card.label,
                    &self.title_format,
                    &D2D_RECT_F {
                        left: card.rect.left + 6.0,
                        top: card.rect.bottom - TITLE_HEIGHT,
                        right: card.rect.right - CLOSE_SIZE - 8.0,
                        bottom: card.rect.bottom - 1.0,
                    },
                    brush,
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
                target.PopAxisAlignedClip();
            }
            // Windows only shows the X once the card is hovered.
            if hovered {
                let rect = close_rect(card);
                if self.close_hovered == Some(index)
                    && let Some(brush) = &self.accent
                {
                    let rounded = D2D1_ROUNDED_RECT {
                        rect,
                        radiusX: 4.0,
                        radiusY: 4.0,
                    };
                    target.FillRoundedRectangle(&rounded, brush);
                }
                if let Some(brush) = &self.text {
                    let glyph: Vec<u16> = CLOSE_GLYPH.encode_utf16().collect();
                    target.DrawText(
                        &glyph,
                        &self.close_format,
                        &rect,
                        brush,
                        D2D1_DRAW_TEXT_OPTIONS_NONE,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
            }
        }

        if crate::gfx::end_frame(&target) {
            crate::trace::line("previews: display device lost, rebuilding target");
            self.target = None;
        }
    }

    fn card_at(&self, x: f32, y: f32) -> Option<usize> {
        self.cards.iter().position(|card| {
            x >= card.rect.left && x < card.rect.right && y >= card.rect.top && y < card.rect.bottom
        })
    }

    fn close_at(&self, x: f32, y: f32) -> Option<usize> {
        self.cards.iter().position(|card| {
            let rect = close_rect(card);
            x >= rect.left && x < rect.right && y >= rect.top && y < rect.bottom
        })
    }
}

/// Close button of a card: right end of its title strip.
fn close_rect(card: &Card) -> D2D_RECT_F {
    D2D_RECT_F {
        left: card.rect.right - CLOSE_SIZE - 4.0,
        top: card.rect.bottom - TITLE_HEIGHT + 2.0,
        right: card.rect.right - 4.0,
        bottom: card.rect.bottom - 2.0,
    }
}

/// Glyph format for the close button.
unsafe fn glyph_format(factory: &IDWriteFactory) -> windows::core::Result<IDWriteTextFormat> {
    let format = factory.CreateTextFormat(
        FONT_GLYPHS,
        None::<&IDWriteFontCollection>,
        DWRITE_FONT_WEIGHT_NORMAL,
        DWRITE_FONT_STYLE_NORMAL,
        DWRITE_FONT_STRETCH_NORMAL,
        9.0,
        LOCALE,
    )?;
    format.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
    format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
    format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
    Ok(format)
}

/// Shows previews for `windows` (title, handle) anchored above the taskbar.
pub unsafe fn show(anchor: RECT, dpi: u32, edge: u32, windows: &[(HWND, String)]) {
    let hwnd = match ensure_window() {
        Ok(hwnd) => hwnd,
        Err(_) => return,
    };

    let count = windows.len().min(MAX_CARDS);
    if count == 0 {
        hide();
        return;
    }

    let scale = dpi.max(96) as f32 / 96.0;
    let width_dips = CARD_WIDTH * count as f32 + CARD_GAP * (count - 1) as f32 + PADDING * 2.0;
    let width = width_dips * scale;
    let height = (CARD_HEIGHT + PADDING * 2.0) * scale;

    let Some(state) = state(hwnd) else {
        return;
    };

    state.release();
    for (member, title) in windows.iter().take(count) {
        let label: Vec<u16> = title.encode_utf16().take(46).collect();
        let thumb = DwmRegisterThumbnail(hwnd, *member).unwrap_or(0);
        state.cards.push(Card {
            hwnd: *member,
            label,
            rect: D2D_RECT_F::default(),
            thumb,
        });
    }
    state.panel_width = width_dips;
    state.layout();

    let monitor = MonitorFromRect(&anchor, MONITOR_DEFAULTTONEAREST);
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

    let gap = (8.0 * scale).round() as i32;
    let total_width = width.round() as i32;
    let total_height = height.round() as i32;
    let x = (anchor.left + (anchor.right - anchor.left) / 2 - total_width / 2)
        .max(work.left)
        .min(work.right - total_width);
    let y = if edge == ABE_TOP {
        (anchor.bottom + gap).min(work.bottom - total_height)
    } else {
        (anchor.top - total_height - gap).max(work.top)
    };

    let _ = SetWindowPos(
        hwnd,
        Some(HWND_TOPMOST),
        x,
        y,
        total_width,
        total_height,
        SWP_NOACTIVATE,
    );
    let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    crate::trace::line(&format!(
        "previews: {} card(s) at {x},{y} size {total_width}x{total_height}",
        state.cards.len()
    ));
    state.update_thumbnails();
    let _ = InvalidateRect(Some(hwnd), None, false);
    VISIBLE.store(true, Ordering::Relaxed);
    OPENED_MS.store(now_millis(), Ordering::Relaxed);
}

pub unsafe fn hide() {
    let handle = WINDOW_HWND.load(Ordering::Relaxed);
    if handle == 0 {
        return;
    }
    if VISIBLE.load(Ordering::Relaxed) {
        crate::trace::line("previews: hidden");
    }
    let hwnd = HWND(handle as *mut _);
    if let Some(state) = state(hwnd) {
        state.release();
    }
    let _ = ShowWindow(hwnd, SW_HIDE);
    VISIBLE.store(false, Ordering::Relaxed);
}

/// True when the pointer is currently inside the flyout (so a taskbar
/// `WM_MOUSELEAVE` must not close it).
pub unsafe fn contains_pointer() -> bool {
    let handle = WINDOW_HWND.load(Ordering::Relaxed);
    if handle == 0 || !VISIBLE.load(Ordering::Relaxed) {
        return false;
    }
    let hwnd = HWND(handle as *mut _);
    let mut rect = RECT::default();
    if GetWindowRect(hwnd, &mut rect).is_err() {
        return false;
    }
    let mut point = windows::Win32::Foundation::POINT::default();
    if GetCursorPos(&mut point).is_err() {
        return false;
    }
    // The flyout floats a few pixels above the bar; without a margin the
    // pointer crossing that gap would close it before it can be entered.
    let scale = GetDpiForWindow(hwnd).max(96) as f32 / 96.0;
    let pad = (16.0 * scale).round() as i32;
    point.x >= rect.left - pad
        && point.x < rect.right + pad
        && point.y >= rect.top - pad
        && point.y < rect.bottom + pad
}

unsafe fn ensure_window() -> windows::core::Result<HWND> {
    let existing = WINDOW_HWND.load(Ordering::Relaxed);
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
        WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
        CLASS_NAME,
        WINDOW_TITLE,
        WS_POPUP,
        0,
        0,
        400,
        160,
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

    WINDOW_HWND.store(hwnd.0 as isize, Ordering::Relaxed);
    Ok(hwnd)
}

unsafe fn state(hwnd: HWND) -> Option<&'static mut Previews> {
    let pointer = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Previews;
    if pointer.is_null() {
        None
    } else {
        Some(&mut *pointer)
    }
}

fn mouse_dips(hwnd: HWND, lparam: LPARAM) -> (f32, f32) {
    let packed = lparam.0 as usize;
    let x = (packed & 0xFFFF) as u16 as i16 as f32;
    let y = ((packed >> 16) & 0xFFFF) as u16 as i16 as f32;
    let scale = unsafe { GetDpiForWindow(hwnd).max(96) as f32 } / 96.0;
    (x / scale, y / scale)
}

unsafe extern "system" fn wndproc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_CREATE => match Previews::new(hwnd) {
            Ok(previews) => {
                let pointer = Box::into_raw(Box::new(previews));
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, pointer as isize);
                LRESULT(0)
            }
            Err(_) => LRESULT(-1),
        },
        WM_PAINT => {
            if let Some(previews) = state(hwnd) {
                previews.paint();
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE_MESSAGE => {
            // Leaving the flyout closes it, the same rule the taskbar follows.
            crate::trace::line("previews: pointer left the flyout");
            hide();
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            if let Some(previews) = state(hwnd) {
                let mut track = TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                let _ = TrackMouseEvent(&mut track);
                let (x, y) = mouse_dips(hwnd, lparam);
                let hovered = previews.card_at(x, y);
                let close = previews.close_at(x, y);
                if hovered != previews.hovered || close != previews.close_hovered {
                    crate::trace::line(&format!(
                        "previews: hover {hovered:?} close {close:?} at {x},{y}"
                    ));
                    previews.hovered = hovered;
                    previews.close_hovered = close;
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let mut target = None;
            let mut closing = None;
            if let Some(previews) = state(hwnd) {
                let (x, y) = mouse_dips(hwnd, lparam);
                if let Some(index) = previews.close_at(x, y) {
                    closing = Some(previews.cards[index].hwnd);
                } else if let Some(index) = previews.card_at(x, y) {
                    target = Some(previews.cards[index].hwnd);
                }
            }
            if let Some(member) = closing {
                let _ = PostMessageW(Some(member), WM_CLOSE, WPARAM(0), LPARAM(0));
                crate::trace::line("previews: close button");
                hide();
                return LRESULT(0);
            }
            hide();
            if let Some(member) = target {
                if IsIconic(member).as_bool() {
                    let _ = crate::taskbar::show_window(member, SW_RESTORE);
                }
                SwitchToThisWindow(member, true);
            }
            LRESULT(0)
        }
        WM_MBUTTONUP => {
            let mut closing = None;
            if let Some(previews) = state(hwnd) {
                let (x, y) = mouse_dips(hwnd, lparam);
                if let Some(index) = previews.card_at(x, y) {
                    closing = Some(previews.cards[index].hwnd);
                }
            }
            if let Some(member) = closing {
                let _ = PostMessageW(Some(member), WM_CLOSE, WPARAM(0), LPARAM(0));
                crate::trace::line("previews: middle click");
            }
            hide();
            LRESULT(0)
        }
        WM_CLOSE => {
            hide();
            LRESULT(0)
        }
        WM_DESTROY => {
            let pointer = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Previews;
            if !pointer.is_null() {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                let mut previews = Box::from_raw(pointer);
                previews.release();
                drop(previews);
            }
            WINDOW_HWND.store(0, Ordering::Relaxed);
            VISIBLE.store(false, Ordering::Relaxed);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, message, wparam, lparam),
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
            11.0,
            LOCALE,
        )
        .or_else(|_| {
            factory.CreateTextFormat(
                FONT_FALLBACK,
                None::<&IDWriteFontCollection>,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                11.0,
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
    fn preview_cards_are_laid_out_centred() {
        let mut previews = unsafe {
            Previews {
                hwnd: HWND::default(),
                d2d: crate::gfx::factories().expect("factories").0,
                target: None,
                background: None,
                card: None,
                hover: None,
                border: None,
                text: None,
                accent: None,
                title_format: crate::gfx::factories()
                    .and_then(|(_, dwrite)| format(&dwrite))
                    .expect("format"),
                close_format: crate::gfx::factories()
                    .and_then(|(_, dwrite)| glyph_format(&dwrite))
                    .expect("glyph format"),
                cards: Vec::new(),
                hovered: None,
                close_hovered: None,
                panel_width: 0.0,
            }
        };
        for index in 0..3 {
            previews.cards.push(Card {
                hwnd: HWND::default(),
                label: format!("Window {index}").encode_utf16().collect(),
                rect: D2D_RECT_F::default(),
                thumb: 0,
            });
        }
        previews.layout();

        // Without a measured panel the layout falls back to the widest flyout.
        let full = CARD_WIDTH * MAX_CARDS as f32 + CARD_GAP * (MAX_CARDS - 1) as f32;
        let used = CARD_WIDTH * 3.0 + CARD_GAP * 2.0;
        let expected_left = PADDING + (full - used) * 0.5;
        assert!((previews.cards[0].rect.left - expected_left).abs() < 0.01);
        // cards never overlap
        for pair in previews.cards.windows(2) {
            assert!(pair[0].rect.right <= pair[1].rect.left);
        }
    }
}

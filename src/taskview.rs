#![allow(unsafe_op_in_unsafe_fn)]

//! Task view: full screen window grid with live DWM thumbnails.
//!
//! Thumbnails are registered through `DwmRegisterThumbnail`, so the overlay
//! shows real window content instead of a screenshot that is already stale.

use std::mem::size_of;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};

use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dwm::{
    DWM_THUMBNAIL_PROPERTIES, DWMWA_CLOAKED, DwmGetWindowAttribute, DwmRegisterThumbnail,
    DwmUnregisterThumbnail, DwmUpdateThumbnailProperties,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    BeginPaint, EndPaint, GetMonitorInfoW, InvalidateRect, MONITOR_DEFAULTTONEAREST, MONITORINFO,
    MonitorFromPoint, PAINTSTRUCT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{
    AttachThreadInput, GetCurrentThreadId, OpenProcess, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{SetFocus, VK_ESCAPE};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, PWSTR, w};

const CLASS_NAME: PCWSTR = w!("RustShellTaskView");
const WINDOW_TITLE: PCWSTR = w!("RustShell Task View");

const PADDING: f32 = 64.0;
const GAP: f32 = 24.0;
const CARD_TITLE: f32 = 30.0;
const MAX_CARDS: usize = 12;
/// Height of the virtual desktop strip under the cards.
const STRIP_HEIGHT: f32 = 52.0;
const STRIP_BUTTON: f32 = 40.0;
const STRIP_GAP: f32 = 10.0;

const DWM_TNP_RECTDESTINATION: u32 = 0x0000_0001;
const DWM_TNP_VISIBLE: u32 = 0x0000_0008;
const DWM_TNP_SOURCECLIENTAREAONLY: u32 = 0x0000_0010;

const BG: D2D1_COLOR_F = D2D1_COLOR_F {
    r: 0.086,
    g: 0.090,
    b: 0.105,
    a: 1.0,
};
const CARD: D2D1_COLOR_F = D2D1_COLOR_F {
    r: 0.145,
    g: 0.150,
    b: 0.170,
    a: 1.0,
};
const CARD_HOVER: D2D1_COLOR_F = D2D1_COLOR_F {
    r: 0.22,
    g: 0.32,
    b: 0.40,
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
const ACCENT: D2D1_COLOR_F = D2D1_COLOR_F {
    r: 0.30,
    g: 0.76,
    b: 1.0,
    a: 1.0,
};

const FONT_PRIMARY: PCWSTR = w!("Segoe UI Variable Text");
const FONT_FALLBACK: PCWSTR = w!("Segoe UI");
const LOCALE: PCWSTR = w!("pl-PL");
const HINT: &str = "Esc closes";

static VIEW_HWND: AtomicIsize = AtomicIsize::new(0);
static VISIBLE: AtomicBool = AtomicBool::new(false);
static CLASS_REGISTERED: AtomicBool = AtomicBool::new(false);

pub fn is_open() -> bool {
    VISIBLE.load(Ordering::Relaxed)
}

struct Card {
    hwnd: HWND,
    title_wide: Vec<u16>,
    rect: D2D_RECT_F,
    thumb: isize,
}

pub struct TaskView {
    hwnd: HWND,
    d2d: ID2D1Factory,
    target: Option<ID2D1HwndRenderTarget>,
    background: Option<ID2D1SolidColorBrush>,
    card: Option<ID2D1SolidColorBrush>,
    card_hover: Option<ID2D1SolidColorBrush>,
    text: Option<ID2D1SolidColorBrush>,
    muted: Option<ID2D1SolidColorBrush>,
    accent: Option<ID2D1SolidColorBrush>,
    title_format: IDWriteTextFormat,
    hint_format: IDWriteTextFormat,
    cards: Vec<Card>,
    hovered: Option<usize>,
    origin: POINT,
    /// Virtual desktop strip: which button the pointer is over.
    strip_hovered: Option<usize>,
}

/// The three controls in the desktop strip, in display order.
const STRIP_LABELS: [&str; 3] = ["\u{2039}  Previous", "Next  \u{203A}", "+  New desktop"];

impl TaskView {
    unsafe fn new(hwnd: HWND) -> windows::core::Result<Self> {
        let (d2d, dwrite) = crate::gfx::factories()?;
        Ok(Self {
            hwnd,
            d2d,
            target: None,
            background: None,
            card: None,
            card_hover: None,
            text: None,
            muted: None,
            accent: None,
            title_format: format(&dwrite, 12.5)?,
            hint_format: format(&dwrite, 11.5)?,
            cards: Vec::new(),
            strip_hovered: None,
            hovered: None,
            origin: POINT { x: 0, y: 0 },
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
                self.card = Some(target.CreateSolidColorBrush(&CARD, None)?);
                self.card_hover = Some(target.CreateSolidColorBrush(&CARD_HOVER, None)?);
                self.text = Some(target.CreateSolidColorBrush(&TEXT, None)?);
                self.muted = Some(target.CreateSolidColorBrush(&MUTED, None)?);
                self.accent = Some(target.CreateSolidColorBrush(&ACCENT, None)?);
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
                crate::trace::line("taskview: render target lost on resize, rebuilding");
                self.target = None;
            }
            return Err(error);
        }
        Ok(())
    }

    unsafe fn collect(&mut self) {
        self.release_thumbnails();

        let mut context = EnumContext {
            process_id: std::process::id(),
            origin: self.origin,
            items: Vec::new(),
        };
        let _ = EnumWindows(
            Some(enum_window),
            LPARAM(&mut context as *mut EnumContext as isize),
        );

        let size = self
            .target
            .as_ref()
            .map(|target| target.GetSize())
            .unwrap_or(D2D_SIZE_F {
                width: 1920.0,
                height: 1080.0,
            });

        crate::trace::line(&format!(
            "taskview: {} candidate windows",
            context.items.len()
        ));
        self.cards = context
            .items
            .into_iter()
            .take(MAX_CARDS)
            .map(|(hwnd, title)| {
                let title_wide = title.encode_utf16().collect();
                Card {
                    hwnd,
                    title_wide,
                    rect: D2D_RECT_F::default(),
                    thumb: 0,
                }
            })
            .collect();

        self.layout(size);
        for index in 0..self.cards.len() {
            let source = self.cards[index].hwnd;
            let thumb = DwmRegisterThumbnail(self.hwnd, source).unwrap_or(0);
            self.cards[index].thumb = thumb;
        }
        self.update_thumbnails();
    }

    fn layout(&mut self, size: D2D_SIZE_F) {
        let count = self.cards.len();
        if count == 0 {
            return;
        }
        let columns = if size.width >= 1500.0 {
            4
        } else if size.width >= 1100.0 {
            3
        } else {
            2
        }
        .min(count);
        let rows = count.div_ceil(columns);

        let available_width = size.width - PADDING * 2.0;
        let available_height = size.height - PADDING * 2.0 - 40.0;
        let mut card_width = (available_width - GAP * (columns - 1) as f32) / columns as f32;
        let mut card_height = (available_height - GAP * (rows - 1) as f32) / rows as f32;

        // Keep the image area roughly 16:10 and leave room for the title.
        if card_height > card_width * 0.72 {
            card_height = card_width * 0.72;
        } else {
            card_width = card_height / 0.72;
        }
        card_height += CARD_TITLE;

        let grid_width = card_width * columns as f32 + GAP * (columns - 1) as f32;
        let grid_height = card_height * rows as f32 + GAP * (rows - 1) as f32;
        let start_x = (size.width - grid_width) * 0.5;
        let start_y = (size.height - grid_height) * 0.5;

        for (index, card) in self.cards.iter_mut().enumerate() {
            let column = index % columns;
            let row = index / columns;
            let left = start_x + column as f32 * (card_width + GAP);
            let top = start_y + row as f32 * (card_height + GAP);
            card.rect = D2D_RECT_F {
                left,
                top,
                right: left + card_width,
                bottom: top + card_height,
            };
        }
    }

    unsafe fn update_thumbnails(&mut self) {
        let scale = GetDpiForWindow(self.hwnd).max(96) as f32 / 96.0;
        for card in &self.cards {
            if card.thumb == 0 {
                continue;
            }
            let destination = RECT {
                left: (card.rect.left * scale).round() as i32,
                top: (card.rect.top * scale).round() as i32,
                right: (card.rect.right * scale).round() as i32,
                bottom: ((card.rect.bottom - CARD_TITLE) * scale).round() as i32,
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

    /// Drops the Direct2D surface and brushes so hiding the grid returns the
    /// full screen back buffer to the system instead of keeping it resident.
    fn release_target(&mut self) {
        self.background = None;
        self.card = None;
        self.card_hover = None;
        self.text = None;
        self.muted = None;
        self.accent = None;
        self.target = None;
    }

    unsafe fn release_thumbnails(&mut self) {
        for card in &mut self.cards {
            if card.thumb != 0 {
                let _ = DwmUnregisterThumbnail(card.thumb);
                card.thumb = 0;
            }
        }
        self.cards.clear();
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

        for (index, card) in self.cards.iter().enumerate() {
            let hovered = self.hovered == Some(index);
            if hovered {
                if let Some(brush) = &self.card_hover {
                    let rounded = D2D1_ROUNDED_RECT {
                        rect: card.rect,
                        radiusX: 10.0,
                        radiusY: 10.0,
                    };
                    target.FillRoundedRectangle(&rounded, brush);
                }
            } else if let Some(brush) = &self.card {
                let rounded = D2D1_ROUNDED_RECT {
                    rect: card.rect,
                    radiusX: 10.0,
                    radiusY: 10.0,
                };
                target.FillRoundedRectangle(&rounded, brush);
            }

            if hovered {
                if let Some(brush) = &self.accent {
                    let rounded = D2D1_ROUNDED_RECT {
                        rect: card.rect,
                        radiusX: 10.0,
                        radiusY: 10.0,
                    };
                    target.DrawRoundedRectangle(&rounded, brush, 1.5, None);
                }
            }

            // The thumbnail is composited by DWM inside the card, so only the
            // title strip is painted with Direct2D.
            if let Some(brush) = &self.text {
                target.PushAxisAlignedClip(
                    &D2D_RECT_F {
                        left: card.rect.left,
                        top: card.rect.bottom - CARD_TITLE,
                        right: card.rect.right,
                        bottom: card.rect.bottom,
                    },
                    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                );
                target.DrawText(
                    &card.title_wide,
                    &self.title_format,
                    &D2D_RECT_F {
                        left: card.rect.left + 10.0,
                        top: card.rect.bottom - CARD_TITLE,
                        right: card.rect.right - 10.0,
                        bottom: card.rect.bottom - 2.0,
                    },
                    brush,
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
                target.PopAxisAlignedClip();
            }
        }

        if self.cards.is_empty() {
            let text: Vec<u16> = "No windows to show".encode_utf16().collect();
            if let Some(brush) = &self.muted {
                target.DrawText(
                    &text,
                    &self.title_format,
                    &D2D_RECT_F {
                        left: 0.0,
                        top: size.height * 0.5 - 20.0,
                        right: size.width,
                        bottom: size.height * 0.5 + 20.0,
                    },
                    brush,
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }
        }

        self.draw_strip(&target, size);

        let hint: Vec<u16> = HINT.encode_utf16().collect();
        if let Some(brush) = &self.muted {
            target.DrawText(
                &hint,
                &self.hint_format,
                &D2D_RECT_F {
                    left: 0.0,
                    top: size.height - 20.0,
                    right: size.width,
                    bottom: size.height - 2.0,
                },
                brush,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }

        if crate::gfx::end_frame(&target) {
            crate::trace::line("taskview: display device lost, rebuilding target");
            self.target = None;
        }
    }

    /// The virtual desktop strip: previous / next / new, exactly the controls
    /// Windows 11 shows under the cards in Task View.
    unsafe fn draw_strip(&self, target: &ID2D1HwndRenderTarget, size: D2D_SIZE_F) {
        for (index, label) in STRIP_LABELS.iter().enumerate() {
            let rect = self.strip_rect(size, index);
            let hovered = self.strip_hovered == Some(index);
            let brush = if hovered {
                self.card_hover.as_ref()
            } else {
                self.card.as_ref()
            };
            if let Some(brush) = brush {
                let rounded = D2D1_ROUNDED_RECT {
                    rect,
                    radiusX: 8.0,
                    radiusY: 8.0,
                };
                target.FillRoundedRectangle(&rounded, brush);
            }
            if hovered && let Some(brush) = self.accent.as_ref() {
                let rounded = D2D1_ROUNDED_RECT {
                    rect,
                    radiusX: 8.0,
                    radiusY: 8.0,
                };
                target.DrawRoundedRectangle(&rounded, brush, 1.5, None);
            }
            let units: Vec<u16> = label.encode_utf16().collect();
            if let Some(brush) = self.text.as_ref() {
                target.DrawText(
                    &units,
                    &self.title_format,
                    &rect,
                    brush,
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }
        }
    }

    /// Geometry of the desktop strip button `index` (0 = previous, 1 = next,
    /// 2 = new).
    fn strip_rect(&self, size: D2D_SIZE_F, index: usize) -> D2D_RECT_F {
        let widths = [150.0f32, 150.0, 160.0];
        let total: f32 = widths.iter().sum::<f32>() + STRIP_GAP * (widths.len() - 1) as f32;
        let left = (size.width - total) * 0.5;
        let mut x = left;
        for (position, width) in widths.iter().enumerate() {
            if position == index {
                let top = size.height - STRIP_HEIGHT - 24.0;
                return D2D_RECT_F {
                    left: x,
                    top,
                    right: x + width,
                    bottom: top + STRIP_BUTTON,
                };
            }
            x += width + STRIP_GAP;
        }
        D2D_RECT_F::default()
    }

    fn strip_at(&self, size: D2D_SIZE_F, x: f32, y: f32) -> Option<usize> {
        (0..STRIP_LABELS.len()).find(|index| {
            let rect = self.strip_rect(size, *index);
            x >= rect.left && x < rect.right && y >= rect.top && y < rect.bottom
        })
    }

    fn card_at(&self, x: f32, y: f32) -> Option<usize> {
        self.cards.iter().position(|card| {
            x >= card.rect.left && x < card.rect.right && y >= card.rect.top && y < card.rect.bottom
        })
    }
}

struct EnumContext {
    process_id: u32,
    origin: POINT,
    items: Vec<(HWND, String)>,
}

unsafe extern "system" fn enum_window(hwnd: HWND, lparam: LPARAM) -> windows::core::BOOL {
    let context = &mut *(lparam.0 as *mut EnumContext);

    if !IsWindowVisible(hwnd).as_bool() {
        return true.into();
    }

    let mut bounds = RECT::default();
    if GetWindowRect(hwnd, &mut bounds).is_err()
        || bounds.right <= bounds.left
        || bounds.bottom <= bounds.top
    {
        return true.into();
    }

    let mut process_id = 0u32;
    GetWindowThreadProcessId(hwnd, Some(&mut process_id));
    if process_id == context.process_id {
        return true.into();
    }

    // Windows living on another virtual desktop do not belong in this view,
    // exactly like the shell hides them from Alt+Tab.
    if !crate::desktops::is_on_current(hwnd) {
        return true.into();
    }

    let ex_style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
    if ex_style & WS_EX_TOOLWINDOW.0 != 0 {
        return true.into();
    }
    let owned = GetWindow(hwnd, GW_OWNER)
        .map(|owner| !owner.is_invalid())
        .unwrap_or(false);
    if owned && ex_style & WS_EX_APPWINDOW.0 == 0 {
        return true.into();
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
        return true.into();
    }

    let mut class_buffer = [0u16; 256];
    let class_len = GetClassNameW(hwnd, &mut class_buffer);
    if class_len > 0 {
        let class = String::from_utf16_lossy(&class_buffer[..class_len as usize]);
        if matches!(
            class.as_str(),
            "Shell_TrayWnd"
                | "Shell_SecondaryTrayWnd"
                | "Progman"
                | "WorkerW"
                | "RustShellTaskbar"
                | "RustShellTaskView"
                | "RustShellQuickSettings"
                | "RustShellLauncher"
                | "RustShellMenu"
                | "RustShellCalendar"
                | "RustShellNotifications"
                | "RustShellToast"
                | "RustShellOsd"
        ) {
            return true.into();
        }
    }

    let mut title_buffer = [0u16; 512];
    let copied = GetWindowTextW(hwnd, &mut title_buffer);
    if copied <= 0 {
        return true.into();
    }
    let title = String::from_utf16_lossy(&title_buffer[..copied as usize])
        .trim()
        .to_string();
    if title.is_empty() {
        return true.into();
    }

    // Keep process keys around so system windows of shell processes do not
    // flood the grid.
    if let Some(process) = process_name(hwnd) {
        if matches!(
            process.as_str(),
            "explorer.exe" | "shellexperiencehost.exe" | "searchhost.exe"
        ) {
            return true.into();
        }
    }

    let _ = context.origin;
    context.items.push((hwnd, title));
    true.into()
}

unsafe fn process_name(hwnd: HWND) -> Option<String> {
    let mut process_id = 0u32;
    GetWindowThreadProcessId(hwnd, Some(&mut process_id));
    let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process_id).ok()?;
    let mut buffer = [0u16; 512];
    let mut size = buffer.len() as u32;
    let result = QueryFullProcessImageNameW(
        process,
        PROCESS_NAME_WIN32,
        PWSTR(buffer.as_mut_ptr()),
        &mut size,
    );
    let _ = windows::Win32::Foundation::CloseHandle(process);
    result.ok()?;
    let full = String::from_utf16_lossy(&buffer[..size as usize]).to_lowercase();
    full.rsplit('\\').next().map(|name| name.to_string())
}

unsafe fn hide(hwnd: HWND) {
    if let Some(view) = state(hwnd) {
        view.release_thumbnails();
        view.release_target();
    }
    let _ = ShowWindow(hwnd, SW_HIDE);
    VISIBLE.store(false, Ordering::Relaxed);
}

/// Shows the grid on the monitor that currently holds the cursor.
pub unsafe fn show() {
    let hwnd = match ensure_window() {
        Ok(hwnd) => hwnd,
        Err(_) => return,
    };

    if IsWindowVisible(hwnd).as_bool() {
        hide(hwnd);
        return;
    }

    let mut cursor = POINT::default();
    let _ = GetCursorPos(&mut cursor);
    let monitor = MonitorFromPoint(cursor, MONITOR_DEFAULTTONEAREST);
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if !GetMonitorInfoW(monitor, &mut info).as_bool() {
        return;
    }
    let bounds = info.rcMonitor;

    let _ = SetWindowPos(
        hwnd,
        Some(HWND_TOPMOST),
        bounds.left,
        bounds.top,
        bounds.right - bounds.left,
        bounds.bottom - bounds.top,
        SWP_NOACTIVATE,
    );

    let _ = ShowWindow(hwnd, SW_SHOW);
    SwitchToThisWindow(hwnd, true);
    let _ = SetForegroundWindow(hwnd);
    let _ = SetFocus(Some(hwnd));
    VISIBLE.store(true, Ordering::Relaxed);

    if let Some(view) = state(hwnd) {
        view.origin = POINT {
            x: bounds.left,
            y: bounds.top,
        };
        view.hovered = None;
        view.ensure_target().ok();
        view.collect();
    }
    let _ = InvalidateRect(Some(hwnd), None, false);
}

unsafe fn activate(target: HWND) {
    if target.is_invalid() {
        return;
    }
    if IsIconic(target).as_bool() {
        let _ = crate::taskbar::show_window(target, SW_RESTORE);
    }
    SwitchToThisWindow(target, true);
    if GetForegroundWindow() != target {
        let foreground_thread = GetWindowThreadProcessId(GetForegroundWindow(), None);
        let current_thread = GetCurrentThreadId();
        let mut attached = false;
        if foreground_thread != 0 && foreground_thread != current_thread {
            attached = AttachThreadInput(current_thread, foreground_thread, true).as_bool();
        }
        // Not `BringWindowToTop`: it sends the position messages synchronously to
        // the target window and blocked the whole shell whenever that application
        // was hung. `SetForegroundWindow` only asks the window manager.
        let _ = SetForegroundWindow(target);
        if attached {
            let _ = AttachThreadInput(current_thread, foreground_thread, false);
        }
    }
}

unsafe fn ensure_window() -> windows::core::Result<HWND> {
    let existing = VIEW_HWND.load(Ordering::Relaxed);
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
        WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
        CLASS_NAME,
        WINDOW_TITLE,
        WS_POPUP,
        0,
        0,
        800,
        600,
        None,
        None,
        Some(HINSTANCE(instance.0)),
        None,
    )?;

    VIEW_HWND.store(hwnd.0 as isize, Ordering::Relaxed);
    Ok(hwnd)
}

unsafe fn state(hwnd: HWND) -> Option<&'static mut TaskView> {
    let pointer = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut TaskView;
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
        WM_CREATE => match TaskView::new(hwnd) {
            Ok(view) => {
                let pointer = Box::into_raw(Box::new(view));
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, pointer as isize);
                LRESULT(0)
            }
            Err(_) => LRESULT(-1),
        },
        WM_PAINT => {
            if let Some(view) = state(hwnd) {
                view.paint();
            }
            LRESULT(0)
        }
        WM_SIZE => {
            if let Some(view) = state(hwnd) {
                let size = view
                    .target
                    .as_ref()
                    .map(|target| target.GetSize())
                    .unwrap_or_default();
                if !view.cards.is_empty() && size.width > 0.0 {
                    view.layout(size);
                    view.update_thumbnails();
                }
            }
            let _ = InvalidateRect(Some(hwnd), None, false);
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_KEYDOWN => {
            if wparam.0 as u16 == VK_ESCAPE.0 {
                hide(hwnd);
            }
            LRESULT(0)
        }
        WM_ACTIVATE => {
            if (wparam.0 & 0xFFFF) as u32 == WA_INACTIVE {
                hide(hwnd);
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            if let Some(view) = state(hwnd) {
                let (x, y) = mouse_dips(hwnd, lparam);
                let size = view
                    .target
                    .as_ref()
                    .map(|target| target.GetSize())
                    .unwrap_or_default();
                let hovered = view.card_at(x, y);
                let strip = view.strip_at(size, x, y);
                if hovered != view.hovered || strip != view.strip_hovered {
                    view.hovered = hovered;
                    view.strip_hovered = strip;
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let mut chosen = None;
            let mut desktop_action = None;
            if let Some(view) = state(hwnd) {
                let (x, y) = mouse_dips(hwnd, lparam);
                let size = view
                    .target
                    .as_ref()
                    .map(|target| target.GetSize())
                    .unwrap_or_default();
                match view.strip_at(size, x, y) {
                    Some(0) => desktop_action = Some(0u8),
                    Some(1) => desktop_action = Some(1),
                    Some(_) => desktop_action = Some(2),
                    None => {
                        if let Some(index) = view.card_at(x, y) {
                            chosen = Some(view.cards[index].hwnd);
                        }
                    }
                }
            }
            match desktop_action {
                Some(0) => {
                    crate::desktops::previous();
                    hide(hwnd);
                }
                Some(1) => {
                    crate::desktops::next();
                    hide(hwnd);
                }
                Some(_) => {
                    crate::desktops::create();
                    hide(hwnd);
                }
                None => {
                    hide(hwnd);
                    if let Some(target) = chosen {
                        activate(target);
                    }
                }
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            hide(hwnd);
            LRESULT(0)
        }
        WM_DESTROY => {
            let pointer = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut TaskView;
            if !pointer.is_null() {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                let mut view = Box::from_raw(pointer);
                view.release_thumbnails();
                drop(view);
            }
            VIEW_HWND.store(0, Ordering::Relaxed);
            VISIBLE.store(false, Ordering::Relaxed);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, message, wparam, lparam),
    }
}

unsafe fn format(factory: &IDWriteFactory, size: f32) -> windows::core::Result<IDWriteTextFormat> {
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
    format.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
    format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
    format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
    Ok(format)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view_with(cards: usize, width: f32, height: f32) -> TaskView {
        let mut view = unsafe {
            TaskView {
                hwnd: HWND::default(),
                d2d: crate::gfx::factories().expect("factories").0,
                target: None,
                background: None,
                card: None,
                card_hover: None,
                text: None,
                muted: None,
                accent: None,
                title_format: crate::gfx::factories()
                    .and_then(|(_, dwrite)| format(&dwrite, 12.0))
                    .expect("format"),
                hint_format: crate::gfx::factories()
                    .and_then(|(_, dwrite)| format(&dwrite, 11.0))
                    .expect("format"),
                cards: Vec::new(),
                strip_hovered: None,
                hovered: None,
                origin: POINT { x: 0, y: 0 },
            }
        };
        for _ in 0..cards {
            view.cards.push(Card {
                hwnd: HWND::default(),
                title_wide: Vec::new(),
                rect: D2D_RECT_F::default(),
                thumb: 0,
            });
        }
        view.layout(D2D_SIZE_F { width, height });
        view
    }

    #[test]
    fn grid_keeps_cards_inside_the_monitor() {
        let view = view_with(6, 1920.0, 1080.0);
        assert_eq!(view.cards.len(), 6);
        for card in &view.cards {
            assert!(card.rect.left >= 0.0, "card outside the left edge");
            assert!(card.rect.top >= 0.0, "card outside the top edge");
            assert!(card.rect.right <= 1920.0, "card outside the right edge");
            assert!(card.rect.bottom <= 1080.0, "card outside the bottom edge");
            assert!(card.rect.right - card.rect.left > 120.0);
        }
    }

    #[test]
    fn cards_do_not_overlap() {
        let view = view_with(9, 2560.0, 1440.0);
        for (index, left) in view.cards.iter().enumerate() {
            for right in view.cards.iter().skip(index + 1) {
                let separated = left.rect.right <= right.rect.left
                    || right.rect.right <= left.rect.left
                    || left.rect.bottom <= right.rect.top
                    || right.rect.bottom <= left.rect.top;
                assert!(separated, "cards overlap");
            }
        }
    }

    #[test]
    fn hit_test_matches_card_bounds() {
        let view = view_with(3, 1920.0, 1080.0);
        let first = view.cards[0].rect;
        let inside = view.card_at(first.left + 5.0, first.top + 5.0);
        assert_eq!(inside, Some(0));
        let outside = view.card_at(1.0, 1.0);
        assert_eq!(outside, None);
    }
}

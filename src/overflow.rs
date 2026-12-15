#![allow(unsafe_op_in_unsafe_fn)]

//! "Hidden icons" flyout — the panel behind the taskbar chevron.
//!
//! Windows 11 no longer opens a menu there: it slides out a small grid with
//! every tray icon that is not drawn inline, the same click goes to the owning
//! application (`NIN_SELECT` / `WM_CONTEXTMENU`), and the panel closes as soon
//! as it loses focus or an icon is used.

use std::mem::size_of;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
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
use windows::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, SetCapture, SetFocus, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_ESCAPE,
};
use windows::Win32::UI::Shell::{ABE_BOTTOM, ABE_TOP};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{Interface, PCWSTR, w};

const CLASS_NAME: PCWSTR = w!("RustShellOverflow");
const WINDOW_TITLE: PCWSTR = w!("RustShell Hidden Icons");

/// Windows 11 draws four icons per row.
const COLUMNS: usize = 4;
const CELL: f32 = 40.0;
const GAP: f32 = 4.0;
const PADDING: f32 = 8.0;
const ICON: f32 = 20.0;
const EDGE_GAP: f32 = 8.0;
const CLOSE_GUARD_MILLIS: u64 = 250;
/// Not exported by the `windows` crate, but the flyout needs it for hover exit.
const WM_MOUSELEAVE: u32 = 0x02A3;

static WINDOW_HWND: AtomicIsize = AtomicIsize::new(0);
static VISIBLE: AtomicBool = AtomicBool::new(false);
static LAST_CLOSED_MS: AtomicIsize = AtomicIsize::new(0);
static CLASS_REGISTERED: AtomicBool = AtomicBool::new(false);

struct Overflow {
    hwnd: HWND,
    d2d: ID2D1Factory,
    target: Option<ID2D1HwndRenderTarget>,
    gdi: Option<ID2D1GdiInteropRenderTarget>,
    background: Option<ID2D1SolidColorBrush>,
    border: Option<ID2D1SolidColorBrush>,
    hover: Option<ID2D1SolidColorBrush>,
    icons: Vec<usize>,
    hovered: Option<usize>,
    /// Icon being dragged out of the panel, and whether the pointer left it.
    dragging: Option<usize>,
    drag_outside: bool,
    anchor: RECT,
    edge: u32,
    dpi: u32,
}

impl Overflow {
    unsafe fn new(hwnd: HWND) -> windows::core::Result<Self> {
        let (d2d, _) = crate::gfx::factories()?;
        Ok(Self {
            hwnd,
            d2d,
            target: None,
            gdi: None,
            background: None,
            border: None,
            hover: None,
            icons: Vec::new(),
            hovered: None,
            dragging: None,
            drag_outside: false,
            anchor: RECT::default(),
            edge: ABE_BOTTOM,
            dpi: 96,
        })
    }

    /// Refreshes the icon list; returns true when it changed.
    fn reload(&mut self) -> bool {
        let icons = crate::tray::overflow_indices(crate::tray::INLINE_LIMIT);
        if icons == self.icons {
            return false;
        }
        self.icons = icons;
        true
    }

    fn columns(&self) -> usize {
        self.icons.len().clamp(1, COLUMNS)
    }

    fn rows(&self) -> usize {
        let columns = self.columns();
        self.icons.len().max(1).div_ceil(columns)
    }

    fn panel_size(&self) -> (f32, f32) {
        let columns = self.columns() as f32;
        let rows = self.rows() as f32;
        (
            PADDING * 2.0 + columns * CELL + (columns - 1.0) * GAP,
            PADDING * 2.0 + rows * CELL + (rows - 1.0) * GAP,
        )
    }

    fn cell_rect(&self, position: usize) -> D2D_RECT_F {
        let columns = self.columns();
        let column = position % columns;
        let row = position / columns;
        let left = PADDING + column as f32 * (CELL + GAP);
        let top = PADDING + row as f32 * (CELL + GAP);
        D2D_RECT_F {
            left,
            top,
            right: left + CELL,
            bottom: top + CELL,
        }
    }

    fn hit_test(&self, x: f32, y: f32) -> Option<usize> {
        (0..self.icons.len()).find(|position| {
            let rect = self.cell_rect(*position);
            x >= rect.left && x < rect.right && y >= rect.top && y < rect.bottom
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
                crate::trace::line("overflow: render target lost on resize, rebuilding");
                self.target = None;
            }
            return Err(error);
        }

        // Rebuild the brushes so a theme or accent change shows up on reopen.
        if let Some(target) = &self.target {
            let theme = crate::theme::Theme::effective();
            self.background = Some(target.CreateSolidColorBrush(&crate::theme::flyout(), None)?);
            self.border = Some(target.CreateSolidColorBrush(&theme.border, None)?);
            self.hover = Some(target.CreateSolidColorBrush(&theme.hover, None)?);
        }
        Ok(())
    }

    unsafe fn place(&mut self) {
        let scale = self.dpi.max(96) as f32 / 96.0;
        let (width_dip, height_dip) = self.panel_size();
        let width = (width_dip * scale).round() as i32;
        let height = (height_dip * scale).round() as i32;
        let gap = (EDGE_GAP * scale).round() as i32;

        let monitor = MonitorFromRect(&self.anchor, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !GetMonitorInfoW(monitor, &mut info).as_bool() {
            return;
        }
        let work = info.rcWork;

        // Windows 11 centres the panel on the chevron.
        let centre = (self.anchor.left + self.anchor.right) / 2;
        let x = (centre - width / 2).max(work.left).min(work.right - width);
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

    unsafe fn draw(&mut self) {
        let Some(target) = self.target.clone() else {
            return;
        };
        let size = target.GetSize();
        target.BeginDraw();
        let background = self.background.clone();
        let border = self.border.clone();
        let hover = self.hover.clone();
        if let Some(brush) = &background {
            target.Clear(Some(&brush.GetColor()));
        }
        if let Some(brush) = &border {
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
            target.DrawRoundedRectangle(&rounded, brush, 1.0, None);
        }
        if let (Some(brush), Some(hovered)) = (&hover, self.hovered) {
            let rounded = D2D1_ROUNDED_RECT {
                rect: self.cell_rect(hovered),
                radiusX: 4.0,
                radiusY: 4.0,
            };
            target.FillRoundedRectangle(&rounded, brush);
        }

        self.draw_icons(&target);

        if crate::gfx::end_frame(&target) {
            crate::trace::line("overflow: display device lost, rebuilding target");
            self.target = None;
        }
    }

    unsafe fn draw_icons(&self, target: &ID2D1HwndRenderTarget) {
        let Some(gdi) = &self.gdi else {
            crate::trace::line("overflow: no gdi interop");
            return;
        };
        let _ = target;
        let dpi = GetDpiForWindow(self.hwnd).max(96) as f32;
        let scale = dpi / 96.0;
        let Ok(hdc) = gdi.GetDC(D2D1_DC_INITIALIZE_MODE_COPY) else {
            crate::trace::line("overflow: GetDC failed");
            return;
        };
        for (position, index) in self.icons.iter().enumerate() {
            let Some(icon) = crate::tray::icon_at(*index) else {
                continue;
            };
            let cell = self.cell_rect(position);
            let pixels = (ICON * scale).round().max(1.0) as i32;
            let center_x = (cell.left + cell.right) * 0.5;
            let center_y = (cell.top + cell.bottom) * 0.5;
            let x = ((center_x - ICON * 0.5) * scale).round() as i32;
            let y = ((center_y - ICON * 0.5) * scale).round() as i32;
            let _ = DrawIconEx(hdc, x, y, icon, pixels, pixels, 0, None, DI_NORMAL);
        }
        let _ = gdi.ReleaseDC(None);
    }
}

fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

/// True while the flyout is on screen.
pub fn is_open() -> bool {
    VISIBLE.load(Ordering::Relaxed)
}

unsafe fn hide(hwnd: HWND) {
    let _ = ReleaseCapture();
    let _ = ShowWindow(hwnd, SW_HIDE);
    crate::tooltip::hide();
    if let Some(state) = state(hwnd) {
        state.hovered = None;
    }
    VISIBLE.store(false, Ordering::Relaxed);
    LAST_CLOSED_MS.store(now_millis() as isize, Ordering::Relaxed);
}

/// Opens (or closes) the panel above the chevron.
pub unsafe fn toggle(anchor: RECT, edge: u32, dpi: u32) {
    let hwnd = match ensure_window() {
        Ok(hwnd) => hwnd,
        Err(error) => {
            crate::trace::line(&format!("overflow: create failed: {error:?}"));
            return;
        }
    };

    if IsWindowVisible(hwnd).as_bool() {
        hide(hwnd);
        return;
    }
    let closed = LAST_CLOSED_MS.load(Ordering::Relaxed) as u64;
    if now_millis().saturating_sub(closed) < CLOSE_GUARD_MILLIS {
        return;
    }

    if let Some(state) = state(hwnd) {
        if state.reload() && state.icons.is_empty() {
            return;
        }
        state.anchor = anchor;
        state.edge = edge;
        state.dpi = dpi;
        state.hovered = None;
        state.place();
    }

    let _ = ShowWindow(hwnd, SW_SHOW);
    crate::anim::fade_in(hwnd);
    let _ = SetForegroundWindow(hwnd);
    let _ = SetFocus(Some(hwnd));
    VISIBLE.store(true, Ordering::Relaxed);
    let _ = InvalidateRect(Some(hwnd), None, false);
    crate::trace::line(&format!(
        "overflow: open icons={}",
        state(hwnd).map(|state| state.icons.len()).unwrap_or(0)
    ));
}

/// Re-layouts the panel when tray icons appear or disappear while it is open.
pub unsafe fn repaint() {
    let handle = WINDOW_HWND.load(Ordering::Relaxed);
    if handle == 0 {
        return;
    }
    let hwnd = HWND(handle as *mut _);
    if !IsWindowVisible(hwnd).as_bool() {
        return;
    }
    if let Some(state) = state(hwnd) {
        if state.reload() {
            state.hovered = None;
            state.place();
        }
        let _ = InvalidateRect(Some(hwnd), None, false);
    }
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
        WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
        CLASS_NAME,
        WINDOW_TITLE,
        WS_POPUP,
        0,
        0,
        120,
        120,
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

unsafe fn state(hwnd: HWND) -> Option<&'static mut Overflow> {
    let pointer = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Overflow;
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
    if crate::anim::handle(hwnd, message, wparam) {
        return LRESULT(0);
    }
    match message {
        WM_CREATE => match Overflow::new(hwnd) {
            Ok(state_value) => {
                let pointer = Box::into_raw(Box::new(state_value));
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, pointer as isize);
                LRESULT(0)
            }
            Err(_) => LRESULT(-1),
        },
        WM_PAINT => {
            if let Some(state) = state(hwnd) {
                state.paint();
            }
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_ACTIVATE => {
            if (wparam.0 & 0xFFFF) as u32 == WA_INACTIVE {
                hide(hwnd);
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            if wparam.0 as u16 == VK_ESCAPE.0 {
                hide(hwnd);
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let mut changed = false;
            if let Some(state) = state(hwnd) {
                let (x, y) = mouse_dips(hwnd, lparam);
                let hovered = state.hit_test(x, y);
                if hovered != state.hovered {
                    state.hovered = hovered;
                    changed = true;
                }
                // Re-show on every move: the taskbar hides tooltips when the
                // pointer leaves the bar, which happens when entering the panel.
                match hovered.and_then(|position| state.icons.get(position).copied()) {
                    Some(index) => match crate::tray::tip_at(index) {
                        Some(label) if !label.is_empty() => crate::tooltip::show(&label),
                        _ => crate::tooltip::hide(),
                    },
                    None => crate::tooltip::hide(),
                }
                let mut track = TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                let _ = TrackMouseEvent(&mut track);
            }
            if changed {
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            if let Some(state) = state(hwnd) {
                if state.dragging.is_some() {
                    state.drag_outside = true;
                }
            }
            if let Some(state) = state(hwnd) {
                if state.hovered.take().is_some() {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            }
            crate::tooltip::hide();
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            if let Some(state) = state(hwnd) {
                let (x, y) = mouse_dips(hwnd, lparam);
                state.dragging = state.hit_test(x, y);
                state.drag_outside = false;
                if state.dragging.is_some() {
                    let _ = SetCapture(hwnd);
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let mut drag_release: Option<(usize, bool)> = None;
            if let Some(state) = state(hwnd) {
                let (x, y) = mouse_dips(hwnd, lparam);
                if let Some(position) = state.dragging.take() {
                    let _ = ReleaseCapture();
                    let size = state
                        .target
                        .as_ref()
                        .map(|t| t.GetSize())
                        .unwrap_or_default();
                    let inside = x >= 0.0 && y >= 0.0 && x < size.width && y < size.height;
                    if let Some(icon) = state.icons.get(position).copied() {
                        drag_release = Some((icon, inside));
                    }
                }
                if let Some(position) = state.hit_test(x, y) {
                    if let Some(index) = state.icons.get(position).copied() {
                        crate::trace::line(&format!("overflow: click icon {}", index + 1));
                        hide(hwnd);
                        crate::tray::activate(index, false);
                    }
                }
            }
            if let Some((icon, inside)) = drag_release {
                // Dropping outside the panel means "put this on the taskbar".
                if !inside {
                    crate::tray::set_user_hidden(icon, false);
                    crate::trace::line(&format!("overflow: icon {} pinned inline", icon + 1));
                    hide(hwnd);
                }
            }
            LRESULT(0)
        }
        WM_RBUTTONUP => {
            if let Some(state) = state(hwnd) {
                let (x, y) = mouse_dips(hwnd, lparam);
                if let Some(position) = state.hit_test(x, y) {
                    if let Some(index) = state.icons.get(position).copied() {
                        crate::trace::line(&format!("overflow: context icon {}", index + 1));
                        hide(hwnd);
                        crate::tray::activate(index, true);
                    }
                }
            }
            LRESULT(0)
        }
        WM_DPICHANGED => {
            let suggested = &*(lparam.0 as *const RECT);
            let _ = SetWindowPos(
                hwnd,
                None,
                suggested.left,
                suggested.top,
                suggested.right - suggested.left,
                suggested.bottom - suggested.top,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
            LRESULT(0)
        }
        WM_DESTROY => {
            WINDOW_HWND.store(0, Ordering::Relaxed);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, message, wparam, lparam),
    }
}

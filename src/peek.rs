#![allow(unsafe_op_in_unsafe_fn)]

//! Aero Peek: hovering the show-desktop strip covers the monitor with a live
//! DWM thumbnail of the desktop window, so the desktop shows through every
//! window without minimising anything.
//!
//! The overlay is `WS_EX_TRANSPARENT | WS_EX_NOACTIVATE`, therefore it never
//! takes the mouse or the focus away from whatever is under the pointer, and a
//! watchdog hides it even if a `WM_MOUSELEAVE` is lost.

use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWM_THUMBNAIL_PROPERTIES, DwmRegisterThumbnail, DwmUnregisterThumbnail,
    DwmUpdateThumbnailProperties,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateSolidBrush, DeleteObject, EndPaint, FillRect, GetMonitorInfoW, HGDIOBJ,
    HMONITOR, InvalidateRect, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
    PAINTSTRUCT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::PCWSTR;

const CLASS_NAME: PCWSTR = windows::core::w!("RustShellPeek");
const WINDOW_TITLE: PCWSTR = windows::core::w!("RustShell Peek");

const DWM_TNP_RECTDESTINATION: u32 = 0x0000_0001;
const DWM_TNP_RECTSOURCE: u32 = 0x0000_0002;
const DWM_TNP_VISIBLE: u32 = 0x0000_0008;

/// The overlay never survives longer than this on its own.
const WATCHDOG_MS: u64 = 45_000;

static WINDOW_HWND: AtomicIsize = AtomicIsize::new(0);
static VISIBLE: AtomicBool = AtomicBool::new(false);
static THUMB: AtomicIsize = AtomicIsize::new(0);
static SHOWN_MS: AtomicU64 = AtomicU64::new(0);
static CLASS_REGISTERED: AtomicBool = AtomicBool::new(false);

fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

pub fn is_visible() -> bool {
    VISIBLE.load(Ordering::Relaxed)
}

/// Shows the desktop over `monitor` without touching any window.
pub unsafe fn show(monitor: HMONITOR) {
    let hwnd = match ensure_window() {
        Ok(hwnd) => hwnd,
        Err(error) => {
            crate::trace::line(&format!("peek: cannot create the overlay: {error}"));
            return;
        }
    };
    let monitor = if monitor.is_invalid() {
        MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST)
    } else {
        monitor
    };
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if !GetMonitorInfoW(monitor, &mut info).as_bool() {
        return;
    }
    let area = info.rcWork;

    let _ = SetWindowPos(
        hwnd,
        Some(HWND_TOPMOST),
        area.left,
        area.top,
        (area.right - area.left).max(1),
        (area.bottom - area.top).max(1),
        SWP_NOACTIVATE | SWP_SHOWWINDOW,
    );
    let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);

    let mut client = RECT::default();
    let _ = GetClientRect(hwnd, &mut client);
    let destination = RECT {
        left: 0,
        top: 0,
        right: client.right,
        bottom: client.bottom,
    };

    // The desktop window is what the wallpaper is painted into; thumbnailing it
    // gives a real, live copy of the desktop instead of a screenshot.
    let source = desktop_window();
    if !source.is_invalid() && !register_thumbnail(hwnd, source, area, destination) {
        crate::trace::line("peek: no thumbnail for the desktop window");
    }
    let _ = InvalidateRect(Some(hwnd), None, false);
    VISIBLE.store(true, Ordering::Relaxed);
    SHOWN_MS.store(now_millis(), Ordering::Relaxed);
    crate::trace::line(&format!(
        "peek: shown on {}-{} at {},{}",
        area.right - area.left,
        area.bottom - area.top,
        area.left,
        area.top
    ));
}

pub unsafe fn hide() {
    if !VISIBLE.swap(false, Ordering::Relaxed) {
        return;
    }
    let handle = WINDOW_HWND.load(Ordering::Relaxed);
    if handle == 0 {
        return;
    }
    let hwnd = HWND(handle as *mut _);
    unregister_thumbnail();
    let _ = ShowWindow(hwnd, SW_HIDE);
    crate::trace::line("peek: hidden");
}

/// Hides the overlay if it has been up for too long, so a lost mouse message
/// cannot leave the desktop covered. Called from the bar's one-second tick.
pub fn watchdog() {
    if !is_visible() {
        return;
    }
    let shown = SHOWN_MS.load(Ordering::Relaxed);
    if now_millis().saturating_sub(shown) > WATCHDOG_MS {
        unsafe { hide() };
    }
}

unsafe fn register_thumbnail(hwnd: HWND, source: HWND, area: RECT, destination: RECT) -> bool {
    unregister_thumbnail();
    let thumbnail = match DwmRegisterThumbnail(hwnd, source) {
        Ok(thumbnail) => thumbnail,
        Err(_) => return false,
    };
    let mut source_rect = RECT::default();
    if GetWindowRect(source, &mut source_rect).is_err() {
        let _ = DwmUnregisterThumbnail(thumbnail);
        return false;
    }
    // Both rectangles are in pixels; the source rectangle selects this monitor
    // inside a desktop window that spans the whole virtual screen.
    let properties = DWM_THUMBNAIL_PROPERTIES {
        dwFlags: DWM_TNP_RECTDESTINATION | DWM_TNP_RECTSOURCE | DWM_TNP_VISIBLE,
        rcDestination: destination,
        rcSource: RECT {
            left: area.left - source_rect.left,
            top: area.top - source_rect.top,
            right: area.right - source_rect.left,
            bottom: area.bottom - source_rect.top,
        },
        opacity: 255,
        fVisible: true.into(),
        fSourceClientAreaOnly: false.into(),
    };
    if DwmUpdateThumbnailProperties(thumbnail, &properties).is_err() {
        let _ = DwmUnregisterThumbnail(thumbnail);
        return false;
    }
    THUMB.store(thumbnail, Ordering::Relaxed);
    true
}

unsafe fn unregister_thumbnail() {
    let thumbnail = THUMB.swap(0, Ordering::Relaxed);
    if thumbnail != 0 {
        let _ = DwmUnregisterThumbnail(thumbnail);
    }
}

/// The desktop window: `Progman`, or the `WorkerW` that actually paints the
/// wallpaper when the shell moved it there.
unsafe fn desktop_window() -> HWND {
    let shell = GetShellWindow();
    if !shell.is_invalid() {
        return shell;
    }
    let mut found = HWND::default();
    let _ = EnumWindows(
        Some(find_worker_w),
        LPARAM(&mut found as *mut HWND as isize),
    );
    found
}

unsafe extern "system" fn find_worker_w(hwnd: HWND, lparam: LPARAM) -> windows::core::BOOL {
    let slot = &mut *(lparam.0 as *mut HWND);
    if slot.is_invalid() {
        let mut class = [0u16; 32];
        let length = GetClassNameW(hwnd, &mut class);
        if length > 0 && String::from_utf16_lossy(&class[..length as usize]) == "WorkerW" {
            // The wallpaper host is the WorkerW with no visible child window.
            let child = GetWindow(hwnd, GW_CHILD).unwrap_or_default();
            if child.is_invalid() && IsWindowVisible(hwnd).as_bool() {
                *slot = hwnd;
            }
        }
    }
    windows::core::BOOL(1)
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
        WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT,
        CLASS_NAME,
        WINDOW_TITLE,
        WS_POPUP,
        0,
        0,
        100,
        100,
        None,
        None,
        Some(HINSTANCE(instance.0)),
        None,
    )?;
    WINDOW_HWND.store(hwnd.0 as isize, Ordering::Relaxed);
    Ok(hwnd)
}

unsafe extern "system" fn wndproc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            // The thumbnail is composited by DWM; the fill only shows for the
            // moment before it arrives, so keep it dark rather than white.
            let mut paint = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut paint);
            let mut rect = RECT::default();
            let _ = GetClientRect(hwnd, &mut rect);
            let brush = CreateSolidBrush(windows::Win32::Foundation::COLORREF(0x0020_2020));
            if !brush.is_invalid() {
                let _ = FillRect(hdc, &rect, brush);
                let _ = DeleteObject(HGDIOBJ(brush.0));
            }
            let _ = EndPaint(hwnd, &paint);
            LRESULT(0)
        }
        WM_CLOSE => {
            hide();
            LRESULT(0)
        }
        WM_DESTROY => {
            unregister_thumbnail();
            WINDOW_HWND.store(0, Ordering::Relaxed);
            VISIBLE.store(false, Ordering::Relaxed);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, message, wparam, lparam),
    }
}

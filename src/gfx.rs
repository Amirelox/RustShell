#![allow(unsafe_op_in_unsafe_fn)]

use std::cell::RefCell;

use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::Graphics::Direct2D::{
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1CreateFactory, ID2D1Factory, ID2D1HwndRenderTarget,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWriteCreateFactory, IDWriteFactory,
};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};

thread_local! {
    static FACTORIES: RefCell<Option<(ID2D1Factory, IDWriteFactory)>> =
        const { RefCell::new(None) };
}

/// Effective DPI of a monitor (per-monitor DPI, never below 96).
pub unsafe fn monitor_dpi(monitor: HMONITOR) -> f32 {
    let mut dpi_x = 0u32;
    let mut dpi_y = 0u32;
    if GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y).is_ok() {
        return dpi_x.max(96) as f32;
    }
    96.0
}

pub unsafe fn dpi_at(point: POINT) -> f32 {
    monitor_dpi(MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST))
}

/// Applies the rectangle Windows suggests on `WM_DPICHANGED`; without this the
/// system bitmap-scales popup windows on mixed DPI setups and they look blurry.
pub unsafe fn apply_dpi_suggestion(hwnd: HWND, lparam: windows::Win32::Foundation::LPARAM) -> bool {
    let pointer = lparam.0 as *const windows::Win32::Foundation::RECT;
    if pointer.is_null() {
        return false;
    }
    let rect = *pointer;
    let width = rect.right - rect.left;
    let height = rect.bottom - rect.top;
    if width <= 0 || height <= 0 {
        return false;
    }
    let _ = windows::Win32::UI::WindowsAndMessaging::SetWindowPos(
        hwnd,
        None,
        rect.left,
        rect.top,
        width,
        height,
        windows::Win32::UI::WindowsAndMessaging::SWP_NOZORDER
            | windows::Win32::UI::WindowsAndMessaging::SWP_NOACTIVATE,
    );
    true
}

/// Work area of the monitor that contains `point`.
pub unsafe fn work_area_at(point: POINT) -> windows::Win32::Foundation::RECT {
    let monitor = MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST);
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if GetMonitorInfoW(monitor, &mut info).as_bool() {
        info.rcWork
    } else {
        windows::Win32::Foundation::RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        }
    }
}

/// Error codes that mean the Direct2D device behind a render target is gone.
/// Sleep/resume, a driver reset and a display mode change all surface as one of
/// these; the target and every brush created from it are dead with the device.
const D2DERR_RECREATE_TARGET: u32 = 0x8899_000C;
const DXGI_ERROR_DEVICE_REMOVED: u32 = 0x887A_0005;
const DXGI_ERROR_DEVICE_RESET: u32 = 0x887A_0007;
const DXGI_ERROR_DRIVER_INTERNAL_ERROR: u32 = 0x887A_0020;

/// True when `code` reports a lost device rather than a recoverable failure.
pub fn device_lost(code: windows::core::HRESULT) -> bool {
    matches!(
        code.0 as u32,
        D2DERR_RECREATE_TARGET
            | DXGI_ERROR_DEVICE_REMOVED
            | DXGI_ERROR_DEVICE_RESET
            | DXGI_ERROR_DRIVER_INTERNAL_ERROR
    )
}

/// Ends a Direct2D frame and reports whether the target died with it.
///
/// A Direct2D hwnd render target never recovers on its own: once `EndDraw` (or
/// `Resize`) returns a device-lost code, every later paint is discarded and the
/// window stays black. Callers must drop the target — `self.target = None` —
/// and paint again, which creates a fresh target and fresh brushes.
pub unsafe fn end_frame(target: &ID2D1HwndRenderTarget) -> bool {
    match target.EndDraw(None, None) {
        Ok(()) => false,
        Err(error) => {
            let lost = device_lost(error.code());
            if !lost {
                crate::trace::line(&format!("gfx: EndDraw failed: {error}"));
            }
            lost
        }
    }
}

pub fn factories() -> windows::core::Result<(ID2D1Factory, IDWriteFactory)> {
    FACTORIES.with(|slot| {
        if let Some((d2d, dwrite)) = slot.borrow().as_ref() {
            return Ok((d2d.clone(), dwrite.clone()));
        }

        unsafe {
            let d2d: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            *slot.borrow_mut() = Some((d2d.clone(), dwrite.clone()));
            Ok((d2d, dwrite))
        }
    })
}

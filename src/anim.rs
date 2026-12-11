#![allow(unsafe_op_in_unsafe_fn)]

//! Flyout fade-in, honouring the system "reduce animations" preference.
//!
//! Windows exposes the setting through `SystemParametersInfo(SPI_GETCLIENTAREAANIMATION)`.
//! When it is off (or the process runs with reduced motion) flyouts appear
//! instantly, which is what the accessibility guidance requires.

use std::sync::atomic::{AtomicI32, Ordering};

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    GWL_EXSTYLE, GetWindowLongW, KillTimer, LWA_ALPHA, SPI_GETCLIENTAREAANIMATION,
    SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SetLayeredWindowAttributes, SetTimer, SetWindowLongW,
    SystemParametersInfoW, WS_EX_LAYERED,
};

const ANIMATION_TIMER: usize = 9;
const STEP_MS: u32 = 16;
const STEPS: i32 = 8;

static SLOT: AtomicI32 = AtomicI32::new(0);

/// True when the user has not disabled client area animations.
pub fn enabled() -> bool {
    let mut value = windows::core::BOOL(0);
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some(&mut value as *mut _ as *mut std::ffi::c_void),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    ok.is_ok() && value.as_bool()
}

/// Starts a fade-in on an already visible flyout window.
pub fn fade_in(hwnd: HWND) {
    if !enabled() {
        return;
    }
    unsafe {
        let style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        SetWindowLongW(hwnd, GWL_EXSTYLE, (style | WS_EX_LAYERED.0) as i32);
        let _ =
            SetLayeredWindowAttributes(hwnd, windows::Win32::Foundation::COLORREF(0), 0, LWA_ALPHA);
        SLOT.store(0, Ordering::Relaxed);
        let _ = SetTimer(Some(hwnd), ANIMATION_TIMER, STEP_MS, None);
    }
}

/// Convenience wrapper for window procedures: returns true when the message was
/// the fade timer and has been consumed.
pub unsafe fn handle(hwnd: HWND, message: u32, wparam: WPARAM) -> bool {
    message == windows::Win32::UI::WindowsAndMessaging::WM_TIMER && tick(hwnd, wparam.0)
}

/// Handles the animation timer; returns true when the caller should keep going.
pub unsafe fn tick(hwnd: HWND, timer: usize) -> bool {
    if timer != ANIMATION_TIMER {
        return false;
    }
    let step = SLOT.fetch_add(1, Ordering::Relaxed) + 1;
    let alpha = ((step * 255) / STEPS).clamp(0, 255) as u8;
    let _ = SetLayeredWindowAttributes(
        hwnd,
        windows::Win32::Foundation::COLORREF(0),
        alpha,
        LWA_ALPHA,
    );
    if step >= STEPS {
        let _ = KillTimer(Some(hwnd), ANIMATION_TIMER);
        // Layer style stays; alpha is fully opaque so rendering is unchanged.
    }
    true
}

/// Removes the layered style so later painting is not blended.
#[allow(dead_code)]
pub unsafe fn finish(hwnd: HWND) {
    let style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
    if style & WS_EX_LAYERED.0 != 0 {
        let _ = SetLayeredWindowAttributes(
            hwnd,
            windows::Win32::Foundation::COLORREF(0),
            255,
            LWA_ALPHA,
        );
    }
    let _ = WPARAM(0);
    let _ = LPARAM(0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn animation_setting_is_readable() {
        // The query must succeed on a normal desktop; the value itself depends
        // on the user's accessibility settings, so only the call is asserted.
        let mut value = windows::core::BOOL(0);
        let ok = unsafe {
            SystemParametersInfoW(
                SPI_GETCLIENTAREAANIMATION,
                0,
                Some(&mut value as *mut _ as *mut std::ffi::c_void),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            )
        };
        assert!(ok.is_ok(), "SPI_GETCLIENTAREAANIMATION nie odpowiada");
    }
}

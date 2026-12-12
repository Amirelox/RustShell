#![allow(unsafe_op_in_unsafe_fn)]

//! Virtual desktops.
//!
//! `IVirtualDesktopManager` is the documented (and therefore stable) half of
//! the API: it tells us whether a window lives on the desktop the user is
//! looking at, which is exactly what Task View needs to filter its cards.
//!
//! Enumerating desktops or switching to a specific one requires
//! `IVirtualDesktopManagerInternal`, whose vtable changes between Windows
//! builds. Rather than guess a signature and crash on the next update, the
//! switch goes through the documented keyboard shortcuts (Ctrl+Win+left/right
//! and Ctrl+Win+D). The result is identical for the user.

use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    KEYBD_EVENT_FLAGS, KEYEVENTF_KEYUP, VK_CONTROL, VK_LEFT, VK_LWIN, VK_RIGHT, keybd_event,
};
use windows::Win32::UI::Shell::IVirtualDesktopManager;
use windows::core::GUID;

/// `{AA509086-5CA9-4C25-8F95-589D3C07B48A}` implements `IVirtualDesktopManager`.
const CLSID_VIRTUAL_DESKTOP_MANAGER: GUID =
    GUID::from_u128(0xAA50_9086_5CA9_4C25_8F95_589D_3C07_B48A);

thread_local! {
    static MANAGER: std::cell::RefCell<Option<IVirtualDesktopManager>> =
        const { std::cell::RefCell::new(None) };
}

fn manager() -> Option<IVirtualDesktopManager> {
    if let Some(existing) = MANAGER.with(|slot| slot.borrow().clone()) {
        return Some(existing);
    }
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let created: windows::core::Result<IVirtualDesktopManager> =
            CoCreateInstance(&CLSID_VIRTUAL_DESKTOP_MANAGER, None, CLSCTX_ALL);
        let manager = match created {
            Ok(manager) => manager,
            Err(error) => {
                crate::trace::line(&format!("desktops: CoCreateInstance failed: {error:?}"));
                return None;
            }
        };
        MANAGER.with(|slot| *slot.borrow_mut() = Some(manager.clone()));
        Some(manager)
    }
}

/// True when Windows considers `hwnd` part of the desktop the user is on.
///
/// Windows on a hidden desktop are excluded from Task View, the same way the
/// shell hides them from Alt+Tab.
pub fn is_on_current(hwnd: HWND) -> bool {
    let Some(manager) = manager() else {
        // No virtual desktops available: everything is on the current one.
        return true;
    };
    unsafe {
        manager
            .IsWindowOnCurrentVirtualDesktop(hwnd)
            .map(|value| value.as_bool())
            .unwrap_or(true)
    }
}

/// Sends Ctrl+Win+`key` so Windows itself performs the desktop action.
fn ctrl_win(key: u16) {
    unsafe {
        keybd_event(VK_CONTROL.0 as u8, 0, KEYBD_EVENT_FLAGS(0), 0);
        keybd_event(VK_LWIN.0 as u8, 0, KEYBD_EVENT_FLAGS(0), 0);
        keybd_event(key as u8, 0, KEYBD_EVENT_FLAGS(0), 0);
        keybd_event(key as u8, 0, KEYEVENTF_KEYUP, 0);
        keybd_event(VK_LWIN.0 as u8, 0, KEYEVENTF_KEYUP, 0);
        keybd_event(VK_CONTROL.0 as u8, 0, KEYEVENTF_KEYUP, 0);
    }
}

/// Ctrl+Win+left
pub fn previous() {
    ctrl_win(VK_LEFT.0);
    crate::trace::line("desktops: previous");
}

/// Ctrl+Win+right
pub fn next() {
    ctrl_win(VK_RIGHT.0);
    crate::trace::line("desktops: next");
}

/// Ctrl+Win+D
pub fn create() {
    ctrl_win(b'D' as u16);
    crate::trace::line("desktops: new");
}

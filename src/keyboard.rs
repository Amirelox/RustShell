#![allow(unsafe_op_in_unsafe_fn)]

//! Shell keyboard handling: `Win+T`, `Win+B`, `Win+1..9`, arrow navigation.
//!
//! Windows reserves most `Win+…` combinations for the shell. `RegisterHotKey`
//! silently fails for the ones Explorer already owns, so every registration is
//! logged and the shell keeps working with whatever it managed to grab.

use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};

use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN, RegisterHotKey, UnregisterHotKey, VK_1,
    VK_B, VK_T,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

const CLASS_NAME: PCWSTR = w!("RustShellKeyboard");
const WINDOW_TITLE: PCWSTR = w!("RustShell Keyboard");

/// `Win+T` — focus the taskbar and enter keyboard navigation.
pub const HOTKEY_FOCUS_TASKBAR: i32 = 101;
/// `Win+B` — focus the notification area.
pub const HOTKEY_FOCUS_TRAY: i32 = 102;
/// `Win+1..9` — activate the nth pinned app.
pub const HOTKEY_APP_FIRST: i32 = 110;

static WINDOW_HWND: AtomicIsize = AtomicIsize::new(0);
static CLASS_REGISTERED: AtomicBool = AtomicBool::new(false);
static INSTALLED: AtomicBool = AtomicBool::new(false);

pub unsafe fn install() -> windows::core::Result<()> {
    if INSTALLED.load(Ordering::Relaxed) {
        return Ok(());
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
        WS_EX_TOOLWINDOW,
        CLASS_NAME,
        WINDOW_TITLE,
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
    WINDOW_HWND.store(hwnd.0 as isize, Ordering::Relaxed);

    let mut registered = Vec::new();
    if RegisterHotKey(
        Some(hwnd),
        HOTKEY_FOCUS_TASKBAR,
        MOD_WIN | MOD_NOREPEAT,
        VK_T.0 as u32,
    )
    .is_ok()
    {
        registered.push("Win+T");
    }
    if RegisterHotKey(
        Some(hwnd),
        HOTKEY_FOCUS_TRAY,
        MOD_WIN | MOD_NOREPEAT,
        VK_B.0 as u32,
    )
    .is_ok()
    {
        registered.push("Win+B");
    }

    for index in 0..9 {
        let key = VK_1.0 as u32 + index as u32;
        if RegisterHotKey(
            Some(hwnd),
            HOTKEY_APP_FIRST + index,
            MOD_WIN | MOD_NOREPEAT,
            key,
        )
        .is_ok()
        {
            registered.push("Win+1..9");
        }
    }

    // Alternate navigation for setups where Explorer owns the Win+ shortcuts.
    if RegisterHotKey(
        Some(hwnd),
        HOTKEY_FOCUS_TASKBAR,
        MOD_CONTROL | MOD_ALT | MOD_NOREPEAT,
        VK_T.0 as u32,
    )
    .is_ok()
    {
        registered.push("Ctrl+Alt+T");
    }
    let _ = (MOD_ALT, MOD_CONTROL, MOD_SHIFT);

    INSTALLED.store(true, Ordering::Relaxed);
    crate::trace::line(&format!(
        "keyboard: registered {} hotkeys ({})",
        registered.len(),
        registered.join(", ")
    ));
    Ok(())
}

#[allow(dead_code)]
pub unsafe fn uninstall() {
    let handle = WINDOW_HWND.load(Ordering::Relaxed);
    if handle == 0 {
        return;
    }
    let hwnd = HWND(handle as *mut _);
    for index in 0..9 {
        let _ = UnregisterHotKey(Some(hwnd), HOTKEY_APP_FIRST + index);
    }
    let _ = UnregisterHotKey(Some(hwnd), HOTKEY_FOCUS_TASKBAR);
    let _ = UnregisterHotKey(Some(hwnd), HOTKEY_FOCUS_TRAY);
    let _ = DestroyWindow(hwnd);
    WINDOW_HWND.store(0, Ordering::Relaxed);
    INSTALLED.store(false, Ordering::Relaxed);
}

unsafe extern "system" fn wndproc(
    _hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == WM_HOTKEY {
        let id = wparam.0 as i32;
        match id {
            HOTKEY_FOCUS_TASKBAR => crate::taskbar::focus_bar(false),
            HOTKEY_FOCUS_TRAY => crate::taskbar::focus_bar(true),
            value if (HOTKEY_APP_FIRST..HOTKEY_APP_FIRST + 9).contains(&value) => {
                let index = (value - HOTKEY_APP_FIRST) as usize;
                crate::taskbar::activate_pinned(index);
            }
            _ => {}
        }
        return LRESULT(0);
    }
    DefWindowProcW(_hwnd, message, wparam, lparam)
}

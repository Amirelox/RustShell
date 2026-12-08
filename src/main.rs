#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod launcher;
mod taskbar;

use windows::Win32::Graphics::Gdi::UpdateWindow;
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CS_HREDRAW, CS_VREDRAW, DispatchMessageW, GetMessageW, IDC_ARROW, LoadCursorW, MSG,
    RegisterClassW, SW_SHOWNOACTIVATE, ShowWindow, TranslateMessage, WNDCLASSW,
};
use windows::core::{PCWSTR, w};

pub(crate) const CLASS_NAME: PCWSTR = w!("RustShellTaskbar");
pub(crate) const WINDOW_TITLE: PCWSTR = w!("RustShell Taskbar");

fn main() -> windows::core::Result<()> {
    let config = taskbar::Config::from_args();

    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2)?;
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);

        let instance = GetModuleHandleW(None)?;
        let hinstance = windows::Win32::Foundation::HINSTANCE(instance.0);

        let window_class = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(taskbar::wndproc),
            hInstance: hinstance,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            lpszClassName: CLASS_NAME,
            ..Default::default()
        };
        if RegisterClassW(&window_class) == 0 {
            return Err(windows::core::Error::from_thread());
        }

        taskbar::set_config(config);

        let monitors = taskbar::enumerate_monitors();
        if monitors.is_empty() {
            return Err(windows::core::Error::from_thread());
        }
        for monitor in monitors {
            let hwnd = taskbar::create_window(monitor)?;
            taskbar::initialize(hwnd)?;
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            let _ = UpdateWindow(hwnd);
        }

        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }

        CoUninitialize();
    }

    Ok(())
}

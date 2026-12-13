#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod anim;
mod audio;
mod calendar;
mod desktops;
mod gfx;
mod icons;
mod input;
mod jumplist;
mod keyboard;
mod launcher;
mod menu;
mod names;
mod notify;
mod osd;
mod overflow;
mod peek;
mod pins;
mod previews;
mod progress;
mod quicksettings;
mod settings;
mod taskbar;
mod taskview;
mod theme;
mod tokens;
mod tooltip;
mod trace;
mod tray;
mod wallpaper;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW,
    HWND_MESSAGE, IDC_ARROW, LoadCursorW, MSG, RegisterClassW, TranslateMessage, WINDOW_EX_STYLE,
    WNDCLASSW, WS_POPUP,
};
use windows::core::{PCWSTR, w};

pub(crate) const CLASS_NAME: PCWSTR = w!("RustShellTaskbar");
pub(crate) const WINDOW_TITLE: PCWSTR = w!("RustShell Taskbar");
const HOST_CLASS: PCWSTR = w!("RustShellHost");
const HOST_TITLE: PCWSTR = w!("RustShell Host");

unsafe extern "system" fn host_wndproc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == taskbar::WM_APP_SYNC_MONITORS {
        unsafe {
            taskbar::sync_monitors();
        }
        return LRESULT(0);
    }
    if message == launcher::WM_APP_PRELOAD {
        unsafe {
            launcher::preload();
        }
        return LRESULT(0);
    }
    unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
}

fn main() -> windows::core::Result<()> {
    let mut config = taskbar::Config::from_args();
    for argument in std::env::args().skip(1) {
        if let Some(value) = argument.strip_prefix("--theme=") {
            match value {
                "dark" => theme::set_override(Some(true)),
                "light" => theme::set_override(Some(false)),
                "auto" => theme::set_override(None),
                _ => {}
            }
        }
    }
    trace::init();
    theme::refresh_flyout();
    settings::reload();

    // `--restore-taskbar` is the escape hatch: it shows Explorer's bar again
    // and exits, so a crash in replace mode never locks the user out.
    if std::env::args().any(|argument| argument == "--restore-taskbar") {
        let shown = unsafe { taskbar::force_show_native_taskbars() };
        println!("RustShell: przywrocono {shown} natywnych paskow zadan");
        return Ok(());
    }

    let wallpaper = wallpaper::inspect();
    let wallpaper_broken = matches!(wallpaper.verdict, wallpaper::Verdict::Broken { .. });
    if wallpaper_broken {
        trace::line(&format!("wallpaper: {}", wallpaper::describe(&wallpaper)));
        if std::env::args().any(|argument| argument == "--fix-wallpaper") {
            if let wallpaper::Verdict::Broken {
                fallback: Some(candidate),
            } = &wallpaper.verdict
            {
                if wallpaper::apply(candidate) {
                    trace::line(&format!("wallpaper: restored {candidate}"));
                }
            }
        }
        // A registered appbar resizes the desktop, and that resize makes
        // Windows re-read the missing file and paint black. Float instead.
        if config.reserve_space {
            config.reserve_space = false;
            trace::line(
                "wallpaper: broken reference, falling back to overlay so the desktop is not resized",
            );
        }
    }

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
        let host_class = WNDCLASSW {
            lpfnWndProc: Some(host_wndproc),
            hInstance: hinstance,
            lpszClassName: HOST_CLASS,
            ..Default::default()
        };
        if RegisterClassW(&host_class) == 0 {
            return Err(windows::core::Error::from_thread());
        }
        let host = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            HOST_CLASS,
            HOST_TITLE,
            WS_POPUP,
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            Some(hinstance),
            None,
        )?;
        taskbar::set_host(host);
        let _ = osd::install_hotkeys();
        let _ = keyboard::install();
        if wallpaper_broken {
            notify::push("Wallpaper is missing", &wallpaper::describe(&wallpaper));
        }
        input::refresh();

        if let Ok(tray_host) = tray::ensure_host() {
            // Keep the tray window out of the way of the shell host.
            let _ = windows::Win32::UI::WindowsAndMessaging::ShowWindow(
                tray_host,
                windows::Win32::UI::WindowsAndMessaging::SW_HIDE,
            );
        }
        let arguments: Vec<String> = std::env::args().collect();
        if let Some(value) = arguments
            .iter()
            .find(|argument| argument.starts_with("--tray-demo"))
        {
            let count = value
                .split_once('=')
                .and_then(|(_, value)| value.parse::<usize>().ok())
                .unwrap_or(1);
            // `--tray-demo-hidden=N` registers icons the app marks hidden, so the
            // chevron and the "hidden icons" flyout can be exercised.
            let hidden = value.starts_with("--tray-demo-hidden");
            tray::register_demo_icons(count, hidden);
        }
        if arguments.iter().any(|argument| argument == "--notify-demo") {
            tray::send_demo_balloon();
        }

        taskbar::sync_monitors();
        if taskbar::bar_count() == 0 {
            return Err(windows::core::Error::from_thread());
        }
        settings::watch(host);
        // Flyouts need a bar to anchor to, so these run after the bars exist.
        if arguments.iter().any(|argument| argument == "--qs-demo") {
            taskbar::toggle_quick_settings();
        }
        if arguments.iter().any(|argument| argument == "--panel-demo") {
            taskbar::toggle_notifications();
        }
        if arguments
            .iter()
            .any(|argument| argument == "--progress-demo")
        {
            taskbar::apply_progress_demo();
        }
        if arguments.iter().any(|argument| argument == "--peek-demo") {
            taskbar::peek_demo();
        }
        if arguments
            .iter()
            .any(|argument| argument == "--preview-demo")
        {
            taskbar::preview_demo();
        }
        if taskbar::Config::from_args().replace_native {
            taskbar::hide_native_taskbars();
        }
        let _ = windows::Win32::UI::WindowsAndMessaging::PostMessageW(
            Some(host),
            launcher::WM_APP_PRELOAD,
            WPARAM(0),
            LPARAM(0),
        );

        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }

        CoUninitialize();
    }

    Ok(())
}

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod anim;
mod archive;
mod audio;
mod bench;
mod calendar;
mod desktops;
mod drag;
mod files;
mod fsops;
mod gfx;
mod icons;
mod input;
mod integrate;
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
mod preview;
mod previews;
mod progress;
mod quicksettings;
mod settings;
mod shellmenu;
mod taskbar;
mod taskview;
mod theme;
mod tokens;
mod tooltip;
mod trace;
mod trash;
mod tray;
mod wallpaper;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Ole::{OleInitialize, OleUninitialize};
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
    install_panic_hook();
    let mut config = taskbar::Config::from_args();
    let mut files_request: Option<Option<String>> = None;
    let mut files_only = false;
    let mut unzip_request: Option<String> = None;
    let mut register_mode: Option<bool> = None;
    let mut unregister_mode = false;
    for argument in std::env::args().skip(1) {
        if let Some(value) = argument.strip_prefix("--theme=") {
            match value {
                "dark" => theme::set_override(Some(true)),
                "light" => theme::set_override(Some(false)),
                "auto" => theme::set_override(None),
                _ => {}
            }
        }
        if argument == "--files" || argument == "--files-only" {
            files_request = Some(None);
            files_only |= argument == "--files-only";
        } else if let Some(value) = argument.strip_prefix("--files=") {
            files_request = Some(Some(clean_path_argument(value)));
        } else if let Some(value) = argument.strip_prefix("--files-only=") {
            files_request = Some(Some(clean_path_argument(value)));
            files_only = true;
        } else if let Some(value) = argument.strip_prefix("--files-on=") {
            files::set_monitor(value);
        } else if let Some(value) = argument.strip_prefix("--unzip=") {
            unzip_request = Some(value.to_string());
        } else if argument == "--register" {
            register_mode = Some(false);
        } else if argument == "--register-default" {
            register_mode = Some(true);
        } else if argument == "--unregister" {
            unregister_mode = true;
        }
    }
    trace::init();
    // `--watchdog=<pid>`: helper spawned by `--replace`; waits for the shell
    // and brings Explorer's taskbar back if it dies without restoring it.
    if let Some(value) = std::env::args()
        .skip(1)
        .find_map(|argument| argument.strip_prefix("--watchdog=").map(str::to_string))
    {
        return run_watchdog(value.parse().ok());
    }
    theme::refresh_flyout();
    settings::reload();

    if register_mode.is_some() || unregister_mode {
        let result = if let Some(make_default) = register_mode {
            integrate::register(make_default)
        } else {
            integrate::unregister()
        };
        match result {
            Ok(()) => {
                let text = if unregister_mode {
                    "RustShell: Explorer integration removed"
                } else if register_mode == Some(true) {
                    "RustShell: registered as folder handler"
                } else {
                    "RustShell: registered in folder context menus"
                };
                println!("{text}");
                trace::line(text);
            }
            Err(error) => {
                eprintln!("RustShell: integration failed: {error}");
                trace::line(&format!("integration failed: {error}"));
            }
        }
        return Ok(());
    }

    if files_only {
        return run_files_only(files_request.flatten());
    }

    if std::env::args().any(|argument| argument == "--bench") {
        return bench::run();
    }

    // `--list=<folder>` times our directory enumeration five times and prints
    // the median — the exploration number without opening a window.
    if let Some(path) = std::env::args()
        .skip(1)
        .find_map(|argument| argument.strip_prefix("--list=").map(str::to_string))
    {
        let folder = std::path::PathBuf::from(path);
        let mut samples = Vec::new();
        let mut count = 0;
        for _ in 0..5 {
            let started = std::time::Instant::now();
            count = files::bench_list_directory(&folder);
            samples.push(started.elapsed().as_secs_f64());
        }
        samples.sort_by(|left, right| left.partial_cmp(right).unwrap_or(std::cmp::Ordering::Equal));
        let median = samples[samples.len() / 2];
        println!(
            "list: {count} entries in {:.3} ms ({:.0}/s)  {}",
            median * 1000.0,
            count as f64 / median,
            folder.display()
        );
        return Ok(());
    }

    // `--unzip=archive.zip` extracts with the built-in reader and exits; it is
    // how the DEFLATE path is exercised without opening the UI.
    if let Some(archive) = unzip_request {
        return run_unzip(&archive);
    }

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
        // OleInitialize (not plain CoInitializeEx) is required for DoDragDrop:
        // dragging files out of RustShell Files is an OLE drag operation.
        let _ = OleInitialize(None);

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
        if let Some(path) = &files_request {
            if let Err(error) = files::open(path.as_deref()) {
                trace::line(&format!("files: cannot open: {error}"));
            }
        }
        if taskbar::Config::from_args().replace_native {
            spawn_watchdog();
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

        OleUninitialize();
    }

    Ok(())
}

/// Appends every panic to `%TEMP%\rustshell.log`, even in the release build
/// which has no console to print it to. The default hook stays in place so a
/// debug console still shows the message.
fn install_panic_hook() {
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let thread = std::thread::current();
        let name = thread.name().unwrap_or("unnamed");
        trace::always(&format!("panic in thread {name}: {info}"));
        default_hook(info);
    }));
}

/// `--watchdog=<pid>`: a tiny helper started by `--replace` that waits for the
/// shell process and restores Explorer's taskbar when the shell dies without
/// doing so itself (crash, abort, kill). Exit code 0 means the shell shut down
/// cleanly and already brought the native bars back.
fn run_watchdog(pid: Option<u32>) -> windows::core::Result<()> {
    use windows::Win32::Foundation::{CloseHandle, STILL_ACTIVE};
    use windows::Win32::Storage::FileSystem::SYNCHRONIZE;
    use windows::Win32::System::Threading::{
        GetExitCodeProcess, INFINITE, OpenProcess, PROCESS_ACCESS_RIGHTS,
        PROCESS_QUERY_LIMITED_INFORMATION, WaitForSingleObject,
    };
    let Some(pid) = pid else {
        return Ok(());
    };
    unsafe {
        let Ok(process) = OpenProcess(
            PROCESS_ACCESS_RIGHTS(SYNCHRONIZE.0 | PROCESS_QUERY_LIMITED_INFORMATION.0),
            false,
            pid,
        ) else {
            return Ok(());
        };
        let _ = WaitForSingleObject(process, INFINITE);
        let mut code = 0u32;
        let _ = GetExitCodeProcess(process, &mut code);
        let _ = CloseHandle(process);
        if code == 0 || code == STILL_ACTIVE.0 as u32 {
            return Ok(());
        }
        // A second shell may be taking over; restoring Explorer's bar then
        // would put two taskbars on the screen.
        let another_bar = windows::Win32::UI::WindowsAndMessaging::FindWindowExW(
            None,
            None,
            CLASS_NAME,
            PCWSTR::null(),
        );
        if another_bar.is_ok() {
            trace::always(&format!(
                "watchdog: shell {pid} exited with 0x{code:08X}, another RustShell bar is running"
            ));
            return Ok(());
        }
        let shown = taskbar::force_show_native_taskbars();
        trace::always(&format!(
            "watchdog: shell {pid} exited with 0x{code:08X}; restored {shown} native taskbar(s)"
        ));
    }
    Ok(())
}

/// Starts the watchdog copy of this executable for `--replace` runs: the only
/// mode that hides Explorer's bar, so the only one that needs it.
fn spawn_watchdog() {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let Ok(executable) = std::env::current_exe() else {
        return;
    };
    match std::process::Command::new(executable)
        .arg(format!("--watchdog={}", std::process::id()))
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
    {
        Ok(_) => trace::line("replace: watchdog spawned"),
        Err(error) => trace::line(&format!("replace: watchdog failed to spawn: {error}")),
    }
}

fn clean_path_argument(value: &str) -> String {
    let trimmed = value.trim().trim_matches('"');
    integrate::accepts_existing_directory(trimmed).unwrap_or_else(|| trimmed.to_string())
}

/// `--files-only` runs the file manager without the taskbar. That keeps it
/// usable next to a shell that is already running (and is how it is tested
/// without touching the user's bars).
fn run_files_only(path: Option<String>) -> windows::core::Result<()> {
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2)?;
        let _ = OleInitialize(None);
        files::set_standalone(true);
        files::open(path.as_deref())?;
        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
        OleUninitialize();
    }
    Ok(())
}

/// Extracts `archive` next to itself with the built-in ZIP reader and prints a
/// one-line report. Used to exercise DEFLATE without opening the window.
fn run_unzip(archive: &str) -> windows::core::Result<()> {
    let path = std::path::PathBuf::from(archive);
    let stem = path
        .file_stem()
        .map(|value| value.to_string_lossy().to_string())
        .unwrap_or_else(|| "archive".to_string());
    let destination = path
        .parent()
        .map(|parent| parent.join(&stem))
        .unwrap_or_else(|| std::path::PathBuf::from(&stem));
    match archive::Archive::open(&path) {
        Ok(reader) => {
            let progress = fsops::Progress::new();
            progress.add_total(reader.total_bytes(), reader.entries.len() as u64);
            println!(
                "unzip: {} entries from {}",
                reader.entries.len(),
                path.display()
            );
            let started = std::time::Instant::now();
            match reader.extract(&destination, &progress) {
                Ok(bytes) => {
                    let elapsed = started.elapsed().as_millis();
                    println!(
                        "unzip: {} bytes -> {} in {} ms",
                        bytes,
                        destination.display(),
                        elapsed
                    );
                    trace::line(&format!(
                        "unzip: {} entries, {} bytes in {} ms ({})",
                        reader.entries.len(),
                        bytes,
                        elapsed,
                        destination.display()
                    ));
                }
                Err(error) => println!("unzip extract failed: {error} ({error:?})"),
            }
        }
        Err(error) => println!("unzip open failed: {error} ({error:?})"),
    }
    Ok(())
}

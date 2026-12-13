#![allow(unsafe_op_in_unsafe_fn)]

//! Taskbar settings: the Windows registry, plus this shell's own overrides.
//!
//! Everything Windows exposes under `Explorer\Advanced` is read at start and
//! re-read whenever the key changes (`RegNotifyChangeKeyValue`), so toggling
//! "show seconds in the clock" in Windows Settings takes effect immediately —
//! exactly like the real taskbar.
//!
//! `%APPDATA%\RustShell\taskbar.json` overrides individual values; an explicit
//! value there always wins over the registry.

use std::cell::Cell;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_NOTIFY, KEY_QUERY_VALUE, REG_NOTIFY_CHANGE_LAST_SET, RegCloseKey,
    RegNotifyChangeKeyValue, RegOpenKeyExW,
};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
use windows::core::w;

const ADVANCED: windows::core::PCWSTR =
    w!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced");

/// Bar height in DIP for each `TaskbarSi` value (Windows uses 40 / 48 / 56).
const SIZE_HEIGHTS: [f32; 3] = [40.0, 48.0, 56.0];

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Settings {
    /// `TaskbarAl` = 1: centre the app cluster.
    pub centered: bool,
    /// `TaskbarSi`: 0 small, 1 medium, 2 large.
    pub size_index: u8,
    /// `ShowTaskViewButton`
    pub show_task_view: bool,
    /// `TaskbarDa` - the widgets button.
    pub show_widgets: bool,
    /// `TaskbarMn` - the chat button.
    pub show_chat: bool,
    /// `ShowCopilotButton`
    pub show_copilot: bool,
    /// `EnableAutoTray` - when false every tray icon is shown and the chevron
    /// disappears, the same rule Explorer follows.
    pub auto_tray: bool,
    /// `MMTaskbarMode`: 0 = every monitor, 1 = primary + monitor, 2 = this one.
    pub mm_mode: u8,
    /// `HideClock`
    pub hide_clock: bool,
    /// `ShowSecondsInSystemClock`
    pub clock_seconds: bool,
    /// `TaskbarSd` - the show desktop strip.
    pub show_desktop: bool,
    /// "Show system tray on all displays". Windows keeps the tray, the chevron
    /// and the network/volume cluster on the primary bar only unless this is on.
    pub tray_all_displays: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            centered: true,
            size_index: 1,
            show_task_view: true,
            show_widgets: true,
            show_chat: false,
            show_copilot: false,
            auto_tray: true,
            mm_mode: 0,
            hide_clock: false,
            clock_seconds: false,
            show_desktop: true,
            tray_all_displays: false,
        }
    }
}

impl Settings {
    /// Bar height in DIP implied by `TaskbarSi`.
    pub fn bar_height(&self) -> f32 {
        SIZE_HEIGHTS[self.size_index.min(2) as usize]
    }
}

thread_local! {
    static CURRENT: Cell<Settings> = const { Cell::new(Settings {
        centered: true,
        size_index: 1,
        show_task_view: true,
        show_widgets: true,
        show_chat: false,
        show_copilot: false,
        auto_tray: true,
        mm_mode: 0,
        hide_clock: false,
        clock_seconds: false,
        show_desktop: true,
        tray_all_displays: false,
    }) };
}

/// Latest values, cheap to read from the paint path.
pub fn current() -> Settings {
    CURRENT.with(|slot| slot.get())
}

/// Reads the registry, then applies the JSON overrides on top.
pub fn reload() -> Settings {
    let mut settings = Settings::default();
    if let Some(value) = crate::theme::read_dword(ADVANCED, "TaskbarAl") {
        settings.centered = value != 0;
    }
    if let Some(value) = crate::theme::read_dword(ADVANCED, "TaskbarSi") {
        settings.size_index = value.min(2) as u8;
    }
    if let Some(value) = crate::theme::read_dword(ADVANCED, "ShowTaskViewButton") {
        settings.show_task_view = value != 0;
    }
    if let Some(value) = crate::theme::read_dword(ADVANCED, "TaskbarDa") {
        settings.show_widgets = value != 0;
    }
    if let Some(value) = crate::theme::read_dword(ADVANCED, "TaskbarMn") {
        settings.show_chat = value != 0;
    }
    if let Some(value) = crate::theme::read_dword(ADVANCED, "ShowCopilotButton") {
        settings.show_copilot = value != 0;
    }
    if let Some(value) = crate::theme::read_dword(ADVANCED, "EnableAutoTray") {
        settings.auto_tray = value != 0;
    }
    if let Some(value) = crate::theme::read_dword(ADVANCED, "MMTaskbarMode") {
        settings.mm_mode = value.min(2) as u8;
    }
    if let Some(value) = crate::theme::read_dword(ADVANCED, "HideClock") {
        settings.hide_clock = value != 0;
    }
    if let Some(value) = crate::theme::read_dword(ADVANCED, "ShowSecondsInSystemClock") {
        settings.clock_seconds = value != 0;
    }
    if let Some(value) = crate::theme::read_dword(ADVANCED, "TaskbarSd") {
        settings.show_desktop = value != 0;
    }

    apply_json_overrides(&mut settings, &store_path());
    CURRENT.with(|slot| slot.set(settings));
    settings
}

fn store_path() -> std::path::PathBuf {
    std::env::var("APPDATA")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|_| std::env::temp_dir())
        .join("RustShell")
        .join("taskbar.json")
}

/// A deliberately small reader for a flat JSON object of booleans and numbers:
/// no dependency, no schema, and a broken file simply changes nothing.
fn apply_json_overrides(settings: &mut Settings, path: &std::path::Path) {
    let Ok(text) = std::fs::read_to_string(path) else {
        return;
    };
    for (key, value) in parse_flat_json(&text) {
        match (key.as_str(), value) {
            ("centered", Value::Bool(value)) => settings.centered = value,
            ("sizeIndex", Value::Number(value)) => settings.size_index = value.min(2) as u8,
            ("showTaskView", Value::Bool(value)) => settings.show_task_view = value,
            ("showWidgets", Value::Bool(value)) => settings.show_widgets = value,
            ("showChat", Value::Bool(value)) => settings.show_chat = value,
            ("showCopilot", Value::Bool(value)) => settings.show_copilot = value,
            ("autoTray", Value::Bool(value)) => settings.auto_tray = value,
            ("mmMode", Value::Number(value)) => settings.mm_mode = value.min(2) as u8,
            ("hideClock", Value::Bool(value)) => settings.hide_clock = value,
            ("clockSeconds", Value::Bool(value)) => settings.clock_seconds = value,
            ("showDesktop", Value::Bool(value)) => settings.show_desktop = value,
            ("trayAllDisplays", Value::Bool(value)) => settings.tray_all_displays = value,
            _ => {}
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Value {
    Bool(bool),
    Number(u32),
}

fn parse_flat_json(text: &str) -> Vec<(String, Value)> {
    let mut pairs = Vec::new();
    let mut rest = text;
    while let Some(quote) = rest.find('"') {
        let after = &rest[quote + 1..];
        let Some(end) = after.find('"') else {
            break;
        };
        let key = after[..end].to_string();
        let mut tail = &after[end + 1..];
        if let Some(colon) = tail.find(':') {
            tail = &tail[colon + 1..];
        }
        let trimmed = tail.trim_start();
        let (value, consumed) = if let Some(rest) = trimmed.strip_prefix("true") {
            (Some(Value::Bool(true)), rest)
        } else if let Some(rest) = trimmed.strip_prefix("false") {
            (Some(Value::Bool(false)), rest)
        } else {
            let digits: String = trimmed.chars().take_while(|c| c.is_ascii_digit()).collect();
            if digits.is_empty() {
                (None, trimmed)
            } else {
                (
                    digits.parse::<u32>().ok().map(Value::Number),
                    &trimmed[digits.len()..],
                )
            }
        };
        if let Some(value) = value {
            pairs.push((key, value));
        }
        rest = consumed;
    }
    pairs
}

static WATCHER: AtomicIsize = AtomicIsize::new(0);
static WATCHER_STARTED: AtomicBool = AtomicBool::new(false);

/// Watches the registry in the background and pings `notify` whenever the
/// taskbar settings change, so the bar re-reads them without polling.
pub fn watch(notify: HWND) {
    if WATCHER_STARTED.swap(true, Ordering::Relaxed) {
        return;
    }
    WATCHER.store(notify.0 as isize, Ordering::Relaxed);
    std::thread::spawn(move || unsafe {
        let mut key = HKEY::default();
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            ADVANCED,
            None,
            KEY_NOTIFY | KEY_QUERY_VALUE,
            &mut key,
        )
        .is_err()
        {
            crate::trace::line("settings: cannot open Explorer\\Advanced for watching");
            return;
        }
        loop {
            let event = match windows::Win32::System::Threading::CreateEventW(
                None,
                false,
                false,
                windows::core::PCWSTR::null(),
            ) {
                Ok(event) => event,
                Err(_) => return,
            };
            if RegNotifyChangeKeyValue(key, true, REG_NOTIFY_CHANGE_LAST_SET, Some(event), true)
                .is_err()
            {
                let _ = windows::Win32::Foundation::CloseHandle(event);
                break;
            }
            let wait = windows::Win32::System::Threading::WaitForSingleObject(event, 2000);
            let _ = windows::Win32::Foundation::CloseHandle(event);
            if wait != windows::Win32::Foundation::WAIT_OBJECT_0 {
                // Timeout: rearm. A change wakes us immediately.
                continue;
            }
            let handle = WATCHER.load(Ordering::Relaxed);
            if handle == 0 {
                break;
            }
            crate::trace::line("settings: Explorer\\Advanced changed");
            let _ = PostMessageW(
                Some(HWND(handle as *mut _)),
                crate::taskbar::WM_APP_REFRESH,
                WPARAM(0),
                LPARAM(0),
            );
        }
        let _ = RegCloseKey(key);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_flat_overrides() {
        let pairs =
            parse_flat_json(r#"{ "clockSeconds": true, "sizeIndex": 2, "hideClock": false }"#);
        assert_eq!(pairs.len(), 3);
        assert!(pairs.contains(&("clockSeconds".to_string(), Value::Bool(true))));
        assert!(pairs.contains(&("sizeIndex".to_string(), Value::Number(2))));
        assert!(pairs.contains(&("hideClock".to_string(), Value::Bool(false))));
    }

    #[test]
    fn ignores_garbage() {
        assert!(parse_flat_json("not json at all").is_empty());
        assert!(parse_flat_json("{ \"x\": \"text\" }").is_empty());
    }

    #[test]
    fn size_index_maps_to_measured_heights() {
        let mut settings = Settings::default();
        assert_eq!(settings.bar_height(), 48.0);
        settings.size_index = 0;
        assert_eq!(settings.bar_height(), 40.0);
        settings.size_index = 2;
        assert_eq!(settings.bar_height(), 56.0);
    }
}

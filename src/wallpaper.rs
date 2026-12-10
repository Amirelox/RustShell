//! Wallpaper guard.
//!
//! Windows keeps the desktop wallpaper in `HKCU\Control Panel\Desktop\Wallpaper`
//! and re-reads that file whenever the desktop is resized or repainted. If the
//! file disappeared (moved, cleaned up from Downloads, ...) the cached image is
//! shown until something forces a reload — then the desktop goes black.
//!
//! A taskbar that reserves screen space resizes the desktop, so it is exactly
//! such a trigger. This module detects the broken reference at startup so the
//! shell can avoid becoming the trigger and can tell the user what happened.

use std::path::Path;

use windows::Win32::UI::WindowsAndMessaging::{
    SPIF_SENDCHANGE, SPIF_UPDATEINIFILE, SPI_SETDESKWALLPAPER, SystemParametersInfoW,
};

const DESKTOP_KEY: windows::core::PCWSTR = windows::core::w!("Control Panel\\Desktop");
const WALLPAPERS_KEY: windows::core::PCWSTR =
    windows::core::w!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Wallpapers");

/// What the guard decided from the registry state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// No file configured: a slideshow, a solid colour or Spotlight is active.
    NotConfigured,
    /// The configured file exists, nothing to do.
    Ok,
    /// The configured file is gone; `fallback` is an earlier wallpaper that
    /// still exists on disk.
    Broken { fallback: Option<String> },
}

#[derive(Clone, Debug)]
pub struct Status {
    pub configured: Option<String>,
    pub verdict: Verdict,
}

/// Pure decision logic, so the rules are testable without the registry.
pub fn verdict(configured: Option<&str>, exists: impl Fn(&str) -> bool) -> Verdict {
    let Some(path) = configured.map(str::trim).filter(|path| !path.is_empty()) else {
        return Verdict::NotConfigured;
    };
    if exists(path) {
        Verdict::Ok
    } else {
        Verdict::Broken {
            fallback: None,
        }
    }
}

/// Reads the registry and checks the file on disk.
pub fn inspect() -> Status {
    let configured = crate::theme::read_string(DESKTOP_KEY, "Wallpaper");
    let mut verdict = verdict(configured.as_deref(), |path| Path::new(path).exists());
    if let Verdict::Broken { fallback } = &mut verdict {
        *fallback = history().into_iter().find(|path| Path::new(path).exists());
    }
    Status {
        configured: configured.filter(|path| !path.trim().is_empty()),
        verdict,
    }
}

/// Wallpapers Windows remembers, newest first.
pub fn history() -> Vec<String> {
    (0..5)
        .filter_map(|index| {
            crate::theme::read_string(WALLPAPERS_KEY, &format!("BackgroundHistoryPath{index}"))
        })
        .filter(|path| !path.trim().is_empty())
        .collect()
}

/// Applies a wallpaper through the documented API.
pub fn apply(path: &str) -> bool {
    let wide: Vec<u16> = path.encode_utf16().chain(Some(0)).collect();
    let flags = SPIF_UPDATEINIFILE | SPIF_SENDCHANGE;
    unsafe {
        SystemParametersInfoW(
            SPI_SETDESKWALLPAPER,
            0,
            Some(wide.as_ptr() as *mut std::ffi::c_void),
            flags,
        )
    }
    .is_ok()
}

/// Human readable one liner used in the trace log and notification.
pub fn describe(status: &Status) -> String {
    match (&status.verdict, &status.configured) {
        (Verdict::Broken { fallback }, Some(path)) => match fallback {
            Some(candidate) => format!(
                "tapeta nie istnieje: {path} (kandydat do naprawy: {candidate})"
            ),
            None => format!("tapeta nie istnieje: {path} (brak kopii w historii)"),
        },
        _ => "tapeta OK".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn always_missing(_: &str) -> bool {
        false
    }

    fn always_present(_: &str) -> bool {
        true
    }

    #[test]
    fn empty_configuration_is_not_broken() {
        // Slideshow / solid colour / Spotlight leave the value empty.
        assert_eq!(verdict(None, always_missing), Verdict::NotConfigured);
        assert_eq!(verdict(Some(""), always_missing), Verdict::NotConfigured);
        assert_eq!(verdict(Some("   "), always_missing), Verdict::NotConfigured);
    }

    #[test]
    fn existing_file_is_ok() {
        assert_eq!(
            verdict(Some("C:\\wallpapers\\a.jpg"), always_present),
            Verdict::Ok
        );
    }

    #[test]
    fn missing_file_is_broken() {
        assert_eq!(
            verdict(Some("C:\\deleted\\a.jpg"), always_missing),
            Verdict::Broken { fallback: None }
        );
    }

    #[test]
    fn describe_mentions_the_missing_path() {
        let status = Status {
            configured: Some("C:\\gone\\a.jpg".to_string()),
            verdict: Verdict::Broken {
                fallback: Some("C:\\backup\\b.jpg".to_string()),
            },
        };
        let text = describe(&status);
        assert!(text.contains("C:\\gone\\a.jpg"));
        assert!(text.contains("C:\\backup\\b.jpg"));
    }
}

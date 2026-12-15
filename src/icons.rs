#![allow(unsafe_op_in_unsafe_fn)]

//! Process-wide HICON cache.
//!
//! Windows that report no icon through `WM_GETICON` fall back to the icon of
//! their executable, which is where most of the "generic white window" icons
//! used to come from. Both lookups are cached by key (usually the lowercase
//! executable path) so repeated taskbar refreshes never re-run the
//! `SendMessageTimeout` round trip.

use std::cell::RefCell;
use std::collections::HashMap;
use std::mem::size_of;

use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, WPARAM};
use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_NORMAL;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON, SHGetFileInfoW};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::PCWSTR;

/// Pixel size requested when extracting an icon from an executable image.
const ICON_PIXELS: i32 = 32;

/// Resource id of the icon embedded into `rustshell.exe` by `build.rs`.
const APP_ICON_RESOURCE: usize = 1;

thread_local! {
    static CACHE: RefCell<HashMap<String, HICON>> = RefCell::new(HashMap::new());
}

/// Icon for a taskbar window, cached under `key`.
///
/// The fallback chain is window icon → executable icon → generic application
/// icon. Only real hits are cached; the generic icon is returned without being
/// stored so a window that sets its icon late can still replace it.
pub unsafe fn for_window(hwnd: HWND, key: &str) -> Option<HICON> {
    if let Some(icon) = CACHE.with(|cache| cache.borrow().get(key).copied()) {
        return Some(icon);
    }

    let icon = window_icon(hwnd).or_else(|| file_icon(key));
    if let Some(icon) = icon {
        CACHE.with(|cache| cache.borrow_mut().insert(key.to_string(), icon));
        return Some(icon);
    }

    generic_icon()
}

/// Icon of a file only, used for pinned apps that have no window yet.
pub unsafe fn for_file(key: &str) -> Option<HICON> {
    if crate::pins::is_own_executable(key) {
        // Read the embedded resource directly instead of the shell's file icon
        // cache, which can still hold the old generic icon after a rebuild.
        return app_icon(false);
    }
    if let Some(icon) = CACHE.with(|cache| cache.borrow().get(key).copied()) {
        return Some(icon);
    }
    let icon = file_icon(key)?;
    CACHE.with(|cache| cache.borrow_mut().insert(key.to_string(), icon));
    Some(icon)
}

/// Icon for a pinned app: file icon, else the generic application icon so the
/// button is never blank (packaged apps often hide their executable icon).
pub unsafe fn for_pinned(key: &str) -> Option<HICON> {
    for_file(key).or_else(generic_icon)
}

/// This executable's own icon at the system big or small size, loaded from the
/// resource embedded by `build.rs` (`assets/rustshell.ico`). Falls back to the
/// shell icon of the running image and finally the generic application icon.
pub unsafe fn app_icon(small: bool) -> Option<HICON> {
    if let Ok(module) = GetModuleHandleW(None) {
        let (cx, cy) = if small {
            (GetSystemMetrics(SM_CXSMICON), GetSystemMetrics(SM_CYSMICON))
        } else {
            (GetSystemMetrics(SM_CXICON), GetSystemMetrics(SM_CYICON))
        };
        if let Ok(handle) = LoadImageW(
            Some(HINSTANCE(module.0)),
            PCWSTR(APP_ICON_RESOURCE as *const u16),
            IMAGE_ICON,
            cx.max(16),
            cy.max(16),
            LR_DEFAULTCOLOR,
        ) && !handle.0.is_null()
        {
            return Some(HICON(handle.0));
        }
    }
    if let Ok(executable) = std::env::current_exe()
        && let Some(icon) = file_icon(&executable.to_string_lossy())
    {
        return Some(icon);
    }
    generic_icon()
}

#[cfg(test)]
pub fn cached_count() -> usize {
    CACHE.with(|cache| cache.borrow().len())
}

unsafe fn window_icon(hwnd: HWND) -> Option<HICON> {
    for icon_type in [ICON_BIG, ICON_SMALL2, ICON_SMALL] {
        let mut result: usize = 0;
        let _ = SendMessageTimeoutW(
            hwnd,
            WM_GETICON,
            WPARAM(icon_type as usize),
            LPARAM(0),
            SMTO_ABORTIFHUNG | SMTO_BLOCK,
            50,
            Some(&mut result),
        );
        if result != 0 {
            return Some(HICON(result as *mut _));
        }
    }

    for index in [GCLP_HICON, GCLP_HICONSM] {
        let handle = GetClassLongPtrW(hwnd, index);
        if handle != 0 {
            return Some(HICON(handle as *mut _));
        }
    }

    None
}

unsafe fn file_icon(key: &str) -> Option<HICON> {
    if key.is_empty() || !key.contains('\\') {
        return None;
    }
    let mut wide: Vec<u16> = key.encode_utf16().collect();
    wide.push(0);

    let mut info = SHFILEINFOW::default();
    let result = SHGetFileInfoW(
        PCWSTR(wide.as_ptr()),
        FILE_ATTRIBUTE_NORMAL,
        Some(&mut info),
        size_of::<SHFILEINFOW>() as u32,
        SHGFI_ICON | SHGFI_LARGEICON,
    );
    if result != 0 && !info.hIcon.0.is_null() {
        return Some(info.hIcon);
    }

    // Packaged apps (WindowsApps) often refuse the shell lookup; read the icon
    // straight out of the image instead.
    if !key.to_lowercase().ends_with(".exe") {
        return None;
    }
    let mut name = [0u16; 260];
    for (slot, unit) in wide.iter().take(name.len() - 1).enumerate() {
        name[slot] = *unit;
    }
    let mut icons = [HICON::default(); 1];
    let mut id = 0u32;
    let extracted = PrivateExtractIconsW(
        &name,
        0,
        ICON_PIXELS,
        ICON_PIXELS,
        Some(&mut icons[..]),
        Some(&mut id),
        0,
    );
    (extracted != 0 && extracted != u32::MAX && !icons[0].0.is_null()).then_some(icons[0])
}

fn generic_icon() -> Option<HICON> {
    unsafe { LoadIconW(None, IDI_APPLICATION).ok() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caches_file_icon_by_key() {
        unsafe {
            let windir = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".into());
            let key = format!("{windir}\\System32\\notepad.exe").to_lowercase();
            let first = for_file(&key);
            assert!(first.is_some(), "no icon for {key}");
            let second = for_file(&key);
            assert_eq!(first, second, "ikona nie zostala zcache'owana");
            assert_eq!(cached_count(), 1);
        }
    }

    #[test]
    fn missing_path_falls_back_to_none() {
        unsafe {
            assert_eq!(for_file("c:\\nie\\ma\\takiego\\pliku.exe"), None);
        }
    }
}

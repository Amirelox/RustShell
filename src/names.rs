#![allow(unsafe_op_in_unsafe_fn)]

//! Human-readable application names.
//!
//! Windows 11 labels a pinned app with the executable's version resource
//! (`FileDescription`), which is localized — "Notatnik" instead of "notepad".
//! Window titles are a poor substitute because they usually contain the open
//! document.

use windows::Win32::Storage::FileSystem::{
    GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW,
};
use windows::core::PCWSTR;

/// Display name of an executable, from its version resource.
pub fn display_name(path: &str) -> Option<String> {
    if !path.to_lowercase().ends_with(".exe") {
        return None;
    }
    unsafe { version_description(path).filter(|name| !name.trim().is_empty()) }
}

/// Best available name for an app key: version resource, else a tidied file
/// stem ("notepad" -> "Notepad").
pub fn app_name(path: &str) -> String {
    if let Some(name) = display_name(path) {
        return name;
    }
    let stem = std::path::Path::new(path)
        .file_stem()
        .map(|stem| stem.to_string_lossy().to_string())
        .unwrap_or_else(|| path.to_string());
    let mut chars = stem.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => stem,
    }
}

unsafe fn version_description(path: &str) -> Option<String> {
    let wide: Vec<u16> = path.encode_utf16().chain(Some(0)).collect();
    let size = GetFileVersionInfoSizeW(PCWSTR(wide.as_ptr()), None);
    if size == 0 {
        return None;
    }
    let mut buffer = vec![0u8; size as usize];
    GetFileVersionInfoW(
        PCWSTR(wide.as_ptr()),
        None,
        size,
        buffer.as_mut_ptr() as *mut core::ffi::c_void,
    )
    .ok()?;

    for (language, codepage) in translations(&buffer) {
        let key = format!("\\StringFileInfo\\{language:04x}{codepage:04x}\\FileDescription");
        let wide_key: Vec<u16> = key.encode_utf16().chain(Some(0)).collect();
        let mut value: *mut core::ffi::c_void = std::ptr::null_mut();
        let mut length = 0u32;
        let found = VerQueryValueW(
            buffer.as_ptr() as *const core::ffi::c_void,
            PCWSTR(wide_key.as_ptr()),
            &mut value,
            &mut length,
        );
        if found.as_bool() && !value.is_null() && length > 1 {
            let units = std::slice::from_raw_parts(value as *const u16, length as usize);
            let text = String::from_utf16_lossy(units);
            let text = text.trim_end_matches('\0').trim();
            if !text.is_empty() {
                return Some(text.to_string());
            }
        }
    }
    None
}

/// `\VarFileInfo\Translation` -> the (language, codepage) pairs of a version blob.
unsafe fn translations(buffer: &[u8]) -> Vec<(u16, u16)> {
    let key: Vec<u16> = "\\VarFileInfo\\Translation"
        .encode_utf16()
        .chain(Some(0))
        .collect();
    let mut value: *mut core::ffi::c_void = std::ptr::null_mut();
    let mut length = 0u32;
    let found = VerQueryValueW(
        buffer.as_ptr() as *const core::ffi::c_void,
        PCWSTR(key.as_ptr()),
        &mut value,
        &mut length,
    );
    if !found.as_bool() || value.is_null() || length < 4 {
        return Vec::new();
    }
    let words = std::slice::from_raw_parts(value as *const u16, (length / 2) as usize);
    let mut pairs: Vec<(u16, u16)> = words
        .chunks_exact(2)
        .map(|pair| (pair[0], pair[1]))
        .collect();
    // Unicode entries first so a localized description wins over an ANSI copy.
    pairs.sort_by_key(|(_, codepage)| if *codepage == 1200 { 0 } else { 1 });
    pairs
}

#[cfg(test)]
mod tests {
    use super::*;

    fn notepad() -> String {
        let windir = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".into());
        format!("{windir}\\System32\\notepad.exe")
    }

    #[test]
    fn reads_localized_description() {
        let name = display_name(&notepad()).expect("brak nazwy dla notepad.exe");
        assert!(!name.trim().is_empty());
        assert!(!name.to_lowercase().contains(".exe"));
        assert!(
            name.chars().count() < 64,
            "nazwa wyglada na tytul okna: {name}"
        );
    }

    #[test]
    fn falls_back_to_capitalized_stem() {
        assert_eq!(app_name("c:\\tools\\mytool.exe"), "Mytool");
        assert_eq!(app_name("hwnd:1234"), "Hwnd:1234");
    }
}

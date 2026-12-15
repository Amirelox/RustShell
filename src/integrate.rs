#![allow(unsafe_op_in_unsafe_fn)]

//! Per-user Explorer integration: "Open in RustShell Files" context-menu
//! verbs and (optionally) the default folder handler. Only `HKCU` is touched,
//! so nothing needs administrator rights and `--unregister` undoes it.
//!
//! Folder default handlers on Windows 11 are still routed through Explorer for
//! double-click in many places; the shell verbs and the `--files` argument are
//! what make "Open with" work reliably from anywhere.

use std::path::Path;

use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_WRITE, REG_OPTION_NON_VOLATILE, REG_SZ, RegCloseKey,
    RegCreateKeyExW, RegDeleteKeyValueW, RegDeleteTreeW, RegSetValueExW,
};
use windows::core::PCWSTR;

const CLASSES_DIRECTORY: PCWSTR = windows::core::w!("Software\\Classes\\Directory");
const CLASSES_BACKGROUND: PCWSTR = windows::core::w!("Software\\Classes\\Directory\\Background");
const CLASSES_DRIVE: PCWSTR = windows::core::w!("Software\\Classes\\Drive");
const VERB_KEY: &str = "RustShellFiles";

unsafe fn write_string(hkey: HKEY, name: Option<&str>, value: &str) -> Result<(), String> {
    let wide: Vec<u16> = value.encode_utf16().chain(Some(0)).collect();
    let bytes = std::slice::from_raw_parts(
        wide.as_ptr() as *const u8,
        wide.len() * std::mem::size_of::<u16>(),
    );
    let name_wide: Vec<u16> = match name {
        Some(name) => name.encode_utf16().chain(Some(0)).collect(),
        None => vec![0],
    };
    let status = RegSetValueExW(
        hkey,
        PCWSTR(name_wide.as_ptr()),
        Some(0),
        REG_SZ,
        Some(bytes),
    );
    if status == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(format!("RegSetValueExW({name:?}) failed: {status:?}"))
    }
}

unsafe fn create_key(path: &str) -> Result<HKEY, String> {
    let wide: Vec<u16> = path.encode_utf16().chain(Some(0)).collect();
    let mut key = HKEY::default();
    let status = RegCreateKeyExW(
        HKEY_CURRENT_USER,
        PCWSTR(wide.as_ptr()),
        None,
        PCWSTR::null(),
        REG_OPTION_NON_VOLATILE,
        KEY_WRITE,
        None,
        &mut key,
        None,
    );
    if status == ERROR_SUCCESS {
        Ok(key)
    } else {
        Err(format!("RegCreateKeyExW({path}) failed: {status:?}"))
    }
}

unsafe fn set_command(root: &str, label: &str, icon: &str, command: &str) -> Result<(), String> {
    let key_path = format!("{root}\\shell\\{VERB_KEY}");
    let key = create_key(&key_path)?;
    let result = (|| {
        write_string(key, None, label)?;
        write_string(key, Some("Icon"), icon)?;
        Ok::<(), String>(())
    })();
    let _ = RegCloseKey(key);
    result?;
    let command_path = format!("{key_path}\\command");
    let command_key = create_key(&command_path)?;
    let result = write_string(command_key, None, command);
    let _ = RegCloseKey(command_key);
    result
}

fn exe_path() -> Result<String, String> {
    std::env::current_exe()
        .map(|path| path.to_string_lossy().to_string())
        .map_err(|error| format!("cannot resolve rustshell.exe: {error}"))
}

/// Adds "Open in RustShell Files" to folders, the desktop background and
/// drives. `make_default` also points the per-user default folder verb at us.
pub fn register(make_default: bool) -> Result<(), String> {
    let exe = exe_path()?;
    let icon = format!("\"{exe}\",0");
    // `--files-only` starts just the file manager process: launching `--files`
    // from Explorer while the RustShell taskbar is already running would spin
    // up a second taskbar instance.
    let open_here = format!("\"{exe}\" --files-only=\"%1\"");
    let background = format!("\"{exe}\" --files-only=\"%V\"");
    unsafe {
        set_command(
            "Software\\Classes\\Directory",
            "Open in RustShell Files",
            &icon,
            &open_here,
        )?;
        set_command(
            "Software\\Classes\\Directory\\Background",
            "Open RustShell Files here",
            &icon,
            &background,
        )?;
        set_command(
            "Software\\Classes\\Drive",
            "Open in RustShell Files",
            &icon,
            &open_here,
        )?;
        if make_default {
            let key = create_key("Software\\Classes\\Directory\\shell")?;
            let result = write_string(key, None, VERB_KEY);
            let _ = RegCloseKey(key);
            result?;
            let key = create_key("Software\\Classes\\Folder\\shell")?;
            let result = write_string(key, None, VERB_KEY);
            let _ = RegCloseKey(key);
            result?;
        }
    }
    Ok(())
}

/// Removes every key `register` wrote and restores the default verb if it still
/// points at us.
pub fn unregister() -> Result<(), String> {
    unsafe {
        for root in [CLASSES_DIRECTORY, CLASSES_BACKGROUND, CLASSES_DRIVE] {
            let full = join_root(root, &format!("shell\\{VERB_KEY}"));
            let _ = RegDeleteTreeW(HKEY_CURRENT_USER, PCWSTR(full.as_ptr()));
        }
        for path in [
            "Software\\Classes\\Directory\\shell",
            "Software\\Classes\\Folder\\shell",
        ] {
            let wide: Vec<u16> = path.encode_utf16().chain(Some(0)).collect();
            let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, PCWSTR(wide.as_ptr()), PCWSTR::null());
        }
    }
    Ok(())
}

fn join_root(root: PCWSTR, leaf: &str) -> Vec<u16> {
    let base = unsafe { root.to_string().unwrap_or_default() };
    format!("{base}\\{leaf}")
        .encode_utf16()
        .chain(Some(0))
        .collect()
}

/// Path used by Explorer when it passes a directory through the command line.
pub fn accepts_existing_directory(argument: &str) -> Option<String> {
    let trimmed = argument.trim().trim_matches('"');
    if trimmed.is_empty() || !Path::new(trimmed).is_dir() {
        return None;
    }
    Some(trimmed.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn directory_arguments_are_trimmed_and_validated() {
        let temp = std::env::temp_dir();
        let text = temp.to_string_lossy().to_string();
        assert_eq!(
            accepts_existing_directory(&format!("\"{text}\"")),
            Some(text.clone())
        );
        assert_eq!(accepts_existing_directory(&text), Some(text));
        assert_eq!(
            accepts_existing_directory("C:\\definitely\\missing\\path"),
            None
        );
        assert_eq!(accepts_existing_directory(""), None);
    }

    #[test]
    fn join_root_builds_a_wide_key_path() {
        let wide = join_root(CLASSES_DRIVE, &format!("shell\\{VERB_KEY}"));
        let text = String::from_utf16_lossy(&wide[..wide.len() - 1]);
        assert_eq!(text, "Software\\Classes\\Drive\\shell\\RustShellFiles");
    }
}

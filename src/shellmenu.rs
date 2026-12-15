#![allow(unsafe_op_in_unsafe_fn)]

//! Shell extension host: shows the real Windows context menu (7-Zip, Git,
//! antivirus, "Open with", …) for the selected items.
//!
//! The shell builds the menu into an `HMENU` we create (`IContextMenu::
//! QueryContextMenu`) and we display it natively with `TrackPopupMenuEx`, then
//! forward the chosen command id through `IContextMenu::InvokeCommand`. Because
//! the menu is the shell's own, every installed handler appears unchanged and
//! its submenu behaviour, icons and keyboard navigation come for free.

use std::mem::size_of;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    CMF_EXTENDEDVERBS, CMF_NORMAL, CMINVOKECOMMANDINFO, CMINVOKECOMMANDINFOEX, IContextMenu,
    IShellFolder, SHBindToParent, SHParseDisplayName,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreatePopupMenu, DestroyMenu, SW_SHOWNORMAL, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenuEx,
};
use windows::core::{PCSTR, PCWSTR};

/// Shown when Shift is held, matching Explorer's "extended verbs" behaviour.
const CMIC_MASK_UNICODE: u32 = 0x0000_4000;

/// Shows the Windows shell context menu for `paths` (all must live in the same
/// folder). `screen` is the physical pixel position of the click.
pub unsafe fn show(hwnd: HWND, paths: &[PathBuf], screen: POINT, extended: bool) -> bool {
    let Some(first) = paths.first() else {
        return false;
    };
    let parent = first.parent().map(Path::to_path_buf).unwrap_or_default();

    // Parse every selected item and remember the full pidl: the child pidl
    // returned by SHBindToParent points *inside* it and is only valid while the
    // full pidl is alive.
    let mut full_pidls: Vec<*mut ITEMIDLIST> = Vec::new();
    let mut children: Vec<*const ITEMIDLIST> = Vec::new();
    let mut folder: Option<IShellFolder> = None;
    for path in paths {
        if path.parent().map(Path::to_path_buf).unwrap_or_default() != parent {
            continue;
        }
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        let mut pidl: *mut ITEMIDLIST = std::ptr::null_mut();
        if SHParseDisplayName(PCWSTR(wide.as_ptr()), None, &mut pidl, 0, None).is_err()
            || pidl.is_null()
        {
            continue;
        }
        let mut child: *mut ITEMIDLIST = std::ptr::null_mut();
        match SHBindToParent::<IShellFolder>(pidl, Some(&mut child)) {
            Ok(bound) => {
                if child.is_null() {
                    CoTaskMemFree(Some(pidl as *const std::ffi::c_void));
                    continue;
                }
                if folder.is_none() {
                    folder = Some(bound);
                }
                full_pidls.push(pidl);
                children.push(child as *const ITEMIDLIST);
            }
            Err(_) => {
                CoTaskMemFree(Some(pidl as *const std::ffi::c_void));
            }
        }
    }

    let Some(folder) = folder else {
        free_pidls(&full_pidls);
        return false;
    };
    if children.is_empty() {
        free_pidls(&full_pidls);
        return false;
    }

    let Ok(context) = folder.GetUIObjectOf::<IContextMenu>(hwnd, &children, None) else {
        free_pidls(&full_pidls);
        return false;
    };

    let Ok(hmenu) = CreatePopupMenu() else {
        free_pidls(&full_pidls);
        return false;
    };
    let flags = if extended {
        CMF_NORMAL | CMF_EXTENDEDVERBS
    } else {
        CMF_NORMAL
    };
    // Command ids start at 1 so that id 0 never collides with "nothing chosen".
    let queried = context.QueryContextMenu(hmenu, 0, 1, 0x7FFF, flags);
    if queried.is_err() {
        let _ = DestroyMenu(hmenu);
        free_pidls(&full_pidls);
        return false;
    }

    let command = TrackPopupMenuEx(
        hmenu,
        (TPM_RETURNCMD | TPM_RIGHTBUTTON).0,
        screen.x,
        screen.y,
        hwnd,
        None,
    )
    .0;
    if command != 0 {
        let mut info = CMINVOKECOMMANDINFOEX::default();
        info.cbSize = size_of::<CMINVOKECOMMANDINFOEX>() as u32;
        info.fMask = CMIC_MASK_UNICODE;
        info.hwnd = hwnd;
        // For numeric verbs the low word is the command id in the pointer's
        // place; the shell reads it back with MAKEINTRESOURCE.
        info.lpVerb = PCSTR(command as usize as *const u8);
        info.lpVerbW = PCWSTR(command as usize as *const u16);
        info.nShow = SW_SHOWNORMAL.0;
        let _ = context
            .InvokeCommand(&info as *const CMINVOKECOMMANDINFOEX as *const CMINVOKECOMMANDINFO);
    }

    let _ = DestroyMenu(hmenu);
    free_pidls(&full_pidls);
    true
}

fn free_pidls(pidls: &[*mut ITEMIDLIST]) {
    for pidl in pidls {
        unsafe {
            CoTaskMemFree(Some(*pidl as *const std::ffi::c_void));
        }
    }
}

/// True when a context menu for `paths` is expected to contain shell handlers
/// (we always offer it; this is just a policy hook for the UI).
#[allow(dead_code)]
pub fn available(_paths: &[PathBuf]) -> bool {
    true
}

#![allow(unsafe_op_in_unsafe_fn)]

//! Jump list content: recent documents for an application.
//!
//! Windows keeps the per-app jump list in a private store that is not readable
//! through public COM (`ICustomDestinationList` only lets an app write its own
//! list). The shell instead derives "recent" entries from the Recent folder:
//! every `.lnk` there is resolved to its target and matched against the
//! application's executable. That is exactly the data Explorer shows and it
//! needs no undocumented interfaces.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::{
    IShellItem, IShellLinkW, SHCreateItemFromParsingName, SIGDN_NORMALDISPLAY,
};
use windows::core::{Interface, PCWSTR};

/// A recent document belonging to one application.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Recent {
    pub name: String,
    pub path: String,
}

fn recent_folder() -> Option<PathBuf> {
    let appdata = std::env::var("APPDATA").ok()?;
    let folder = PathBuf::from(appdata).join("Microsoft\\Windows\\Recent");
    folder.is_dir().then_some(folder)
}

/// True when both paths refer to the same executable file name.
#[allow(dead_code)]
pub fn same_exe(left: &str, right: &str) -> bool {
    exe_name(left).as_deref() == Some(&right.to_lowercase())
}

/// Lowercased executable name (`code.exe`) used for matching.
pub fn exe_name(path: &str) -> Option<String> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return None;
    }
    let name = Path::new(trimmed)
        .file_name()
        .map(|name| name.to_string_lossy().to_lowercase())?;
    (!name.is_empty()).then_some(name)
}

/// Keeps an entry only when the document's association resolves to `exe`.
///
/// A recent document's target is the *document* (for example `plan.md`), so the
/// application can only be identified through its association: the executable
/// registered for the file extension must be the app we are building the jump
/// list for.
pub fn associated_with(document: &str, exe: &str) -> bool {
    let Some(extension) = Path::new(document)
        .extension()
        .and_then(|value| value.to_str())
    else {
        return false;
    };
    let Some(handler) = handler_for(extension) else {
        return false;
    };
    exe_name(&handler).as_deref() == Some(exe)
}

fn handler_for(extension: &str) -> Option<String> {
    let association: Vec<u16> = format!(".{extension}")
        .encode_utf16()
        .chain(Some(0))
        .collect();
    let mut buffer = [0u16; 1024];
    let mut size = (buffer.len() * 2) as u32;
    let result = unsafe {
        windows::Win32::UI::Shell::AssocQueryStringW(
            windows::Win32::UI::Shell::ASSOCF_NONE,
            windows::Win32::UI::Shell::ASSOCSTR_EXECUTABLE,
            PCWSTR(association.as_ptr()),
            PCWSTR::null(),
            Some(windows::core::PWSTR(buffer.as_mut_ptr())),
            &mut size,
        )
    };
    if result.is_err() {
        return None;
    }
    let length = buffer.iter().position(|value| *value == 0).unwrap_or(0);
    (length > 0).then(|| String::from_utf16_lossy(&buffer[..length]))
}

unsafe fn take_pwstr(pointer: windows::core::PWSTR) -> String {
    if pointer.0.is_null() {
        return String::new();
    }
    let mut length = 0;
    while *pointer.0.add(length) != 0 {
        length += 1;
    }
    let text = String::from_utf16_lossy(std::slice::from_raw_parts(pointer.0, length));
    CoTaskMemFree(Some(pointer.0 as *const std::ffi::c_void));
    text
}

/// Resolves a `.lnk` to its target path.
unsafe fn resolve(link: &Path) -> Option<String> {
    let wide: Vec<u16> = link
        .as_os_str()
        .to_string_lossy()
        .encode_utf16()
        .chain(Some(0))
        .collect();
    let item: IShellItem = SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None).ok()?;
    let shell_link: IShellLinkW = item.cast().ok()?;
    let mut buffer = [0u16; 1024];
    if shell_link
        .GetPath(&mut buffer, std::ptr::null_mut(), 0)
        .is_err()
    {
        return None;
    }
    let length = buffer.iter().position(|value| *value == 0).unwrap_or(0);
    if length == 0 {
        return None;
    }
    Some(String::from_utf16_lossy(&buffer[..length]))
}

unsafe fn display_name(link: &Path) -> String {
    let wide: Vec<u16> = link
        .as_os_str()
        .to_string_lossy()
        .encode_utf16()
        .chain(Some(0))
        .collect();
    if let Ok(item) = SHCreateItemFromParsingName::<_, _, IShellItem>(PCWSTR(wide.as_ptr()), None) {
        if let Ok(pointer) = item.GetDisplayName(SIGDN_NORMALDISPLAY) {
            let name = take_pwstr(pointer);
            if !name.is_empty() {
                return name;
            }
        }
    }
    link.file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Recent documents for `exe` (lowercase file name), newest first, capped.
/// Cached jump lists, keyed by executable name.
///
/// Building a list touches every `.lnk` in the Recent folder and resolves one
/// COM association per candidate, which took long enough to be felt when the
/// context menu opened. The cache makes the menu instant; `prefetch()` fills it
/// in the background so the first right-click is fast too.
pub fn cached_recent(exe: &str, limit: usize) -> Vec<Recent> {
    if let Some(hit) = CACHE.with(|cache| {
        let cache = cache.borrow();
        cache.get(exe).map(|entry| {
            let age = entry.built.elapsed();
            let stale = age.as_secs() >= CACHE_TTL_SECS;
            (entry.items.clone(), stale)
        })
    }) {
        let (items, stale) = hit;
        if stale {
            prefetch(exe);
        }
        return items.into_iter().take(limit).collect();
    }
    // Nothing cached yet: kick off a background build and return an empty list
    // rather than blocking the menu for a second.
    prefetch(exe);
    Vec::new()
}

struct CacheEntry {
    items: Vec<Recent>,
    built: std::time::Instant,
}

thread_local! {
    static CACHE: RefCell<HashMap<String, CacheEntry>> = RefCell::new(HashMap::new());
    static PENDING: RefCell<HashSet<String>> = RefCell::new(HashSet::new());
}

/// Builds (or refreshes) the jump list for `exe` in a background thread.
/// True when the cached list for `exe` is missing or older than the TTL.
///
/// Callers use this instead of `prefetch` so a repaint triggered by a finished
/// prefetch does not queue another one forever.
pub fn needs_prefetch(exe: &str) -> bool {
    CACHE.with(|cache| match cache.borrow().get(exe) {
        Some(entry) => entry.built.elapsed().as_secs() >= CACHE_TTL_SECS,
        None => true,
    })
}

pub fn prefetch(exe: &str) {
    let exe = exe.to_string();
    let already = PENDING.with(|pending| !pending.borrow_mut().insert(exe.clone()));
    if already {
        return;
    }
    std::thread::spawn(move || {
        let items = recent_documents_uncached(&exe, CACHE_LIMIT);
        CACHE.with(|cache| {
            cache.borrow_mut().insert(
                exe.clone(),
                CacheEntry {
                    items,
                    built: std::time::Instant::now(),
                },
            );
        });
        PENDING.with(|pending| {
            pending.borrow_mut().remove(&exe);
        });
        crate::taskbar::repaint_bars_async();
    });
}

/// How long a cached jump list stays fresh.
const CACHE_TTL_SECS: u64 = 300;
const CACHE_LIMIT: usize = 6;

#[allow(dead_code)] // kept for synchronous callers and the tests
pub fn recent_documents(exe: &str, limit: usize) -> Vec<Recent> {
    recent_documents_uncached(exe, limit)
}

fn recent_documents_uncached(exe: &str, limit: usize) -> Vec<Recent> {
    let Some(folder) = recent_folder() else {
        return Vec::new();
    };
    let Ok(read) = std::fs::read_dir(&folder) else {
        return Vec::new();
    };

    let mut links: Vec<(std::time::SystemTime, PathBuf)> = read
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension()
                .and_then(|value| value.to_str())
                .map(|value| value.eq_ignore_ascii_case("lnk"))
                .unwrap_or(false)
        })
        .filter_map(|path| {
            let modified = std::fs::metadata(&path).ok()?.modified().ok()?;
            Some((modified, path))
        })
        .collect();
    links.sort_by_key(|link| std::cmp::Reverse(link.0));

    let mut seen: HashSet<String> = HashSet::new();
    let mut found = Vec::new();
    for (_, link) in links {
        if found.len() >= limit {
            break;
        }
        let Some(target) = (unsafe { resolve(&link) }) else {
            continue;
        };
        if !associated_with(&target, exe) {
            continue;
        }
        let key = target.to_lowercase();
        if !seen.insert(key) {
            continue;
        }
        let name = unsafe { display_name(&link) };
        found.push(Recent {
            name: if name.is_empty() {
                target.clone()
            } else {
                name
            },
            path: target,
        });
    }
    found
}

/// Opens a recent document with the shell default handler.
pub fn open(path: &str) -> bool {
    let wide: Vec<u16> = path.encode_utf16().chain(Some(0)).collect();
    let result = unsafe {
        windows::Win32::UI::Shell::ShellExecuteW(
            None,
            windows::core::w!("open"),
            PCWSTR(wide.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL,
        )
    };
    result.0 as isize > 32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_only_targets_of_the_same_executable() {
        assert!(same_exe("C:\\Apps\\Code.exe", "code.exe"));
        assert!(same_exe("c:\\apps\\CODE.EXE", "code.exe"));
        assert!(!same_exe("C:\\Apps\\Code.exe", "notepad.exe"));
        assert!(!same_exe("", "code.exe"));
    }

    #[test]
    fn exe_name_is_lowercase_file_name() {
        assert_eq!(
            exe_name("C:\\Program Files\\App\\App.EXE").as_deref(),
            Some("app.exe")
        );
        assert_eq!(exe_name("").as_deref(), None);
        assert_eq!(exe_name("   ").as_deref(), None);
    }

    #[test]
    fn documents_without_extension_never_match() {
        assert!(!associated_with("C:\\Docs\\README", "notepad.exe"));
        assert!(!associated_with("", "notepad.exe"));
    }

    #[test]
    fn association_lookup_resolves_a_known_extension() {
        // `.txt` always has a handler on Windows; the exact handler differs
        // between machines, so only require *some* answer.
        let handler = handler_for("txt");
        assert!(handler.is_some(), "no handler for .txt");
        let handler = handler.unwrap().to_lowercase();
        assert!(
            handler.ends_with(".exe"),
            "skojarzenie nie jest exe: {handler}"
        );
    }
}

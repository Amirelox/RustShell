#![allow(unsafe_op_in_unsafe_fn)]

//! System tray host.
//!
//! Applications discover the tray with `FindWindowW("Shell_TrayWnd", NULL)` and
//! register their icons by sending `WM_COPYDATA` with `dwData = NIM_* + 1`
//! (this is exactly what `Shell_NotifyIcon` does). We keep the icon list and
//! forward mouse clicks to the owning window through its callback message, so
//! normal tray applications keep working without any changes.

use std::cell::RefCell;
use std::mem::size_of;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};

use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::NOTIFYICONDATAW;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

const CLASS_NAME: PCWSTR = w!("Shell_TrayWnd");
const WINDOW_TITLE: PCWSTR = w!("RustShell Tray");

// message ids as they arrive in COPYDATASTRUCT::dwData
const CD_ADD: usize = 1;
const CD_MODIFY: usize = 2;
const CD_DELETE: usize = 3;
const CD_SET_VERSION: usize = 5;

const NIF_MESSAGE: u32 = 0x0000_0001;
const NIF_ICON: u32 = 0x0000_0002;
const NIF_TIP: u32 = 0x0000_0004;
const NIF_INFO: u32 = 0x0000_0010;
const NIF_STATE: u32 = 0x0000_0008;
const NIS_HIDDEN: u32 = 0x0000_0001;
const NOTIFYICON_VERSION_4: u32 = 4;

static HOST_HWND: AtomicIsize = AtomicIsize::new(0);
static DEMO_HWND: AtomicIsize = AtomicIsize::new(0);
static CLASS_REGISTERED: AtomicBool = AtomicBool::new(false);

pub struct TrayIcon {
    pub hwnd: HWND,
    pub uid: u32,
    pub callback: u32,
    pub tip: String,
    pub icon: Option<HICON>,
    pub version: u32,
    pub flags: u32,
    pub hidden: bool,
    /// `Some(true)` = the user hid it here, `Some(false)` = pinned inline.
    pub user_hidden: Option<bool>,
}

thread_local! {
    static ICONS: RefCell<Vec<TrayIcon>> = const { RefCell::new(Vec::new()) };
}

pub fn count() -> usize {
    ICONS.with(|icons| icons.borrow().len())
}

pub fn icon_at(index: usize) -> Option<HICON> {
    ICONS.with(|icons| icons.borrow().get(index).and_then(|icon| icon.icon))
}

pub fn tip_at(index: usize) -> Option<String> {
    ICONS.with(|icons| icons.borrow().get(index).map(|icon| icon.tip.clone()))
}

/// True when the application asked for the icon to be hidden (`NIS_HIDDEN`).
pub fn is_hidden(index: usize) -> bool {
    ICONS.with(|icons| {
        icons
            .borrow()
            .get(index)
            .map(|icon| icon.hidden)
            .unwrap_or(false)
    })
}

/// The user's own "always on the taskbar / always hidden" choice, which wins
/// over the state the application requested. Set by dragging icons between the
/// bar and the hidden-icons panel.
pub fn set_user_hidden(index: usize, hidden: bool) {
    ICONS.with(|icons| {
        if let Some(icon) = icons.borrow_mut().get_mut(index) {
            icon.user_hidden = Some(hidden);
        }
    });
    unsafe { crate::taskbar::repaint_bars() };
}

/// Effective visibility: the user's choice when there is one.
fn is_visible_at(index: usize, icon: &TrayIcon) -> bool {
    match icon.user_hidden {
        Some(hidden) => !hidden,
        None => !icon.hidden,
    }
    .then_some(index)
    .is_some()
}

/// Indices of icons the application marked as hidden, in registration order.
#[allow(dead_code)]
pub fn hidden_indices() -> Vec<usize> {
    ICONS.with(|icons| {
        icons
            .borrow()
            .iter()
            .enumerate()
            .filter(|(_, icon)| icon.hidden)
            .map(|(index, _)| index)
            .collect()
    })
}

/// Indices of icons that should be drawn inline.
pub fn visible_indices(limit: usize) -> Vec<usize> {
    ICONS.with(|icons| {
        icons
            .borrow()
            .iter()
            .enumerate()
            .filter(|(index, icon)| is_visible_at(*index, icon))
            .map(|(index, _)| index)
            .take(limit)
            .collect()
    })
}

pub fn visible_count() -> usize {
    ICONS.with(|icons| {
        icons
            .borrow()
            .iter()
            .enumerate()
            .filter(|(index, icon)| is_visible_at(*index, icon))
            .count()
    })
}

/// How many icons the bar draws inline before the rest move behind the chevron.
pub const INLINE_LIMIT: usize = 6;

/// Number of icons the application asked to hide (`NIS_HIDDEN`).
pub fn hidden_count() -> usize {
    ICONS.with(|icons| {
        icons
            .borrow()
            .iter()
            .enumerate()
            .filter(|(index, icon)| !is_visible_at(*index, icon))
            .count()
    })
}

/// Indices shown by the chevron flyout: hidden icons first, then the ones that
/// did not fit inline. Windows keeps its own order, this one is stable and
/// predictable.
pub fn overflow_indices(inline_limit: usize) -> Vec<usize> {
    ICONS.with(|icons| {
        let icons = icons.borrow();
        let hidden = icons
            .iter()
            .enumerate()
            .filter(|(index, icon)| !is_visible_at(*index, icon))
            .map(|(index, _)| index);
        let spill = icons
            .iter()
            .enumerate()
            .filter(|(index, icon)| is_visible_at(*index, icon))
            .map(|(index, _)| index)
            .skip(inline_limit);
        hidden.chain(spill).collect()
    })
}

/// `NIN_SELECT`, `NIN_KEYSELECT` and `NIN_BALLOONUSERCLICK` are what a v4 icon
/// expects in `HIWORD(lParam)` instead of raw mouse messages.
const NIN_SELECT: u32 = 0x0400;
const NIN_KEYSELECT: u32 = 0x0401;
const WM_CONTEXTMENU: u32 = 0x007B;

/// Sends a click to the icon owner the same way the Windows shell does.
pub unsafe fn activate(index: usize, right_button: bool) {
    let (hwnd, uid, callback, version) = ICONS
        .with(|icons| {
            icons
                .borrow()
                .get(index)
                .map(|icon| (icon.hwnd, icon.uid, icon.callback, icon.version))
        })
        .unwrap_or((HWND::default(), 0, 0, 0));

    if callback == 0 || hwnd.is_invalid() {
        crate::trace::line(&format!(
            "activate: skip hwnd={:?} callback={callback}",
            hwnd.0
        ));
        return;
    }
    crate::trace::line(&format!(
        "activate: index={index} hwnd={:?} uid={uid} callback=0x{callback:X} version={version} right={right_button}",
        hwnd.0
    ));

    let mut cursor = POINT::default();
    let _ = GetCursorPos(&mut cursor);

    if version >= NOTIFYICON_VERSION_4 {
        // v4 apps read the notification code from HIWORD(lParam); a real shell
        // sends NIN_SELECT for a left click and WM_CONTEXTMENU for the menu.
        let code = if right_button {
            WM_CONTEXTMENU
        } else {
            NIN_SELECT
        };
        let wparam = (uid & 0xFFFF) | ((cursor.x as u32 & 0xFFFF) << 16);
        let lparam = (cursor.y as u32 & 0xFFFF) | ((code & 0xFFFF) << 16);
        let _ = SendMessageTimeoutW(
            hwnd,
            callback,
            WPARAM(wparam as usize),
            LPARAM(lparam as isize),
            SMTO_ABORTIFHUNG | SMTO_BLOCK,
            250,
            None,
        );
        if !right_button {
            // Some apps only react to the keyboard code; a real shell sends
            // NIN_SELECT for the mouse, so keep this as a fallback only when
            // the app ignored the first message (it returns 0 either way, so
            // we send it once and let the app decide).
            let _ = NIN_KEYSELECT;
        }
    } else {
        let button = if right_button {
            WM_RBUTTONUP
        } else {
            WM_LBUTTONUP
        };
        let _ = SendMessageTimeoutW(
            hwnd,
            callback,
            WPARAM(uid as usize),
            LPARAM(button as isize),
            SMTO_ABORTIFHUNG | SMTO_BLOCK,
            250,
            None,
        );
    }
}

pub unsafe fn ensure_host() -> windows::core::Result<HWND> {
    let existing = HOST_HWND.load(Ordering::Relaxed);
    if existing != 0 {
        return Ok(HWND(existing as *mut _));
    }

    let instance = GetModuleHandleW(None)?;
    if !CLASS_REGISTERED.swap(true, Ordering::Relaxed) {
        let window_class = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: HINSTANCE(instance.0),
            lpszClassName: CLASS_NAME,
            ..Default::default()
        };
        if RegisterClassW(&window_class) == 0 {
            return Err(windows::core::Error::from_thread());
        }
    }

    // A regular (hidden) top level window, not HWND_MESSAGE: FindWindowW only
    // walks top level windows, and it is how applications locate the tray.
    let hwnd = CreateWindowExW(
        WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
        CLASS_NAME,
        WINDOW_TITLE,
        WS_POPUP,
        0,
        0,
        0,
        0,
        None,
        None,
        Some(HINSTANCE(instance.0)),
        None,
    )?;

    // Topmost plus explicit re-stacking; this makes FindWindowW pick our
    // window over Explorer's tray while both are running.
    let _ = SetWindowPos(
        hwnd,
        Some(HWND_TOPMOST),
        0,
        0,
        0,
        0,
        SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
    );

    HOST_HWND.store(hwnd.0 as isize, Ordering::Relaxed);
    Ok(hwnd)
}

struct Notification {
    hwnd: HWND,
    uid: u32,
    flags: u32,
    callback: u32,
    icon: HICON,
    tip: String,
    info: String,
    info_title: String,
    state: u32,
    state_mask: u32,
    version: u32,
}

fn read_u32(base: *const u8, size: usize, offset: usize) -> u32 {
    if offset + 4 > size {
        return 0;
    }
    unsafe { *(base.add(offset) as *const u32) }
}

fn read_u64(base: *const u8, size: usize, offset: usize) -> u64 {
    if offset + 8 > size {
        return 0;
    }
    unsafe { *(base.add(offset) as *const u64) }
}

fn read_tip(base: *const u8, size: usize, offset: usize) -> String {
    let mut text = Vec::with_capacity(128);
    for index in 0..127 {
        let position = offset + index * 2;
        if position + 2 > size {
            break;
        }
        let value = unsafe { *(base.add(position) as *const u16) };
        if value == 0 {
            break;
        }
        text.push(value);
    }
    String::from_utf16_lossy(&text)
}

fn plausible_cb_size(value: u32) -> bool {
    (500..=1200).contains(&value)
}

/// Decodes the NOTIFYICONDATA copy that `Shell_NotifyIcon` forwards.
///
/// Windows shells do not forward the caller's structure verbatim: the payload
/// carries an 8 byte header (`cbSize` then lives at offset 8) and the shell
/// area itself is the 32 bit layout, so the window handle is only 4 bytes
/// wide. Both that packed form and a plain native structure are accepted; the
/// candidate whose window handle really exists wins.
unsafe fn parse_notification(data: &COPYDATASTRUCT) -> Option<Notification> {
    let base = data.lpData as *const u8;
    let size = data.cbData as usize;
    if base.is_null() || size < 64 {
        return None;
    }

    let header = if plausible_cb_size(read_u32(base, size, 0)) {
        0
    } else if plausible_cb_size(read_u32(base, size, 8)) {
        8
    } else {
        return None;
    };

    for narrow in [true, false] {
        let (
            hwnd_offset,
            uid_offset,
            flags_offset,
            callback_offset,
            icon_offset,
            tip_offset,
            version_offset,
        ) = if narrow {
            (4, 8, 12, 16, 20, 24, 800)
        } else {
            (8, 16, 20, 24, 32, 40, 816)
        };
        if size < header + tip_offset + 4 {
            continue;
        }
        let hwnd = if narrow {
            HWND(read_u32(base, size, header + hwnd_offset) as usize as *mut _)
        } else {
            HWND(read_u64(base, size, header + hwnd_offset) as usize as *mut _)
        };
        if hwnd.is_invalid() || !IsWindow(Some(hwnd)).as_bool() {
            continue;
        }
        let icon = if narrow {
            HICON(read_u32(base, size, header + icon_offset) as usize as *mut _)
        } else {
            HICON(read_u64(base, size, header + icon_offset) as usize as *mut _)
        };
        return Some(Notification {
            hwnd,
            uid: read_u32(base, size, header + uid_offset),
            flags: read_u32(base, size, header + flags_offset),
            callback: read_u32(base, size, header + callback_offset),
            icon,
            tip: read_tip(base, size, header + tip_offset),
            info: read_tip(base, size, header + tip_offset + 256),
            info_title: read_tip(base, size, header + tip_offset + 768),
            // szTip is 128 wide chars, so dwState sits 256 bytes after it.
            state: read_u32(base, size, header + tip_offset + 256),
            state_mask: read_u32(base, size, header + tip_offset + 260),
            version: read_u32(base, size, header + version_offset),
        });
    }
    None
}

unsafe fn resolve_icon(notify: &Notification) -> Option<HICON> {
    if !notify.icon.0.is_null() {
        if let Ok(copy) = CopyIcon(notify.icon) {
            return Some(copy);
        }
    }
    crate::icons::for_window(notify.hwnd, &format!("hwnd:{}", notify.hwnd.0 as isize))
}

/// `NIS_HIDDEN` only counts when the mask selects it; some apps pass a zero
/// mask while still asking for a state change.
fn notify_requests_hidden(notify: &Notification) -> bool {
    let mask = if notify.state_mask == 0 {
        NIS_HIDDEN
    } else {
        notify.state_mask
    };
    notify.state & mask & NIS_HIDDEN != 0
}

unsafe fn upsert(notify: &Notification) {
    let icon = resolve_icon(notify);
    ICONS.with(|icons| {
        let mut icons = icons.borrow_mut();
        if let Some(existing) = icons
            .iter_mut()
            .find(|icon| icon.hwnd == notify.hwnd && icon.uid == notify.uid)
        {
            existing.callback = notify.callback;
            existing.tip = notify.tip.clone();
            existing.icon = icon;
            existing.flags = notify.flags;
            if notify.flags & NIF_STATE != 0 {
                existing.hidden = notify.flags & NIF_STATE != 0 && notify_requests_hidden(notify);
            }
            return;
        }
        icons.push(TrayIcon {
            hwnd: notify.hwnd,
            uid: notify.uid,
            callback: notify.callback,
            tip: notify.tip.clone(),
            icon,
            version: 0,
            flags: notify.flags,
            hidden: notify.flags & NIF_STATE != 0 && notify_requests_hidden(notify),
            user_hidden: None,
        });
    });
}

unsafe fn remove(notify: &Notification) {
    ICONS.with(|icons| {
        let mut icons = icons.borrow_mut();
        icons.retain(|icon| !(icon.hwnd == notify.hwnd && icon.uid == notify.uid));
    });
}

unsafe fn set_version(notify: &Notification) {
    ICONS.with(|icons| {
        let mut icons = icons.borrow_mut();
        if let Some(icon) = icons
            .iter_mut()
            .find(|icon| icon.hwnd == notify.hwnd && icon.uid == notify.uid)
        {
            icon.version = notify.version;
        }
    });
}

unsafe fn on_copy_data(hwnd: HWND, data: &COPYDATASTRUCT) {
    if data.dwData == 0 {
        // tray enumeration broadcast, not an icon registration
        return;
    }
    let Some(notify) = parse_notification(data) else {
        crate::trace::line(&format!(
            "tray: unparsed dwData={} cbData={}",
            data.dwData, data.cbData
        ));
        return;
    };

    match data.dwData {
        crate::progress::RS_NOTIFY_PROGRESS => {
            let payload =
                std::slice::from_raw_parts(data.lpData as *const u8, data.cbData as usize);
            if let Some((target, progress)) = crate::progress::decode(payload) {
                if IsWindow(Some(target)).as_bool() {
                    let state = progress.state;
                    let completed = progress.completed;
                    let total = progress.total;
                    if state == 0 {
                        crate::progress::clear(target);
                    } else {
                        crate::progress::set(target, progress);
                    }
                    crate::trace::line(&format!(
                        "progress: {completed}/{total} state={state} on {:?}",
                        target.0
                    ));
                }
            }
            return;
        }
        CD_ADD | CD_MODIFY => upsert(&notify),
        CD_DELETE => remove(&notify),
        CD_SET_VERSION => set_version(&notify),
        _ => return,
    }

    // NIF_INFO is how classic applications raise balloons; those become real
    // notifications in the shell's notification center. Some shells re-deliver
    // such a balloon as a plain add, so the flag (not the message id) decides.
    if notify.flags & NIF_INFO != 0 && !notify.info.is_empty() {
        let title = if notify.info_title.is_empty() {
            notify.tip.clone()
        } else {
            notify.info_title.clone()
        };
        crate::notify::push(&title, &notify.info);
    }
    if std::env::var_os("RUSTSHELL_TRAY_DUMP").is_some() {
        let base = data.lpData as *const u8;
        let size = data.cbData as usize;
        let mut text = String::new();
        for offset in [
            0usize, 8, 16, 20, 24, 32, 40, 288, 296, 304, 536, 544, 552, 560,
        ] {
            text.push_str(&format!(" {offset}={:#x}", read_u32(base, size, offset)));
        }
        crate::trace::line(&format!("tray: dump{text}"));
    }
    crate::trace::line(&format!(
        "tray: dwData={} hwnd={:?} uid={} icons={} flags={:#x} state={:#x} mask={:#x} cbData={}",
        data.dwData,
        notify.hwnd.0,
        notify.uid,
        count(),
        notify.flags,
        notify.state,
        notify.state_mask,
        data.cbData
    ));

    crate::taskbar::repaint_bars();
    crate::overflow::repaint();
    let _ = hwnd;
}
unsafe extern "system" fn wndproc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_COPYDATA => {
            let data = &*(lparam.0 as *const COPYDATASTRUCT);
            on_copy_data(hwnd, data);
            LRESULT(1)
        }
        WM_DESTROY => {
            HOST_HWND.store(0, Ordering::Relaxed);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, message, wparam, lparam),
    }
}

/// Registers test icons through the public `Shell_NotifyIcon` API, exactly the
/// way a third party application would. Used by `--tray-demo[=N]` to prove the
/// whole protocol round trip (registration, painting, click forwarding).
pub unsafe fn register_demo_icons(count: usize, hidden: bool) {
    let Ok(instance) = GetModuleHandleW(None) else {
        return;
    };
    let window_class = WNDCLASSW {
        lpfnWndProc: Some(demo_wndproc),
        hInstance: HINSTANCE(instance.0),
        lpszClassName: w!("RustShellTrayDemo"),
        ..Default::default()
    };
    let _ = RegisterClassW(&window_class);
    let Ok(hwnd) = CreateWindowExW(
        WINDOW_EX_STYLE(0),
        w!("RustShellTrayDemo"),
        w!("RustShell Tray Demo"),
        WS_POPUP,
        0,
        0,
        0,
        0,
        None,
        None,
        Some(HINSTANCE(instance.0)),
        None,
    ) else {
        return;
    };
    DEMO_HWND.store(hwnd.0 as isize, Ordering::Relaxed);

    for index in 1..=count.max(1) {
        let mut data = demo_data(hwnd, index as u32);
        if hidden {
            data.uFlags |= windows::Win32::UI::Shell::NOTIFY_ICON_DATA_FLAGS(NIF_STATE);
            data.dwState = windows::Win32::UI::Shell::NOTIFY_ICON_STATE(NIS_HIDDEN);
            data.dwStateMask = windows::Win32::UI::Shell::NOTIFY_ICON_STATE(NIS_HIDDEN);
        }
        let tip: Vec<u16> = format!("RustShell tray demo {index}")
            .encode_utf16()
            .collect();
        let length = tip.len().min(data.szTip.len() - 1);
        data.szTip[..length].copy_from_slice(&tip[..length]);
        let _ =
            windows::Win32::UI::Shell::Shell_NotifyIconW(windows::Win32::UI::Shell::NIM_ADD, &data);
    }
    crate::trace::line(&format!(
        "tray: registered {count} demo icon(s) hidden={hidden}"
    ));
}

unsafe fn demo_data(hwnd: HWND, uid: u32) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: uid,
        uFlags: windows::Win32::UI::Shell::NOTIFY_ICON_DATA_FLAGS(NIF_MESSAGE | NIF_ICON | NIF_TIP),
        uCallbackMessage: WM_APP + 60,
        hIcon: LoadIconW(None, IDI_WARNING).unwrap_or_default(),
        ..Default::default()
    }
}

/// Raises a classic `NIF_INFO` balloon, which the shell turns into a toast and
/// a notification center entry.
///
/// `Shell_NotifyIcon` does not forward balloon-only updates reliably when two
/// shells (Explorer and this one) are alive, so the demo delivers the exact
/// packed payload the shell would send and exercises the real receive path.
pub unsafe fn send_demo_balloon() {
    let host = HOST_HWND.load(Ordering::Relaxed);
    if host == 0 {
        return;
    }

    let size = 8 + 956;
    let mut buffer = vec![0u8; size];
    fn put32(buffer: &mut [u8], offset: usize, value: u32) {
        if offset + 4 <= buffer.len() {
            buffer[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        }
    }
    fn put_text(buffer: &mut [u8], offset: usize, text: &str) {
        let units: Vec<u16> = text.encode_utf16().collect();
        for (index, unit) in units.iter().enumerate() {
            let position = offset + index * 2;
            if position + 2 <= buffer.len() {
                buffer[position..position + 2].copy_from_slice(&unit.to_le_bytes());
            }
        }
    }

    put32(&mut buffer, 0, 0x3475_3423);
    put32(&mut buffer, 8, 956);
    put32(&mut buffer, 12, HWND(host as *mut _).0 as usize as u32);
    put32(&mut buffer, 16, 1);
    put32(&mut buffer, 20, NIF_INFO);
    put32(&mut buffer, 24, WM_APP + 60);
    put_text(&mut buffer, 32, "RustShell tray demo");
    put_text(
        &mut buffer,
        32 + 256,
        "This notification comes from NIF_INFO, the way classic balloons do.",
    );
    put_text(&mut buffer, 32 + 768, "RustShell");

    let mut copy = windows::Win32::System::DataExchange::COPYDATASTRUCT {
        dwData: CD_MODIFY,
        cbData: size as u32,
        lpData: buffer.as_mut_ptr() as *mut std::ffi::c_void,
    };
    SendMessageW(
        HWND(host as *mut _),
        WM_COPYDATA,
        Some(WPARAM(0)),
        Some(LPARAM(&mut copy as *mut _ as isize)),
    );
    crate::trace::line("tray: demo balloon sent");
}

unsafe extern "system" fn demo_wndproc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == WM_APP + 60 {
        crate::trace::line(&format!(
            "demo: callback received wparam=0x{:X} lparam=0x{:X}",
            wparam.0, lparam.0
        ));
        use std::io::Write;
        let path = std::env::temp_dir().join("rustshell-tray-demo.log");
        if let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
        {
            let _ = writeln!(
                file,
                "click wparam=0x{:X} lparam=0x{:X}",
                wparam.0, lparam.0
            );
        }
        return LRESULT(0);
    }
    DefWindowProcW(hwnd, message, wparam, lparam)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::c_void;
    use std::sync::atomic::AtomicUsize;

    static LAST_MESSAGE: AtomicUsize = AtomicUsize::new(0);
    static LAST_WPARAM: AtomicUsize = AtomicUsize::new(0);
    static LAST_LPARAM: AtomicUsize = AtomicUsize::new(0);
    static TEST_CLASS_REGISTERED: AtomicBool = AtomicBool::new(false);

    unsafe extern "system" fn app_wndproc(
        hwnd: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if message == WM_APP + 7 {
            LAST_MESSAGE.store(message as usize, Ordering::Relaxed);
            LAST_WPARAM.store(wparam.0, Ordering::Relaxed);
            LAST_LPARAM.store(lparam.0 as usize, Ordering::Relaxed);
            return LRESULT(0);
        }
        DefWindowProcW(hwnd, message, wparam, lparam)
    }

    unsafe fn fake_app_window() -> HWND {
        let instance = GetModuleHandleW(None).unwrap();
        if !TEST_CLASS_REGISTERED.swap(true, Ordering::Relaxed) {
            let window_class = WNDCLASSW {
                lpfnWndProc: Some(app_wndproc),
                hInstance: HINSTANCE(instance.0),
                lpszClassName: w!("RustShellTrayTestApp"),
                ..Default::default()
            };
            assert_ne!(RegisterClassW(&window_class), 0);
        }
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("RustShellTrayTestApp"),
            w!("tray test"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(HINSTANCE(instance.0)),
            None,
        )
        .expect("test window")
    }

    #[test]
    fn parses_shell_packed_payload() {
        unsafe {
            let app = fake_app_window();
            let size = 8 + 956;
            let mut buffer = vec![0u8; size];
            fn put32(buffer: &mut [u8], offset: usize, value: u32) {
                buffer[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
            }
            put32(&mut buffer, 0, 0x3475_3423); // header magic the shell prepends
            put32(&mut buffer, 8, 956); // cbSize
            put32(&mut buffer, 12, app.0 as usize as u32); // 32-bit window handle
            put32(&mut buffer, 16, 7); // uID
            put32(&mut buffer, 20, 3); // uFlags
            put32(&mut buffer, 24, 0x1234); // uCallbackMessage
            put32(&mut buffer, 28, 0); // hIcon
            let tip: Vec<u16> = "Spakowana".encode_utf16().collect();
            for (index, value) in tip.iter().enumerate() {
                let offset = 32 + index * 2;
                buffer[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
            }
            put32(&mut buffer, 8 + 800, 4); // uVersion
            put32(&mut buffer, 20, 3 | NIF_STATE); // uFlags
            put32(&mut buffer, 288, NIS_HIDDEN); // dwState, za szTip
            put32(&mut buffer, 292, NIS_HIDDEN); // dwStateMask

            let mut copy = COPYDATASTRUCT {
                dwData: CD_ADD,
                cbData: size as u32,
                lpData: buffer.as_mut_ptr() as *mut c_void,
            };
            let notify = parse_notification(&copy).expect("spakowany payload");
            assert_eq!(notify.hwnd, app);
            assert_eq!(notify.uid, 7);
            assert_eq!(notify.callback, 0x1234);
            assert_eq!(notify.tip, "Spakowana");
            assert_eq!(notify.version, 4);
            assert!(notify_requests_hidden(&notify), "NIS_HIDDEN nie odczytany");

            // nieistniejace okno musi zostac odrzucone
            put32(&mut buffer, 12, 0xDEAD_BEEF);
            copy.lpData = buffer.as_mut_ptr() as *mut c_void;
            assert!(parse_notification(&copy).is_none());
        }
    }

    #[test]
    fn overflow_lists_hidden_before_spill() {
        ICONS.with(|icons| {
            let mut icons = icons.borrow_mut();
            icons.clear();
            for index in 0..4u32 {
                icons.push(TrayIcon {
                    hwnd: HWND::default(),
                    uid: index,
                    callback: 0,
                    tip: format!("ikona {index}"),
                    icon: None,
                    version: 0,
                    flags: 0,
                    hidden: index == 1,
                    user_hidden: None,
                });
            }
        });
        assert_eq!(hidden_count(), 1);
        assert_eq!(overflow_indices(4), vec![1]);
        assert_eq!(overflow_indices(2), vec![1, 3]);
        ICONS.with(|icons| icons.borrow_mut().clear());
    }

    fn send(host: HWND, data: &mut NOTIFYICONDATAW, message: usize) {
        let mut copy = COPYDATASTRUCT {
            dwData: message,
            cbData: size_of::<NOTIFYICONDATAW>() as u32,
            lpData: data as *mut NOTIFYICONDATAW as *mut c_void,
        };
        unsafe {
            SendMessageW(
                host,
                WM_COPYDATA,
                Some(WPARAM(0)),
                Some(LPARAM(&mut copy as *mut COPYDATASTRUCT as isize)),
            );
        }
    }

    #[test]
    fn registers_notifies_and_removes_icon() {
        unsafe {
            let host = ensure_host().expect("tray host");
            let app = fake_app_window();
            let mut notify = NOTIFYICONDATAW {
                cbSize: size_of::<NOTIFYICONDATAW>() as u32,
                hWnd: app,
                uID: 42,
                uFlags: windows::Win32::UI::Shell::NOTIFY_ICON_DATA_FLAGS(
                    NIF_MESSAGE | NIF_ICON | NIF_TIP,
                ),
                uCallbackMessage: WM_APP + 7,
                ..Default::default()
            };
            let tip: Vec<u16> = "Test tray".encode_utf16().collect();
            notify.szTip[..tip.len()].copy_from_slice(&tip);

            send(host, &mut notify, CD_ADD);
            assert_eq!(count(), 1, "ikona nie zostala dodana");
            assert_eq!(tip_at(0).as_deref(), Some("Test tray"));

            activate(0, false);
            assert_eq!(
                LAST_MESSAGE.load(Ordering::Relaxed),
                (WM_APP + 7) as usize,
                "aplikacja nie dostala callbacku"
            );
            assert_eq!(LAST_WPARAM.load(Ordering::Relaxed), 42);
            assert_eq!(
                LAST_LPARAM.load(Ordering::Relaxed),
                WM_LBUTTONUP as usize,
                "zly przycisk myszy w lParam"
            );

            send(host, &mut notify, CD_SET_VERSION);
            assert_eq!(ICONS.with(|icons| icons.borrow()[0].version), 0);

            notify.Anonymous.uVersion = NOTIFYICON_VERSION_4;
            send(host, &mut notify, CD_SET_VERSION);
            assert_eq!(ICONS.with(|icons| icons.borrow()[0].version), 4);

            activate(0, true);
            let mut cursor = POINT::default();
            let _ = GetCursorPos(&mut cursor);
            let wparam = LAST_WPARAM.load(Ordering::Relaxed) as u32;
            let lparam = LAST_LPARAM.load(Ordering::Relaxed) as u32;
            assert_eq!(wparam & 0xFFFF, 42, "LOWORD(wParam) musi niesc uID");
            assert_eq!(
                (wparam >> 16) as i16,
                cursor.x as i16,
                "HIWORD(wParam) musi niesc x kursora"
            );
            assert_eq!(
                lparam & 0xFFFF,
                (cursor.y as u32) & 0xFFFF,
                "LOWORD(lParam) musi niesc y kursora"
            );
            // A v4 icon expects a notification code, not a raw mouse message.
            assert_eq!(
                lparam >> 16,
                WM_CONTEXTMENU & 0xFFFF,
                "a right click must send WM_CONTEXTMENU in HIWORD"
            );

            activate(0, false);
            let lparam = LAST_LPARAM.load(Ordering::Relaxed) as u32;
            assert_eq!(
                lparam >> 16,
                NIN_SELECT & 0xFFFF,
                "lewy klik musi wyslac NIN_SELECT w HIWORD"
            );

            send(host, &mut notify, CD_DELETE);
            assert_eq!(count(), 0, "ikona nie zostala usunieta");
        }
    }
}

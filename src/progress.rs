#![allow(unsafe_op_in_unsafe_fn)]

//! Badges, progress and overlays on taskbar buttons.
//!
//! On a normal Windows install `ITaskbarList3` is implemented by Explorer: an
//! application calls it, Explorer draws the progress bar. That CLSID cannot be
//! shared — registering it ourselves would break Explorer, which is why this
//! module does **not** do that.
//!
//! Instead the shell accepts the same information over its own tray protocol:
//! an application sends `WM_COPYDATA` to the `Shell_TrayWnd` host with
//! `dwData = RS_NOTIFY_PROGRESS` and a packed
//! `{ hwnd: u32, completed: u64, total: u64, state: u32, text: utf16[MAX] }`.
//! `--progress-demo` exercises the path end to end so the rendering can be
//! verified without a cooperating application.

use std::cell::RefCell;
use std::collections::HashMap;

use windows::Win32::Foundation::HWND;

/// `COPYDATASTRUCT::dwData` that carries progress for one window.
pub const RS_NOTIFY_PROGRESS: usize = 100;

/// 0 = no progress, 1 = normal, 2 = paused, 3 = error, 4 = indeterminate.
pub type ProgressState = u8;

#[derive(Clone, Debug, PartialEq)]
pub struct Progress {
    pub completed: u64,
    pub total: u64,
    pub state: ProgressState,
    /// Optional badge text shown over the icon ("3" unread, "1" windows).
    pub badge: Option<String>,
}

impl Progress {
    pub fn fraction(&self) -> f32 {
        if self.total == 0 {
            return 0.0;
        }
        (self.completed as f32 / self.total as f32).clamp(0.0, 1.0)
    }

    #[allow(dead_code)]
    pub fn is_active(&self) -> bool {
        self.state != 0
    }
}

thread_local! {
    static BY_WINDOW: RefCell<HashMap<isize, Progress>> = RefCell::new(HashMap::new());
}

pub fn set(hwnd: HWND, progress: Progress) {
    BY_WINDOW.with(|map| {
        map.borrow_mut().insert(hwnd.0 as isize, progress);
    });
    unsafe { crate::taskbar::repaint_bars() };
}

pub fn clear(hwnd: HWND) {
    BY_WINDOW.with(|map| {
        map.borrow_mut().remove(&(hwnd.0 as isize));
    });
    unsafe { crate::taskbar::repaint_bars() };
}

#[allow(dead_code)]
pub fn of(hwnd: HWND) -> Option<Progress> {
    BY_WINDOW.with(|map| map.borrow().get(&(hwnd.0 as isize)).cloned())
}

/// Progress of whichever window in the group reports some, so a grouped button
/// shows the state of the window that is doing the work.
pub fn for_windows(windows: &[HWND]) -> Option<Progress> {
    windows.iter().find_map(|hwnd| of(*hwnd))
}

#[allow(dead_code)]
pub fn count() -> usize {
    BY_WINDOW.with(|map| map.borrow().len())
}

#[allow(dead_code)]
pub fn clear_all() {
    BY_WINDOW.with(|map| map.borrow_mut().clear());
}

/// Decodes the packed payload described in the module docs.
pub fn decode(payload: &[u8]) -> Option<(HWND, Progress)> {
    if payload.len() < 24 {
        return None;
    }
    let read_u32 = |offset: usize| {
        u32::from_le_bytes([
            payload[offset],
            payload[offset + 1],
            payload[offset + 2],
            payload[offset + 3],
        ])
    };
    let read_u64 = |offset: usize| {
        u64::from_le_bytes([
            payload[offset],
            payload[offset + 1],
            payload[offset + 2],
            payload[offset + 3],
            payload[offset + 4],
            payload[offset + 5],
            payload[offset + 6],
            payload[offset + 7],
        ])
    };
    let target = HWND(read_u32(0) as usize as *mut _);
    if target.0.is_null() {
        return None;
    }
    let completed = read_u64(4);
    let total = read_u64(12);
    let state = (read_u32(20) & 0xFF) as ProgressState;
    let badge = if payload.len() > 24 {
        let units: Vec<u16> = payload[24..]
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .take_while(|unit| *unit != 0)
            .collect();
        let text = String::from_utf16_lossy(&units);
        (!text.is_empty()).then_some(text)
    } else {
        None
    };
    Some((
        target,
        Progress {
            completed,
            total,
            state,
            badge,
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_packed_payload() {
        let mut payload = Vec::new();
        payload.extend_from_slice(&(0x1234u32).to_le_bytes());
        payload.extend_from_slice(&(30u64).to_le_bytes());
        payload.extend_from_slice(&(100u64).to_le_bytes());
        payload.extend_from_slice(&(1u32).to_le_bytes());
        for unit in "3".encode_utf16() {
            payload.extend_from_slice(&unit.to_le_bytes());
        }
        payload.extend_from_slice(&0u16.to_le_bytes());

        let (hwnd, progress) = decode(&payload).expect("payload");
        assert_eq!(hwnd.0 as usize, 0x1234);
        assert_eq!(progress.completed, 30);
        assert_eq!(progress.total, 100);
        assert_eq!(progress.state, 1);
        assert_eq!(progress.badge.as_deref(), Some("3"));
        assert!((progress.fraction() - 0.3).abs() < 0.001);
    }

    #[test]
    fn rejects_short_payload() {
        assert!(decode(&[0u8; 8]).is_none());
    }
}

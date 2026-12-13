#![allow(unsafe_op_in_unsafe_fn)]

//! Keyboard layout indicator: the `EN` / `PL` chip Windows shows in the tray
//! once more than one input language is installed.
//!
//! The label is cached; the bar re-reads it on its one-second tick and on
//! `WM_INPUTLANGCHANGE`, so switching the layout with `Alt+Shift` updates the
//! chip without any polling of the keyboard.

use std::cell::Cell;

use windows::Win32::Globalization::{GetLocaleInfoW, LOCALE_SISO639LANGNAME};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    ActivateKeyboardLayout, GetKeyboardLayout, GetKeyboardLayoutList, HKL, KLF_SETFORPROCESS,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetForegroundWindow, GetWindowThreadProcessId, PostMessageW,
};

/// Posted to the focused window to change the input language of its thread.
const WM_INPUTLANGCHANGEREQUEST: u32 = 0x0050;

thread_local! {
    static STATE: Cell<State> = const { Cell::new(State { label: [0; 4], len: 0, layouts: 0 }) };
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct State {
    /// UTF-16 of the label, without a terminator.
    label: [u16; 4],
    len: u8,
    layouts: u8,
}

/// Upper-case ISO 639 code of the layout the shell thread is using.
pub fn label() -> String {
    STATE.with(|state| {
        let state = state.get();
        String::from_utf16_lossy(&state.label[..state.len as usize])
    })
}

/// Number of installed input layouts; the chip is hidden when there is only one.
pub fn count() -> usize {
    STATE.with(|state| state.get().layouts as usize)
}

/// Re-reads the current layout and returns true when the chip must repaint.
pub fn refresh() -> bool {
    let layouts = installed().len();
    let text = current_label();
    let mut label = [0u16; 4];
    let len = text.encode_utf16().count().min(label.len());
    for (slot, unit) in label.iter_mut().zip(text.encode_utf16()) {
        *slot = unit;
    }
    let next = State {
        label,
        len: len as u8,
        layouts: layouts.min(u8::MAX as usize) as u8,
    };
    STATE.with(|state| {
        let changed = state.get() != next;
        state.set(next);
        changed
    })
}

/// Switches to the next installed layout, the way clicking the chip does.
pub fn cycle() {
    let layouts = installed();
    if layouts.len() < 2 {
        return;
    }
    let current = current_layout();
    let index = layouts
        .iter()
        .position(|layout| *layout == current)
        .unwrap_or(0);
    let next = layouts[(index + 1) % layouts.len()];
    unsafe {
        let foreground = GetForegroundWindow();
        if !foreground.is_invalid() {
            let _ = PostMessageW(
                Some(foreground),
                WM_INPUTLANGCHANGEREQUEST,
                windows::Win32::Foundation::WPARAM(0),
                windows::Win32::Foundation::LPARAM(next.0 as isize),
            );
        }
        if ActivateKeyboardLayout(next, KLF_SETFORPROCESS).is_err() {
            crate::trace::line("input: ActivateKeyboardLayout failed");
        }
    }
    refresh();
    crate::trace::line(&format!("input: layout -> {}", label()));
}

fn installed() -> Vec<HKL> {
    let count = unsafe { GetKeyboardLayoutList(None) }.max(0) as usize;
    let mut layouts = vec![HKL::default(); count];
    if count == 0 {
        return layouts;
    }
    let filled = unsafe { GetKeyboardLayoutList(Some(&mut layouts)) }.max(0) as usize;
    layouts.truncate(filled.min(count));
    layouts
}

/// Layout of the thread that owns the foreground window: that is the layout the
/// user is actually typing with, which is what the chip must show. The shell
/// thread has its own layout and would be wrong as soon as another app is active.
fn current_layout() -> HKL {
    let foreground = unsafe { GetForegroundWindow() };
    if !foreground.is_invalid() {
        let thread = unsafe { GetWindowThreadProcessId(foreground, None) };
        if thread != 0 {
            return unsafe { GetKeyboardLayout(thread) };
        }
    }
    unsafe { GetKeyboardLayout(0) }
}

fn current_label() -> String {
    let hkl = current_layout();
    let langid = (hkl.0 as usize as u32) & 0xFFFF;
    // `MAKELCID(langid, SORT_DEFAULT)` is the language id itself.
    let lcid = langid;
    let mut buffer = [0u16; 16];
    let length = unsafe { GetLocaleInfoW(lcid, LOCALE_SISO639LANGNAME, Some(&mut buffer)) };
    if length <= 1 {
        return "??".to_string();
    }
    let text = String::from_utf16_lossy(&buffer[..(length - 1) as usize]);
    text.to_uppercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_installed_list_contains_the_current_layout() {
        let layouts = installed();
        assert!(!layouts.is_empty());
        let current = current_layout();
        assert!(layouts.contains(&current));
    }

    #[test]
    fn the_label_is_a_short_code() {
        assert!(refresh());
        let label = label();
        assert!(label.len() >= 2, "label was {label:?}");
        assert!(label.len() <= 4, "label was {label:?}");
        assert!(label.chars().all(|c| c.is_ascii_uppercase()));
    }
}

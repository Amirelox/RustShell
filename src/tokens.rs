#![allow(dead_code)]

//! Design tokens for the taskbar, in DIP (96 dpi = 1 px).
//!
//! Values marked `measured` come from `tools/measure-taskbar.ps1` run against
//! the real Windows 11 taskbar; see `docs/taskbar-reference.md`. Values marked
//! `estimated` still need a measurement before P1 (visual parity) can be
//! signed off.

/// Bar height. Measured: 48 px on a 96 dpi monitor.
pub const BAR_HEIGHT: f32 = 48.0;

/// Start button. Measured: 55 DIP wide, full bar height.
pub const START_WIDTH: f32 = 55.0;

/// Search button when the taskbar shows the icon variant. Measured: 44 DIP.
pub const SEARCH_WIDTH: f32 = 44.0;

/// Per-application button. Measured: 44 x 48 DIP (icon only in Windows 11).
pub const APP_BUTTON_WIDTH: f32 = 44.0;
pub const APP_BUTTON_HEIGHT: f32 = 48.0;

/// Task view button. Measured: 44 DIP (same as an app button).
pub const TASK_VIEW_WIDTH: f32 = 44.0;

/// System tray buttons that open Quick Settings. Measured 24 DIP each, the
/// battery badge is 28.
pub const TRAY_WIFI_WIDTH: f32 = 24.0;
pub const TRAY_VOLUME_WIDTH: f32 = 24.0;
pub const TRAY_BATTERY_WIDTH: f32 = 28.0;
pub const SYSTEM_TRAY_WIDTH: f32 = TRAY_WIFI_WIDTH + TRAY_VOLUME_WIDTH + TRAY_BATTERY_WIDTH;

/// Application icon inside a button. Estimated 24 DIP (needs a pixel probe of
/// the icon bounds; UIA only reports the button).
pub const APP_ICON: f32 = 24.0;

/// Gap between neighbouring application buttons. Measured: 0 (44 wide buttons
/// at 44 px pitch).
pub const APP_BUTTON_GAP: f32 = 0.0;

/// Running indicator pill under the icon. Estimated from screenshots.
pub const INDICATOR_ACTIVE_WIDTH: f32 = 16.0;
pub const INDICATOR_IDLE_WIDTH: f32 = 6.0;
pub const INDICATOR_HEIGHT: f32 = 3.0;
pub const INDICATOR_BOTTOM: f32 = 3.0;

/// Tray icon slot. Measured: 24 DIP per icon button (28 for battery).
pub const TRAY_SLOT: f32 = 24.0;
pub const TRAY_ICON: f32 = 16.0;

/// Overflow chevron. Measured: 32 DIP.
pub const TRAY_OVERFLOW_WIDTH: f32 = 32.0;

/// Clock button. Measured: 65 DIP wide on this machine (date + time).
pub const CLOCK_WIDTH: f32 = 65.0;

/// Right edge margin. Measured: the clock ends 8 DIP before the screen edge.
pub const RIGHT_MARGIN: f32 = 8.0;

/// Notification bell button. Estimated 40 DIP (no bell on the measured bar).
pub const BELL_WIDTH: f32 = 40.0;

/// Quick settings button. Estimated 40 DIP.
pub const QUICK_SETTINGS_WIDTH: f32 = 40.0;

/// Corner radius of a hovered/active button. Windows 11 uses 4 DIP.
pub const BUTTON_RADIUS: f32 = 4.0;

/// Padding used by flyouts.
pub const FLYOUT_PADDING: f32 = 16.0;
pub const FLYOUT_RADIUS: f32 = 8.0;

/// Converts DIP to whole pixels for a monitor DPI.
pub fn px(dips: f32, dpi: u32) -> i32 {
    (dips * dpi.max(96) as f32 / 96.0).round() as i32
}

pub fn scale(dpi: u32) -> f32 {
    dpi.max(96) as f32 / 96.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_dips_to_pixels_at_common_scales() {
        assert_eq!(px(48.0, 96), 48);
        assert_eq!(px(48.0, 120), 60);
        assert_eq!(px(48.0, 144), 72);
        assert_eq!(px(48.0, 192), 96);
        assert_eq!(px(55.0, 192), 110);
        // never below 96 dpi, even on bogus input
        assert_eq!(px(48.0, 0), 48);
    }
}

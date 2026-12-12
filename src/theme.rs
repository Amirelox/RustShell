#![allow(unsafe_op_in_unsafe_fn)]

//! Taskbar theme: dark/light palette plus the system accent colour.
//!
//! Sources, all read from the live system so a theme switch is picked up
//! without restarting the shell:
//!   * `HKCU\...\Themes\Personalize` — `AppsUseLightTheme`
//!   * `HKCU\...\DWM` — `AccentColor` (0xAABBGGRR) and `ColorPrevalence`
//!   * `SystemParametersInfo(SPI_GETHIGHCONTRAST)` for the high contrast flag
//!
//! The measured Windows 11 taskbar is translucent over the wallpaper, so the
//! flat colours below are the composited equivalents; matching the Mica layer
//! itself is a separate task (see plan 7.19).

use std::cell::Cell;
use std::sync::atomic::{AtomicI8, Ordering};

use windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F;
use windows::Win32::Graphics::Gdi::{
    COLOR_BTNSHADOW, COLOR_HIGHLIGHT, COLOR_HIGHLIGHTTEXT, COLOR_WINDOW, COLOR_WINDOWTEXT,
};
use windows::Win32::System::Registry::{
    HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RRF_RT_REG_SZ, RegGetValueW,
};
use windows::Win32::UI::Accessibility::HIGHCONTRASTW;
use windows::Win32::UI::WindowsAndMessaging::{
    SPI_GETHIGHCONTRAST, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
};
use windows::core::PCWSTR;

const PERSONALIZE: PCWSTR =
    windows::core::w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize");
const DWM: PCWSTR = windows::core::w!("Software\\Microsoft\\Windows\\DWM");

/// 0 = auto, 1 = force dark, -1 = force light (used by `--theme=`).
static OVERRIDE: AtomicI8 = AtomicI8::new(0);

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Theme {
    pub dark: bool,
    pub high_contrast: bool,
    pub accent: D2D1_COLOR_F,
    pub background: D2D1_COLOR_F,
    pub border: D2D1_COLOR_F,
    pub hover: D2D1_COLOR_F,
    pub active: D2D1_COLOR_F,
    pub text: D2D1_COLOR_F,
    pub muted: D2D1_COLOR_F,
    pub on_accent: D2D1_COLOR_F,
    /// Elevated surface used by flyouts (start menu, panels), lighter than the bar.
    pub flyout: D2D1_COLOR_F,
}

thread_local! {
    /// Cached flyout palette so painting never touches the registry.
    static FLYOUT_PALETTE: Cell<(D2D1_COLOR_F, D2D1_COLOR_F)> = const {
        Cell::new((
            D2D1_COLOR_F { r: 0.165, g: 0.169, b: 0.176, a: 1.0 },
            D2D1_COLOR_F { r: 0.0, g: 0.379, b: 0.996, a: 1.0 },
        ))
    };
}

/// Flyout background colour (measured: `#2A2B2D` in the dark theme).
pub fn flyout() -> D2D1_COLOR_F {
    FLYOUT_PALETTE.with(|palette| palette.get().0)
}

/// Accent used inside flyouts (sliders, selection, today).
pub fn flyout_accent() -> D2D1_COLOR_F {
    FLYOUT_PALETTE.with(|palette| palette.get().1)
}

/// Refreshes the cached flyout palette from the live theme.
pub fn refresh_flyout() {
    let theme = Theme::effective();
    FLYOUT_PALETTE.with(|palette| palette.set((theme.flyout, theme.accent)));
}

const fn rgb(r: f32, g: f32, b: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r, g, b, a: 1.0 }
}

fn hex(value: u32) -> D2D1_COLOR_F {
    let r = (value & 0xFF) as f32 / 255.0;
    let g = ((value >> 8) & 0xFF) as f32 / 255.0;
    let b = ((value >> 16) & 0xFF) as f32 / 255.0;
    rgb(r, g, b)
}

impl Theme {
    pub fn dark_palette() -> Self {
        Self {
            dark: true,
            high_contrast: false,
            // Default Windows 11 accent, replaced by the registry value.
            accent: hex(0x00FF_C24C),
            background: hex(0x0020_2020),
            flyout: hex(0x002A_2B2D),
            border: hex(0x0043_4343),
            hover: hex(0x002D_2D2D),
            active: hex(0x003A_3A3A),
            text: hex(0x00F0_F0F0),
            muted: hex(0x00A0_A0A0),
            on_accent: hex(0x0010_1010),
        }
    }

    pub fn light_palette() -> Self {
        Self {
            dark: false,
            high_contrast: false,
            accent: hex(0x00FF_C24C),
            background: hex(0x00F3_F3F3),
            flyout: hex(0x00F9_F9F9),
            border: hex(0x00E5_E5E5),
            hover: hex(0x00E9_E9E9),
            active: hex(0x00DA_DADA),
            text: hex(0x001A_1A1A),
            muted: hex(0x005A_5A5A),
            on_accent: hex(0x00FF_FFFF),
        }
    }

    fn with_accent(mut self, accent: Option<u32>, accent_on_taskbar: bool) -> Self {
        if let Some(value) = accent {
            self.accent = hex(value);
            if accent_on_taskbar {
                // Windows paints the whole bar with the accent colour when the
                // option is enabled. Verified against the measurement harness.
                self.background = darken(hex(value), 0.55);
                self.border = darken(hex(value), 0.45);
            }
        }
        self
    }

    /// Reads the live system theme.
    pub fn detect() -> Self {
        let light = read_dword(PERSONALIZE, "AppsUseLightTheme").unwrap_or(0) != 0;
        let accent = read_dword(DWM, "AccentColor");
        let accent_on_taskbar = read_dword(DWM, "ColorPrevalence").unwrap_or(0) != 0;
        let high_contrast = read_high_contrast();

        let base = if light {
            Self::light_palette()
        } else {
            Self::dark_palette()
        };
        let mut theme = base.with_accent(accent, accent_on_taskbar);
        theme.high_contrast = high_contrast;
        if high_contrast {
            theme = theme.high_contrast_override();
        }
        theme
    }

    /// Replaces the palette with the system high contrast colours.
    fn high_contrast_override(mut self) -> Self {
        let window = system_color(COLOR_WINDOW);
        let text = system_color(COLOR_WINDOWTEXT);
        let highlight = system_color(COLOR_HIGHLIGHT);
        self.background = window;
        self.flyout = window;
        self.border = system_color(COLOR_BTNSHADOW);
        self.hover = highlight;
        self.active = highlight;
        self.text = text;
        self.muted = text;
        self.accent = highlight;
        self.on_accent = system_color(COLOR_HIGHLIGHTTEXT);
        self.dark = false;
        self
    }

    /// Applies the `--theme=` override on top of detected settings.
    pub fn effective() -> Self {
        let mut theme = Self::detect();
        match OVERRIDE.load(Ordering::Relaxed) {
            1 => {
                let accent = theme.accent;
                let on_taskbar = read_dword(DWM, "ColorPrevalence").unwrap_or(0) != 0;
                theme = Self::dark_palette().with_accent(Some(color_dword(accent)), on_taskbar);
            }
            -1 => {
                let accent = theme.accent;
                let on_taskbar = read_dword(DWM, "ColorPrevalence").unwrap_or(0) != 0;
                theme = Self::light_palette().with_accent(Some(color_dword(accent)), on_taskbar);
            }
            _ => {}
        }
        theme
    }
}

/// Converts a colour back to the 0xAABBGGRR form the registry uses.
fn color_dword(color: D2D1_COLOR_F) -> u32 {
    let r = (color.r.clamp(0.0, 1.0) * 255.0).round() as u32;
    let g = (color.g.clamp(0.0, 1.0) * 255.0).round() as u32;
    let b = (color.b.clamp(0.0, 1.0) * 255.0).round() as u32;
    (r & 0xFF) | ((g & 0xFF) << 8) | ((b & 0xFF) << 16)
}

fn darken(color: D2D1_COLOR_F, factor: f32) -> D2D1_COLOR_F {
    rgb(color.r * factor, color.g * factor, color.b * factor)
}

/// System colour as a Direct2D colour (`GetSysColor` returns 0x00BBGGRR).
fn system_color(index: windows::Win32::Graphics::Gdi::SYS_COLOR_INDEX) -> D2D1_COLOR_F {
    let value = unsafe { windows::Win32::Graphics::Gdi::GetSysColor(index) };
    rgb(
        (value & 0xFF) as f32 / 255.0,
        ((value >> 8) & 0xFF) as f32 / 255.0,
        ((value >> 16) & 0xFF) as f32 / 255.0,
    )
}

/// Windows 11 centres the taskbar cluster by default (`TaskbarAl` = 1).
#[allow(dead_code)] // superseded by settings::current().centered, kept for reference
pub fn taskbar_centered() -> bool {
    const ADVANCED: PCWSTR =
        windows::core::w!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced");
    read_dword(ADVANCED, "TaskbarAl").unwrap_or(1) != 0
}

pub fn set_override(dark: Option<bool>) {
    OVERRIDE.store(
        match dark {
            Some(true) => 1,
            Some(false) => -1,
            None => 0,
        },
        Ordering::Relaxed,
    );
}

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(Some(0)).collect()
}

pub(crate) fn read_dword(path: PCWSTR, name: &str) -> Option<u32> {
    let name = wide(name);
    let mut value = 0u32;
    let mut size = std::mem::size_of::<u32>() as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            path,
            PCWSTR(name.as_ptr()),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut value as *mut u32 as *mut std::ffi::c_void),
            Some(&mut size),
        )
    };
    status.is_ok().then_some(value)
}

#[allow(dead_code)]
pub(crate) fn read_string(path: PCWSTR, name: &str) -> Option<String> {
    let name = wide(name);
    let mut buffer = [0u16; 256];
    let mut size = (buffer.len() * 2) as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            path,
            PCWSTR(name.as_ptr()),
            RRF_RT_REG_SZ,
            None,
            Some(buffer.as_mut_ptr() as *mut std::ffi::c_void),
            Some(&mut size),
        )
    };
    status.is_ok().then(|| {
        let length = buffer.iter().position(|value| *value == 0).unwrap_or(0);
        String::from_utf16_lossy(&buffer[..length])
    })
}

fn read_high_contrast() -> bool {
    let mut info = HIGHCONTRASTW {
        cbSize: std::mem::size_of::<HIGHCONTRASTW>() as u32,
        ..Default::default()
    };
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETHIGHCONTRAST,
            info.cbSize,
            Some(&mut info as *mut HIGHCONTRASTW as *mut std::ffi::c_void),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    ok.is_ok() && info.dwFlags.0 & 0x0000_0001 != 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_abgr_converts_to_rgb() {
        // AccentColor 0x00FF_C24C is B=FF, G=C2, R=4C -> #4CC2FF.
        let color = hex(0x00FF_C24C);
        assert!((color.r - 0x4C as f32 / 255.0).abs() < 0.001);
        assert!((color.g - 0xC2 as f32 / 255.0).abs() < 0.001);
        assert!((color.b - 0xFF as f32 / 255.0).abs() < 0.001);
        assert_eq!(color.a, 1.0);
    }

    #[test]
    fn color_survives_the_dword_round_trip() {
        for value in [0x00FF_C24C, 0x0020_2020, 0x0000_0000, 0x00FF_FFFF] {
            let color = hex(value);
            assert_eq!(color_dword(color), value & 0x00FF_FFFF);
        }
    }

    #[test]
    fn palettes_are_distinguishable() {
        let dark = Theme::dark_palette();
        let light = Theme::light_palette();
        assert!(dark.dark && !light.dark);
        assert!(dark.background.r < light.background.r);
        assert!(dark.text.r > light.text.r);
        // Text must contrast with the background in both palettes.
        assert!((dark.text.r - dark.background.r).abs() > 0.5);
        assert!((light.text.r - light.background.r).abs() > 0.5);
    }

    #[test]
    fn high_contrast_uses_system_colours() {
        let theme = Theme::dark_palette().high_contrast_override();
        // System colours are pure black/white-ish, never the dark palette.
        assert_ne!(theme.background, Theme::dark_palette().background);
        assert!(!theme.high_contrast, "flaga ustawiana przez detect()");
    }

    #[test]
    fn accent_changes_background_only_when_enabled() {
        let plain = Theme::dark_palette().with_accent(Some(0x0000_FF00), false);
        assert_eq!(plain.background, Theme::dark_palette().background);

        let tinted = Theme::dark_palette().with_accent(Some(0x0000_FF00), true);
        assert_ne!(tinted.background, Theme::dark_palette().background);
        assert!(
            tinted.background.g > tinted.background.r,
            "akcent zielony musi zafarbowac tlo na zielono"
        );
    }
}

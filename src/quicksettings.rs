#![allow(unsafe_op_in_unsafe_fn)]

//! Quick settings flyout: volume and brightness sliders plus action tiles.
//!
//! Radios are not toggled here — Windows owns those endpoints and a private
//! implementation would fight it — so the tiles open the matching Settings
//! page instead of pretending to switch hardware.

use std::mem::size_of;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dwm::{
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    BeginPaint, EndPaint, GetMonitorInfoW, InvalidateRect, MONITOR_DEFAULTTONEAREST, MONITORINFO,
    MonitorFromRect, PAINTSTRUCT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, SetCapture, SetFocus, VK_ESCAPE,
};
use windows::Win32::UI::Shell::{ABE_BOTTOM, ABE_TOP, ShellExecuteW};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

const CLASS_NAME: PCWSTR = w!("RustShellQuickSettings");
const WINDOW_TITLE: PCWSTR = w!("RustShell Quick Settings");

// Measured Windows 11 layout: tiles on top, sliders below, footer at the
// bottom with the battery state and the gear that opens Settings.
const WIDTH: f32 = 360.0;
const PADDING: f32 = 16.0;
const SLIDER_ROW: f32 = 52.0;
const TRACK_HEIGHT: f32 = 6.0;
const KNOB_RADIUS: f32 = 9.0;
const TILE_COLUMNS: usize = 3;
const TILE_ROWS: usize = 2;
const TILE_HEIGHT: f32 = 64.0;
const TILE_GAP: f32 = 8.0;
const TILES_TOP: f32 = PADDING;
const DOTS_TOP: f32 = TILES_TOP + TILE_ROWS as f32 * (TILE_HEIGHT + TILE_GAP) + 2.0;
const DOTS_HEIGHT: f32 = 12.0;
const SLIDERS_TOP: f32 = DOTS_TOP + DOTS_HEIGHT + 20.0;
const FOOTER_HEIGHT: f32 = 52.0;
const HEIGHT: f32 = SLIDERS_TOP + SLIDER_ROW * 2.0 + FOOTER_HEIGHT;
const TILES_PER_PAGE: usize = TILE_COLUMNS * TILE_ROWS;
const CLOSE_GUARD_MILLIS: u64 = 300;

const BORDER: D2D1_COLOR_F = D2D1_COLOR_F {
    r: 0.22,
    g: 0.23,
    b: 0.26,
    a: 1.0,
};
const TRACK: D2D1_COLOR_F = D2D1_COLOR_F {
    r: 0.22,
    g: 0.23,
    b: 0.26,
    a: 1.0,
};
const TILE: D2D1_COLOR_F = D2D1_COLOR_F {
    r: 0.16,
    g: 0.165,
    b: 0.185,
    a: 1.0,
};
const TILE_ON: D2D1_COLOR_F = D2D1_COLOR_F {
    r: 0.22,
    g: 0.42,
    b: 0.55,
    a: 1.0,
};
const TEXT: D2D1_COLOR_F = D2D1_COLOR_F {
    r: 0.94,
    g: 0.94,
    b: 0.95,
    a: 1.0,
};
const MUTED: D2D1_COLOR_F = D2D1_COLOR_F {
    r: 0.62,
    g: 0.64,
    b: 0.68,
    a: 1.0,
};

const FONT_PRIMARY: PCWSTR = w!("Segoe UI Variable Text");
const FONT_FALLBACK: PCWSTR = w!("Segoe UI");
const FONT_GLYPHS: PCWSTR = w!("Segoe MDL2 Assets");
const LOCALE: PCWSTR = w!("pl-PL");

const GLYPH_VOLUME: &str = "\u{E767}";
const GLYPH_MUTE: &str = "\u{E74F}";
const GLYPH_BRIGHTNESS: &str = "\u{E706}";
const GLYPH_SETTINGS: &str = "\u{E713}";
const GLYPH_WIFI: &str = "\u{E701}";
const GLYPH_BLUETOOTH: &str = "\u{E702}";
const GLYPH_AIRPLANE: &str = "\u{E709}";
const GLYPH_BATTERY: &str = "\u{E83F}";
const GLYPH_ACCESS: &str = "\u{E776}";
const GLYPH_NIGHT: &str = "\u{E708}";
const GLYPH_PROJECT: &str = "\u{E7F4}";

static WINDOW_HWND: AtomicIsize = AtomicIsize::new(0);
static VISIBLE: AtomicBool = AtomicBool::new(false);
static CLASS_REGISTERED: AtomicBool = AtomicBool::new(false);
static LAST_CLOSED_MS: AtomicU64 = AtomicU64::new(0);

const TILES: [(&str, &str, &str); 9] = [
    ("Mute", GLYPH_VOLUME, ""),
    ("Wi-Fi", GLYPH_WIFI, "ms-settings:network-wifi"),
    ("Bluetooth", GLYPH_BLUETOOTH, "ms-settings:bluetooth"),
    (
        "Airplane mode",
        GLYPH_AIRPLANE,
        "ms-settings:network-airplanemode",
    ),
    ("Battery", GLYPH_BATTERY, "ms-settings:batterysaver"),
    ("Accessibility", GLYPH_ACCESS, "ms-settings:easeofaccess"),
    ("Night light", GLYPH_NIGHT, "ms-settings:nightlight"),
    ("Project", GLYPH_PROJECT, "ms-settings:display"),
    ("Settings", GLYPH_SETTINGS, "ms-settings:"),
];

const PAGE_COUNT: usize = TILES.len().div_ceil(TILES_PER_PAGE);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Hit {
    VolumeTrack,
    BrightnessTrack,
    Tile(usize),
    Dot(usize),
    Battery,
    Gear,
}

pub fn is_open() -> bool {
    VISIBLE.load(Ordering::Relaxed)
}

/// Maps a pointer position on a track to a percentage.
pub fn percent_at(x: f32, track: D2D_RECT_F) -> u32 {
    let width = (track.right - track.left).max(1.0);
    (((x - track.left) / width).clamp(0.0, 1.0) * 100.0).round() as u32
}

struct QuickSettings {
    hwnd: HWND,
    d2d: ID2D1Factory,
    target: Option<ID2D1HwndRenderTarget>,
    background: Option<ID2D1SolidColorBrush>,
    border: Option<ID2D1SolidColorBrush>,
    track: Option<ID2D1SolidColorBrush>,
    tile: Option<ID2D1SolidColorBrush>,
    tile_on: Option<ID2D1SolidColorBrush>,
    text: Option<ID2D1SolidColorBrush>,
    muted: Option<ID2D1SolidColorBrush>,
    accent: Option<ID2D1SolidColorBrush>,
    value_format: IDWriteTextFormat,
    tile_format: IDWriteTextFormat,
    glyph_format: IDWriteTextFormat,
    volume: u32,
    brightness: Option<u32>,
    muted_audio: bool,
    dragging: Option<u8>,
    hovered: Option<Hit>,
    page: usize,
    anchor: RECT,
    edge: u32,
    dpi: u32,
}

impl QuickSettings {
    unsafe fn new(hwnd: HWND) -> windows::core::Result<Self> {
        let (d2d, dwrite) = crate::gfx::factories()?;
        Ok(Self {
            hwnd,
            d2d,
            target: None,
            background: None,
            border: None,
            track: None,
            tile: None,
            tile_on: None,
            text: None,
            muted: None,
            accent: None,
            value_format: format(&dwrite, FONT_PRIMARY, 12.5)?,
            tile_format: format(&dwrite, FONT_PRIMARY, 12.0)?,
            glyph_format: format(&dwrite, FONT_GLYPHS, 16.0)?,
            volume: 0,
            brightness: None,
            muted_audio: false,
            dragging: None,
            hovered: None,
            page: 0,
            anchor: RECT::default(),
            edge: ABE_BOTTOM,
            dpi: 96,
        })
    }

    fn refresh_values(&mut self) {
        self.volume = crate::audio::volume().unwrap_or(0);
        self.muted_audio = crate::audio::muted();
        self.brightness = crate::audio::brightness();
    }

    unsafe fn ensure_target(&mut self) -> windows::core::Result<()> {
        let dpi = GetDpiForWindow(self.hwnd).max(96) as f32;
        let mut client = RECT::default();
        GetClientRect(self.hwnd, &mut client)?;
        let width = (client.right - client.left).max(1) as u32;
        let height = (client.bottom - client.top).max(1) as u32;

        let mut resize_error: Option<windows::core::Error> = None;
        let mut resize_lost = false;
        match &self.target {
            None => {
                let properties = D2D1_RENDER_TARGET_PROPERTIES {
                    r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
                    pixelFormat: D2D1_PIXEL_FORMAT {
                        format: DXGI_FORMAT_B8G8R8A8_UNORM,
                        alphaMode: D2D1_ALPHA_MODE_IGNORE,
                    },
                    dpiX: dpi,
                    dpiY: dpi,
                    usage: D2D1_RENDER_TARGET_USAGE_NONE,
                    minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
                };
                let hwnd_properties = D2D1_HWND_RENDER_TARGET_PROPERTIES {
                    hwnd: self.hwnd,
                    pixelSize: D2D_SIZE_U { width, height },
                    presentOptions: D2D1_PRESENT_OPTIONS_NONE,
                };
                let target = self
                    .d2d
                    .CreateHwndRenderTarget(&properties, &hwnd_properties)?;
                self.background =
                    Some(target.CreateSolidColorBrush(&crate::theme::flyout(), None)?);
                self.border = Some(target.CreateSolidColorBrush(&BORDER, None)?);
                self.track = Some(target.CreateSolidColorBrush(&TRACK, None)?);
                self.tile = Some(target.CreateSolidColorBrush(&TILE, None)?);
                self.tile_on = Some(target.CreateSolidColorBrush(&TILE_ON, None)?);
                self.text = Some(target.CreateSolidColorBrush(&TEXT, None)?);
                self.muted = Some(target.CreateSolidColorBrush(&MUTED, None)?);
                self.accent =
                    Some(target.CreateSolidColorBrush(&crate::theme::flyout_accent(), None)?);
                self.target = Some(target);
            }
            Some(target) => {
                let size = target.GetPixelSize();
                if size.width != width || size.height != height {
                    if let Err(error) = target.Resize(&D2D_SIZE_U { width, height }) {
                        resize_lost = crate::gfx::device_lost(error.code());
                        resize_error = Some(error);
                    }
                }
                target.SetDpi(dpi, dpi);
            }
        }
        if let Some(error) = resize_error {
            if resize_lost {
                crate::trace::line("quicksettings: render target lost on resize, rebuilding");
                self.target = None;
            }
            return Err(error);
        }
        Ok(())
    }

    unsafe fn place(&mut self) {
        let scale = self.dpi.max(96) as f32 / 96.0;
        let width = (WIDTH * scale).round() as i32;
        let height = (HEIGHT * scale).round() as i32;
        let gap = (8.0 * scale).round() as i32;

        let monitor = MonitorFromRect(&self.anchor, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !GetMonitorInfoW(monitor, &mut info).as_bool() {
            return;
        }
        let work = info.rcWork;

        let x = (self.anchor.right - width)
            .max(work.left)
            .min(work.right - width);
        let y = if self.edge == ABE_TOP {
            self.anchor.bottom + gap
        } else {
            self.anchor.top - height - gap
        };
        let y = y.max(work.top).min(work.bottom - height);

        let _ = SetWindowPos(
            self.hwnd,
            Some(HWND_TOPMOST),
            x,
            y,
            width,
            height,
            SWP_NOACTIVATE,
        );
    }

    unsafe fn paint(&mut self) {
        let mut paint = PAINTSTRUCT::default();
        let _ = BeginPaint(self.hwnd, &mut paint);
        let retry = match self.ensure_target() {
            Ok(()) => {
                self.draw();
                // `draw` drops the target when the device was lost; paint again
                // at once so the window rebuilds it instead of staying black.
                self.target.is_none()
            }
            Err(error) => crate::gfx::device_lost(error.code()),
        };
        let _ = EndPaint(self.hwnd, &paint);
        if retry {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    fn brightness_track(&self, size: D2D_SIZE_F) -> D2D_RECT_F {
        D2D_RECT_F {
            left: PADDING + 34.0,
            top: SLIDERS_TOP + 18.0,
            right: size.width - PADDING - 46.0,
            bottom: SLIDERS_TOP + 18.0 + TRACK_HEIGHT,
        }
    }

    fn volume_track(&self, size: D2D_SIZE_F) -> D2D_RECT_F {
        D2D_RECT_F {
            left: PADDING + 34.0,
            top: SLIDERS_TOP + SLIDER_ROW + 18.0,
            right: size.width - PADDING - 46.0,
            bottom: SLIDERS_TOP + SLIDER_ROW + 18.0 + TRACK_HEIGHT,
        }
    }

    fn tile_rect(&self, size: D2D_SIZE_F, slot: usize) -> D2D_RECT_F {
        let gap = TILE_GAP;
        let width =
            (size.width - PADDING * 2.0 - gap * (TILE_COLUMNS - 1) as f32) / TILE_COLUMNS as f32;
        let column = slot % TILE_COLUMNS;
        let row = slot / TILE_COLUMNS;
        let left = PADDING + column as f32 * (width + gap);
        let top = TILES_TOP + row as f32 * (TILE_HEIGHT + gap);
        D2D_RECT_F {
            left,
            top,
            right: left + width,
            bottom: top + TILE_HEIGHT,
        }
    }

    fn dot_rect(&self, size: D2D_SIZE_F, page: usize) -> D2D_RECT_F {
        let spacing = 14.0;
        let width = PAGE_COUNT as f32 * spacing;
        let left = (size.width - width) * 0.5 + page as f32 * spacing + 3.0;
        D2D_RECT_F {
            left,
            top: DOTS_TOP + 3.0,
            right: left + 8.0,
            bottom: DOTS_TOP + 11.0,
        }
    }

    fn battery_rect(&self, size: D2D_SIZE_F) -> D2D_RECT_F {
        let top = size.height - FOOTER_HEIGHT;
        D2D_RECT_F {
            left: PADDING,
            top: top + 8.0,
            right: size.width - PADDING - 44.0,
            bottom: size.height - 8.0,
        }
    }

    fn gear_rect(&self, size: D2D_SIZE_F) -> D2D_RECT_F {
        let top = size.height - FOOTER_HEIGHT;
        D2D_RECT_F {
            left: size.width - PADDING - 36.0,
            top: top + 8.0,
            right: size.width - PADDING,
            bottom: size.height - 8.0,
        }
    }

    unsafe fn draw(&mut self) {
        let Some(target) = self.target.clone() else {
            return;
        };
        target.BeginDraw();
        target.Clear(Some(&crate::theme::flyout()));
        let size = target.GetSize();

        if let Some(border) = &self.border {
            let rounded = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: 0.5,
                    top: 0.5,
                    right: size.width - 0.5,
                    bottom: size.height - 0.5,
                },
                radiusX: 10.0,
                radiusY: 10.0,
            };
            target.DrawRoundedRectangle(&rounded, border, 1.0, None);
        }

        // Windows 11 puts brightness above the volume slider.
        self.draw_slider(
            &target,
            size,
            self.brightness_track(size),
            GLYPH_BRIGHTNESS,
            self.brightness.unwrap_or(0),
            self.brightness.is_some(),
        );
        self.draw_slider(
            &target,
            size,
            self.volume_track(size),
            if self.muted_audio {
                GLYPH_MUTE
            } else {
                GLYPH_VOLUME
            },
            self.volume,
            true,
        );

        let first = self.page * TILES_PER_PAGE;
        let last = (first + TILES_PER_PAGE).min(TILES.len());
        for (slot, index) in (first..last).enumerate() {
            let (label, glyph, _) = TILES[index];
            let rect = self.tile_rect(size, slot);
            let active = index == 0 && self.muted_audio;
            let hovered = self.hovered == Some(Hit::Tile(index));
            let brush = if active {
                self.tile_on.as_ref()
            } else if hovered {
                self.accent.as_ref()
            } else {
                self.tile.as_ref()
            };
            if let Some(brush) = brush {
                let rounded = D2D1_ROUNDED_RECT {
                    rect,
                    radiusX: 8.0,
                    radiusY: 8.0,
                };
                target.FillRoundedRectangle(&rounded, brush);
            }

            let glyphs: Vec<u16> = glyph.encode_utf16().collect();
            if let Some(brush) = &self.text {
                target.DrawText(
                    &glyphs,
                    &self.glyph_format,
                    &D2D_RECT_F {
                        left: rect.left,
                        top: rect.top + 8.0,
                        right: rect.right,
                        bottom: rect.top + 32.0,
                    },
                    brush,
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }

            let label: Vec<u16> = label.encode_utf16().collect();
            if let Some(brush) = &self.text {
                target.DrawText(
                    &label,
                    &self.tile_format,
                    &D2D_RECT_F {
                        left: rect.left + 2.0,
                        top: rect.top + 34.0,
                        right: rect.right - 2.0,
                        bottom: rect.bottom - 4.0,
                    },
                    brush,
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }
        }

        self.draw_pagination(&target, size);
        self.draw_footer(&target, size);

        if crate::gfx::end_frame(&target) {
            crate::trace::line("quicksettings: display device lost, rebuilding target");
            self.target = None;
        }
    }

    /// Page dots, one per page of tiles; the active page uses the accent.
    unsafe fn draw_pagination(&self, target: &ID2D1HwndRenderTarget, size: D2D_SIZE_F) {
        if PAGE_COUNT <= 1 {
            return;
        }
        for page in 0..PAGE_COUNT {
            let brush = if page == self.page {
                self.accent.as_ref()
            } else {
                self.muted.as_ref()
            };
            let Some(brush) = brush else {
                continue;
            };
            let mut dot = D2D1_ELLIPSE::default();
            let rect = self.dot_rect(size, page);
            dot.point.x = (rect.left + rect.right) * 0.5;
            dot.point.y = (rect.top + rect.bottom) * 0.5;
            dot.radiusX = if page == self.page { 4.0 } else { 3.0 };
            dot.radiusY = dot.radiusX;
            target.FillEllipse(&dot, brush);
        }
    }

    /// Footer: battery state on the left, the gear that opens Settings on the
    /// right - the two controls Windows 11 keeps there.
    unsafe fn draw_footer(&self, target: &ID2D1HwndRenderTarget, size: D2D_SIZE_F) {
        let top = size.height - FOOTER_HEIGHT;
        let battery = crate::audio::battery_percent();
        let label = match battery {
            Some(percent) => format!("Battery {percent}%"),
            None => "Plugged in".to_string(),
        };
        let units: Vec<u16> = label.encode_utf16().collect();
        if let Some(brush) = self.muted.as_ref() {
            target.DrawText(
                &units,
                &self.value_format,
                &D2D_RECT_F {
                    left: PADDING,
                    top: top + 8.0,
                    right: size.width - PADDING - 44.0,
                    bottom: size.height - 8.0,
                },
                brush,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
        if let Some(border) = self.border.as_ref() {
            let line = D2D_RECT_F {
                left: PADDING,
                top,
                right: size.width - PADDING,
                bottom: top + 1.0,
            };
            target.FillRectangle(&line, border);
        }
        let gear = self.gear_rect(size);
        let hovered = self.hovered == Some(Hit::Gear);
        if let Some(brush) = self.muted.as_ref() {
            let glyph: Vec<u16> = GLYPH_SETTINGS.encode_utf16().collect();
            target.DrawText(
                &glyph,
                &self.glyph_format,
                &gear,
                if hovered {
                    self.text.as_ref().unwrap_or(brush)
                } else {
                    brush
                },
                D2D1_DRAW_TEXT_OPTIONS_NONE,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
        if hovered && let Some(accent) = self.accent.as_ref() {
            let rounded = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: gear.left - 4.0,
                    right: gear.right + 4.0,
                    ..gear
                },
                radiusX: 6.0,
                radiusY: 6.0,
            };
            target.FillRoundedRectangle(&rounded, accent);
        }
    }

    unsafe fn draw_slider(
        &self,
        target: &ID2D1HwndRenderTarget,
        size: D2D_SIZE_F,
        track: D2D_RECT_F,
        glyph: &str,
        value: u32,
        enabled: bool,
    ) {
        let glyphs: Vec<u16> = glyph.encode_utf16().collect();
        let icon_brush = if enabled {
            self.text.as_ref()
        } else {
            self.muted.as_ref()
        };
        if let Some(brush) = icon_brush {
            target.DrawText(
                &glyphs,
                &self.glyph_format,
                &D2D_RECT_F {
                    left: PADDING,
                    top: track.top - 14.0,
                    right: PADDING + 28.0,
                    bottom: track.top + 20.0,
                },
                brush,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }

        if let Some(track_brush) = &self.track {
            let rounded = D2D1_ROUNDED_RECT {
                rect: track,
                radiusX: TRACK_HEIGHT * 0.5,
                radiusY: TRACK_HEIGHT * 0.5,
            };
            target.FillRoundedRectangle(&rounded, track_brush);
        }

        let width = track.right - track.left;
        let filled = width * value.min(100) as f32 / 100.0;
        let active = enabled && !(value == 0 && !self.muted_audio && glyph == GLYPH_VOLUME);
        if filled > 0.5 && active {
            if let Some(brush) = &self.accent {
                let rounded = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        right: track.left + filled,
                        ..track
                    },
                    radiusX: TRACK_HEIGHT * 0.5,
                    radiusY: TRACK_HEIGHT * 0.5,
                };
                target.FillRoundedRectangle(&rounded, brush);
            }
        }

        if enabled {
            if let Some(brush) = &self.accent {
                let center_y = (track.top + track.bottom) * 0.5;
                let mut knob = D2D1_ELLIPSE::default();
                knob.point.x = track.left + filled;
                knob.point.y = center_y;
                knob.radiusX = KNOB_RADIUS;
                knob.radiusY = KNOB_RADIUS;
                target.FillEllipse(&knob, brush);
            }
        }

        let label: Vec<u16> = if enabled {
            format!("{}%", value.min(100)).encode_utf16().collect()
        } else {
            "n/a".encode_utf16().collect()
        };
        if let Some(brush) = &self.text {
            target.DrawText(
                &label,
                &self.value_format,
                &D2D_RECT_F {
                    left: size.width - PADDING - 44.0,
                    top: track.top - 16.0,
                    right: size.width - PADDING,
                    bottom: track.top + 22.0,
                },
                brush,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
    }

    fn hit_test(&self, size: D2D_SIZE_F, x: f32, y: f32) -> Option<Hit> {
        let volume = padded(self.volume_track(size));
        if contains(volume, x, y) {
            return Some(Hit::VolumeTrack);
        }
        if self.brightness.is_some() {
            let brightness = padded(self.brightness_track(size));
            if contains(brightness, x, y) {
                return Some(Hit::BrightnessTrack);
            }
        }
        let first = self.page * TILES_PER_PAGE;
        let last = (first + TILES_PER_PAGE).min(TILES.len());
        for (slot, index) in (first..last).enumerate() {
            if contains(self.tile_rect(size, slot), x, y) {
                return Some(Hit::Tile(index));
            }
        }
        for page in 0..PAGE_COUNT {
            if contains(padded(self.dot_rect(size, page)), x, y) {
                return Some(Hit::Dot(page));
            }
        }
        if contains(self.gear_rect(size), x, y) {
            return Some(Hit::Gear);
        }
        if contains(self.battery_rect(size), x, y) {
            return Some(Hit::Battery);
        }
        None
    }
}

fn padded(rect: D2D_RECT_F) -> D2D_RECT_F {
    D2D_RECT_F {
        left: rect.left - 10.0,
        top: rect.top - 14.0,
        right: rect.right + 10.0,
        bottom: rect.bottom + 14.0,
    }
}

fn contains(rect: D2D_RECT_F, x: f32, y: f32) -> bool {
    x >= rect.left && x < rect.right && y >= rect.top && y < rect.bottom
}

fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

unsafe fn hide(hwnd: HWND) {
    let _ = ReleaseCapture();
    let _ = ShowWindow(hwnd, SW_HIDE);
    if let Some(state) = state(hwnd) {
        state.dragging = None;
        state.hovered = None;
    }
    VISIBLE.store(false, Ordering::Relaxed);
    LAST_CLOSED_MS.store(now_millis(), Ordering::Relaxed);
}

pub unsafe fn toggle(anchor: RECT, edge: u32, dpi: u32) {
    let hwnd = match ensure_window() {
        Ok(hwnd) => hwnd,
        Err(error) => {
            crate::trace::line(&format!("quicksettings: create failed: {error:?}"));
            return;
        }
    };
    crate::trace::line(&format!("quicksettings: toggle hwnd={:?}", hwnd.0));

    if IsWindowVisible(hwnd).as_bool() {
        hide(hwnd);
        return;
    }
    if now_millis().saturating_sub(LAST_CLOSED_MS.load(Ordering::Relaxed)) < CLOSE_GUARD_MILLIS {
        return;
    }

    if let Some(state) = state(hwnd) {
        state.refresh_values();
        state.anchor = anchor;
        state.edge = edge;
        state.dpi = dpi;
        state.dragging = None;
        state.hovered = None;
        state.place();
    }

    let _ = ShowWindow(hwnd, SW_SHOW);
    crate::anim::fade_in(hwnd);
    SwitchToThisWindow(hwnd, true);
    let _ = SetForegroundWindow(hwnd);
    let _ = SetFocus(Some(hwnd));
    VISIBLE.store(true, Ordering::Relaxed);
    let _ = InvalidateRect(Some(hwnd), None, false);
}

unsafe fn ensure_window() -> windows::core::Result<HWND> {
    let existing = WINDOW_HWND.load(Ordering::Relaxed);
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

    let hwnd = CreateWindowExW(
        WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
        CLASS_NAME,
        WINDOW_TITLE,
        WS_POPUP,
        0,
        0,
        WIDTH as i32,
        HEIGHT as i32,
        None,
        None,
        Some(HINSTANCE(instance.0)),
        None,
    )?;

    let _ = DwmSetWindowAttribute(
        hwnd,
        DWMWA_WINDOW_CORNER_PREFERENCE,
        &DWMWCP_ROUND as *const _ as *const std::ffi::c_void,
        size_of::<i32>() as u32,
    );

    WINDOW_HWND.store(hwnd.0 as isize, Ordering::Relaxed);
    Ok(hwnd)
}

unsafe fn state(hwnd: HWND) -> Option<&'static mut QuickSettings> {
    let pointer = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut QuickSettings;
    if pointer.is_null() {
        None
    } else {
        Some(&mut *pointer)
    }
}

fn mouse_dips(hwnd: HWND, lparam: LPARAM) -> (f32, f32) {
    let packed = lparam.0 as usize;
    let x = (packed & 0xFFFF) as u16 as i16 as f32;
    let y = ((packed >> 16) & 0xFFFF) as u16 as i16 as f32;
    let scale = unsafe { GetDpiForWindow(hwnd).max(96) as f32 } / 96.0;
    (x / scale, y / scale)
}

unsafe extern "system" fn wndproc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if crate::anim::handle(hwnd, message, wparam) {
        return LRESULT(0);
    }
    match message {
        WM_CREATE => match QuickSettings::new(hwnd) {
            Ok(state_value) => {
                let pointer = Box::into_raw(Box::new(state_value));
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, pointer as isize);
                LRESULT(0)
            }
            Err(_) => LRESULT(-1),
        },
        WM_PAINT => {
            if let Some(state) = state(hwnd) {
                state.paint();
            }
            LRESULT(0)
        }
        WM_SIZE => {
            let _ = InvalidateRect(Some(hwnd), None, false);
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_ACTIVATE => {
            if (wparam.0 & 0xFFFF) as u32 == WA_INACTIVE {
                hide(hwnd);
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            if wparam.0 as u16 == VK_ESCAPE.0 {
                hide(hwnd);
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let mut invalidate = false;
            if let Some(state) = state(hwnd) {
                let (x, y) = mouse_dips(hwnd, lparam);
                if let Some(which) = state.dragging {
                    let size = state
                        .target
                        .as_ref()
                        .map(|target| target.GetSize())
                        .unwrap_or_default();
                    if which == 0 {
                        let percent = percent_at(x, state.volume_track(size));
                        crate::audio::set_volume(percent);
                        crate::trace::line(&format!("quicksettings: volume -> {percent}%"));
                        state.volume = percent;
                        state.muted_audio = crate::audio::muted();
                    } else {
                        let percent = percent_at(x, state.brightness_track(size));
                        if crate::audio::set_brightness(percent) {
                            crate::trace::line(&format!("quicksettings: brightness -> {percent}%"));
                            state.brightness = Some(percent);
                        }
                    }
                    invalidate = true;
                } else {
                    let size = state
                        .target
                        .as_ref()
                        .map(|target| target.GetSize())
                        .unwrap_or_default();
                    let hovered = state.hit_test(size, x, y);
                    if hovered != state.hovered {
                        state.hovered = hovered;
                        invalidate = true;
                    }
                }
            }
            if invalidate {
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            if let Some(state) = state(hwnd) {
                let (x, y) = mouse_dips(hwnd, lparam);
                let size = state
                    .target
                    .as_ref()
                    .map(|target| target.GetSize())
                    .unwrap_or_default();
                match state.hit_test(size, x, y) {
                    Some(Hit::VolumeTrack) => {
                        state.dragging = Some(0);
                        let percent = percent_at(x, state.volume_track(size));
                        crate::audio::set_volume(percent);
                        crate::trace::line(&format!("quicksettings: volume -> {percent}%"));
                        state.volume = percent;
                        state.muted_audio = crate::audio::muted();
                        let _ = SetCapture(hwnd);
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                    Some(Hit::BrightnessTrack) => {
                        state.dragging = Some(1);
                        let percent = percent_at(x, state.brightness_track(size));
                        if crate::audio::set_brightness(percent) {
                            state.brightness = Some(percent);
                        }
                        let _ = SetCapture(hwnd);
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                    _ => {}
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let mut launch: Option<&'static str> = None;
            if let Some(state) = state(hwnd) {
                let was_dragging = state.dragging.take();
                if was_dragging.is_some() {
                    let _ = ReleaseCapture();
                } else {
                    let (x, y) = mouse_dips(hwnd, lparam);
                    let size = state
                        .target
                        .as_ref()
                        .map(|target| target.GetSize())
                        .unwrap_or_default();
                    match state.hit_test(size, x, y) {
                        Some(Hit::Tile(index)) => {
                            if index == 0 {
                                crate::audio::toggle_mute();
                                state.muted_audio = crate::audio::muted();
                                state.volume = crate::audio::volume().unwrap_or(state.volume);
                                crate::trace::line(&format!(
                                    "quicksettings: muted={}",
                                    state.muted_audio
                                ));
                            } else {
                                launch = Some(TILES[index].2);
                            }
                        }
                        Some(Hit::Dot(page)) => {
                            state.page = page.min(PAGE_COUNT - 1);
                            crate::trace::line(&format!("quicksettings: page={}", state.page));
                        }
                        Some(Hit::Gear) => launch = Some("ms-settings:"),
                        Some(Hit::Battery) => launch = Some("ms-settings:batterysaver"),
                        _ => {}
                    }
                }
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            if let Some(uri) = launch {
                if !uri.is_empty() {
                    open_uri(uri);
                }
            }
            LRESULT(0)
        }
        WM_DPICHANGED => {
            if let Some(state) = state(hwnd) {
                state.dpi = ((wparam.0 >> 16) & 0xFFFF).max(96) as u32;
                state.place();
            }
            let _ = InvalidateRect(Some(hwnd), None, false);
            LRESULT(0)
        }
        WM_CLOSE => {
            hide(hwnd);
            LRESULT(0)
        }
        WM_DESTROY => {
            let pointer = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut QuickSettings;
            if !pointer.is_null() {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                drop(Box::from_raw(pointer));
            }
            WINDOW_HWND.store(0, Ordering::Relaxed);
            VISIBLE.store(false, Ordering::Relaxed);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, message, wparam, lparam),
    }
}

unsafe fn open_uri(uri: &str) {
    let wide: Vec<u16> = uri.encode_utf16().chain(Some(0)).collect();
    ShellExecuteW(
        None,
        w!("open"),
        PCWSTR(wide.as_ptr()),
        PCWSTR::null(),
        PCWSTR::null(),
        SW_SHOWNORMAL,
    );
}

unsafe fn format(
    factory: &IDWriteFactory,
    family: PCWSTR,
    size: f32,
) -> windows::core::Result<IDWriteTextFormat> {
    let format = factory
        .CreateTextFormat(
            family,
            None::<&IDWriteFontCollection>,
            DWRITE_FONT_WEIGHT_NORMAL,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            size,
            LOCALE,
        )
        .or_else(|_| {
            factory.CreateTextFormat(
                FONT_FALLBACK,
                None::<&IDWriteFontCollection>,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size,
                LOCALE,
            )
        })?;
    format.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
    format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
    format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
    Ok(format)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percent_maps_across_the_track() {
        let track = D2D_RECT_F {
            left: 50.0,
            top: 0.0,
            right: 250.0,
            bottom: 6.0,
        };
        assert_eq!(percent_at(50.0, track), 0);
        assert_eq!(percent_at(150.0, track), 50);
        assert_eq!(percent_at(250.0, track), 100);
        assert_eq!(percent_at(0.0, track), 0);
        assert_eq!(percent_at(400.0, track), 100);
        assert_eq!(percent_at(174.0, track), 62);
    }

    #[test]
    fn slider_hit_areas_cover_the_full_row() {
        let track = D2D_RECT_F {
            left: 50.0,
            top: 18.0,
            right: 250.0,
            bottom: 24.0,
        };
        let area = padded(track);
        assert!(contains(area, 50.0, 10.0));
        assert!(contains(area, 120.0, 30.0));
        assert!(!contains(area, 120.0, 60.0));
        assert!(!contains(area, 300.0, 20.0));
    }
}

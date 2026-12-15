#![allow(unsafe_op_in_unsafe_fn)]

//! Clock / calendar flyout anchored above the taskbar clock.
//!
//! The month grid is laid out from pure integer date math (Howard Hinnant's
//! civil-from-days algorithms), so there is no chrono dependency.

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
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{SetFocus, VK_ESCAPE, VK_LEFT, VK_RIGHT};
use windows::Win32::UI::Shell::ABE_TOP;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

const CLASS_NAME: PCWSTR = w!("RustShellCalendar");
const WINDOW_TITLE: PCWSTR = w!("RustShell Calendar");

const WIDTH: f32 = 320.0;
const PADDING: f32 = 16.0;
const TIME_HEIGHT: f32 = 42.0;
const DATE_HEIGHT: f32 = 20.0;
const GAP: f32 = 10.0;
const MONTH_ROW: f32 = 34.0;
const WEEKDAY_ROW: f32 = 22.0;
const CELL_WIDTH: f32 = (WIDTH - PADDING * 2.0) / 7.0;
const CELL_HEIGHT: f32 = 36.0;
const ROWS: usize = 6;
const GRID_TOP: f32 =
    PADDING + TIME_HEIGHT + DATE_HEIGHT + GAP + 1.0 + GAP + MONTH_ROW + WEEKDAY_ROW;
const HEIGHT: f32 = GRID_TOP + ROWS as f32 * CELL_HEIGHT + PADDING;
const TIMER_ID: usize = 1;
const CLOSE_GUARD_MILLIS: u64 = 300;

const BG: D2D1_COLOR_F = D2D1_COLOR_F {
    r: 0.106,
    g: 0.110,
    b: 0.125,
    a: 1.0,
};
const BORDER: D2D1_COLOR_F = D2D1_COLOR_F {
    r: 0.22,
    g: 0.23,
    b: 0.26,
    a: 1.0,
};
const PANEL: D2D1_COLOR_F = D2D1_COLOR_F {
    r: 0.15,
    g: 0.155,
    b: 0.17,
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
const ACCENT: D2D1_COLOR_F = D2D1_COLOR_F {
    r: 0.30,
    g: 0.76,
    b: 1.0,
    a: 1.0,
};
const ON_ACCENT: D2D1_COLOR_F = D2D1_COLOR_F {
    r: 0.05,
    g: 0.07,
    b: 0.09,
    a: 1.0,
};

const FONT_PRIMARY: PCWSTR = w!("Segoe UI Variable Text");
const FONT_FALLBACK: PCWSTR = w!("Segoe UI");
const LOCALE: PCWSTR = w!("pl-PL");

const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];
const MONTHS_GENITIVE: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];
const WEEKDAYS: [&str; 7] = [
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
    "Sunday",
];
pub const WEEKDAYS_SHORT: [&str; 7] = ["Mo", "Tu", "We", "Th", "Fr", "Sa", "Su"];

static CALENDAR_HWND: AtomicIsize = AtomicIsize::new(0);
static VISIBLE: AtomicBool = AtomicBool::new(false);
static LAST_CLOSED_MS: AtomicU64 = AtomicU64::new(0);
static CLASS_REGISTERED: AtomicBool = AtomicBool::new(false);

/// The notification panel owns the calendar now, so this flyout is only kept
/// for `--calendar-demo` style debugging.
#[allow(dead_code)]
pub fn is_open() -> bool {
    VISIBLE.load(Ordering::Relaxed)
}

/// Civil date helpers (days counted from 1970-01-01).
/// Month name for a 1-based month index.
pub fn month_name(month: u32) -> &'static str {
    MONTHS[(month.clamp(1, 12) - 1) as usize]
}

/// Month name inside a date ("11 December").
pub fn month_name_genitive(month: u32) -> &'static str {
    MONTHS_GENITIVE[(month.clamp(1, 12) - 1) as usize]
}

/// Weekday name for a date, e.g. "Friday".
pub fn weekday_name(year: i32, month: u32, day: u32) -> &'static str {
    WEEKDAYS[weekday(days_from_civil(year, month, day))]
}

/// Long date the way the Windows clock tooltip shows it:
/// "Friday, 11 December 2026".
pub fn long_date(year: i32, month: u32, day: u32) -> String {
    format!(
        "{}, {} {} {}",
        weekday_name(year, month, day),
        day,
        month_name_genitive(month),
        year
    )
}

/// Today as (year, month, day) straight from the system clock.
pub fn today() -> (i32, u32, u32) {
    let time = unsafe { GetLocalTime() };
    (time.wYear as i32, time.wMonth as u32, time.wDay as u32)
}

pub fn days_from_civil(year: i32, month: u32, day: u32) -> i64 {
    let y = if month <= 2 { year - 1 } else { year } as i64;
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let m = month as i64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + day as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

pub fn civil_from_days(days: i64) -> (i32, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    ((if month <= 2 { y + 1 } else { y }) as i32, month, day)
}

/// 0 = Monday … 6 = Sunday.
pub fn weekday(days: i64) -> usize {
    // 1970-01-01 was a Thursday, which is index 3 in a Monday-first week.
    ((days + 3).rem_euclid(7)) as usize
}

pub fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ => {
            let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
            if leap { 29 } else { 28 }
        }
    }
}

#[derive(Clone, Copy, Default)]
struct Date {
    year: i32,
    month: u32,
    day: u32,
}

impl Date {
    fn now() -> Self {
        let time = unsafe { GetLocalTime() };
        Self {
            year: time.wYear as i32,
            month: time.wMonth as u32,
            day: time.wDay as u32,
        }
    }

    fn shift_month(self, delta: i32) -> Self {
        let total = self.year * 12 + self.month as i32 - 1 + delta;
        let year = total.div_euclid(12);
        let month = total.rem_euclid(12) as u32 + 1;
        Self {
            year,
            month,
            day: self.day.min(days_in_month(year, month)),
        }
    }
}

pub struct Calendar {
    hwnd: HWND,
    d2d: ID2D1Factory,
    target: Option<ID2D1HwndRenderTarget>,
    background: Option<ID2D1SolidColorBrush>,
    border: Option<ID2D1SolidColorBrush>,
    panel: Option<ID2D1SolidColorBrush>,
    text: Option<ID2D1SolidColorBrush>,
    muted: Option<ID2D1SolidColorBrush>,
    accent: Option<ID2D1SolidColorBrush>,
    on_accent: Option<ID2D1SolidColorBrush>,
    time_format: IDWriteTextFormat,
    date_format: IDWriteTextFormat,
    month_format: IDWriteTextFormat,
    weekday_format: IDWriteTextFormat,
    day_format: IDWriteTextFormat,
    view: Date,
    today: Date,
    selected: Option<Date>,
    hovered_day: Option<u32>,
    hovered_arrow: Option<i32>,
    anchor: Option<crate::launcher::Anchor>,
}

impl Calendar {
    unsafe fn new(hwnd: HWND) -> windows::core::Result<Self> {
        let (d2d, dwrite) = crate::gfx::factories()?;
        Ok(Self {
            hwnd,
            d2d,
            target: None,
            background: None,
            border: None,
            panel: None,
            text: None,
            muted: None,
            accent: None,
            on_accent: None,
            time_format: text_format(&dwrite, 30.0, DWRITE_TEXT_ALIGNMENT_LEADING)?,
            date_format: text_format(&dwrite, 12.5, DWRITE_TEXT_ALIGNMENT_LEADING)?,
            month_format: text_format(&dwrite, 15.0, DWRITE_TEXT_ALIGNMENT_CENTER)?,
            weekday_format: text_format(&dwrite, 11.0, DWRITE_TEXT_ALIGNMENT_CENTER)?,
            day_format: text_format(&dwrite, 13.0, DWRITE_TEXT_ALIGNMENT_CENTER)?,
            view: Date::now(),
            today: Date::now(),
            selected: None,
            hovered_day: None,
            hovered_arrow: None,
            anchor: None,
        })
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
                self.background = Some(target.CreateSolidColorBrush(&BG, None)?);
                self.border = Some(target.CreateSolidColorBrush(&BORDER, None)?);
                self.panel = Some(target.CreateSolidColorBrush(&PANEL, None)?);
                self.text = Some(target.CreateSolidColorBrush(&TEXT, None)?);
                self.muted = Some(target.CreateSolidColorBrush(&MUTED, None)?);
                self.accent = Some(target.CreateSolidColorBrush(&ACCENT, None)?);
                self.on_accent = Some(target.CreateSolidColorBrush(&ON_ACCENT, None)?);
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
                crate::trace::line("calendar: render target lost on resize, rebuilding");
                self.target = None;
            }
            return Err(error);
        }
        Ok(())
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

    unsafe fn draw(&mut self) {
        let Some(target) = self.target.clone() else {
            return;
        };
        target.BeginDraw();
        target.Clear(Some(&BG));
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

        let time = unsafe { GetLocalTime() };
        let clock: Vec<u16> = format!("{:02}:{:02}", time.wHour, time.wMinute)
            .encode_utf16()
            .collect();
        if let Some(text) = &self.text {
            target.DrawText(
                &clock,
                &self.time_format,
                &D2D_RECT_F {
                    left: PADDING,
                    top: PADDING - 4.0,
                    right: size.width - PADDING,
                    bottom: PADDING - 4.0 + TIME_HEIGHT,
                },
                text,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }

        let weekday_index = weekday(days_from_civil(
            self.today.year,
            self.today.month,
            self.today.day,
        ));
        let date_label: Vec<u16> = format!(
            "{}, {} {} {}",
            WEEKDAYS[weekday_index],
            self.today.day,
            MONTHS_GENITIVE[self.today.month as usize - 1],
            self.today.year
        )
        .encode_utf16()
        .collect();
        if let Some(muted) = &self.muted {
            target.DrawText(
                &date_label,
                &self.date_format,
                &D2D_RECT_F {
                    left: PADDING,
                    top: PADDING + TIME_HEIGHT - 6.0,
                    right: size.width - PADDING,
                    bottom: PADDING + TIME_HEIGHT - 6.0 + DATE_HEIGHT,
                },
                muted,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
                DWRITE_MEASURING_MODE_NATURAL,
            );

            let separator_y = PADDING + TIME_HEIGHT + DATE_HEIGHT + GAP;
            if let Some(border) = &self.border {
                let line = D2D_RECT_F {
                    left: PADDING,
                    top: separator_y,
                    right: size.width - PADDING,
                    bottom: separator_y + 1.0,
                };
                target.FillRectangle(&line, border);
            }
        }

        let month_label: Vec<u16> = format!(
            "{} {}",
            MONTHS[self.view.month as usize - 1],
            self.view.year
        )
        .encode_utf16()
        .collect();
        if let Some(text) = &self.text {
            target.DrawText(
                &month_label,
                &self.month_format,
                &month_row_rect(),
                text,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }

        self.draw_arrow(&target, prev_rect(), -1);
        self.draw_arrow(&target, next_rect(), 1);

        for (index, label) in WEEKDAYS_SHORT.iter().enumerate() {
            let glyphs: Vec<u16> = label.encode_utf16().collect();
            let brush = self.muted.as_ref();
            if let Some(brush) = brush {
                target.DrawText(
                    &glyphs,
                    &self.weekday_format,
                    &D2D_RECT_F {
                        left: PADDING + index as f32 * CELL_WIDTH,
                        top: GRID_TOP - WEEKDAY_ROW,
                        right: PADDING + (index + 1) as f32 * CELL_WIDTH,
                        bottom: GRID_TOP,
                    },
                    brush,
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }
        }

        let first = days_from_civil(self.view.year, self.view.month, 1);
        let offset = weekday(first) as u32;
        let total = days_in_month(self.view.year, self.view.month);
        let is_current_month =
            self.view.year == self.today.year && self.view.month == self.today.month;

        for slot in 0..ROWS as u32 * 7 {
            let day = slot as i32 - offset as i32 + 1;
            if day < 1 || day as u32 > total {
                continue;
            }
            let day = day as u32;
            let rect = cell_rect(slot as usize / 7, slot as usize % 7);
            let is_today = is_current_month && day == self.today.day;
            let is_selected = matches!(
                self.selected,
                Some(selected)
                    if selected.year == self.view.year
                        && selected.month == self.view.month
                        && selected.day == day
            );
            let hovered = self.hovered_day == Some(day);

            let center_x = (rect.left + rect.right) * 0.5;
            let center_y = (rect.top + rect.bottom) * 0.5;

            if hovered && !is_today {
                if let Some(panel) = &self.panel {
                    let rounded = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: rect.left + 3.0,
                            top: rect.top + 2.0,
                            right: rect.right - 3.0,
                            bottom: rect.bottom - 2.0,
                        },
                        radiusX: 6.0,
                        radiusY: 6.0,
                    };
                    target.FillRoundedRectangle(&rounded, panel);
                }
            }

            if is_today {
                if let Some(accent) = &self.accent {
                    let mut circle = D2D1_ELLIPSE::default();
                    circle.point.x = center_x;
                    circle.point.y = center_y;
                    circle.radiusX = 14.0;
                    circle.radiusY = 14.0;
                    target.FillEllipse(&circle, accent);
                }
            } else if is_selected {
                if let Some(accent) = &self.accent {
                    let mut circle = D2D1_ELLIPSE::default();
                    circle.point.x = center_x;
                    circle.point.y = center_y;
                    circle.radiusX = 14.0;
                    circle.radiusY = 14.0;
                    target.DrawEllipse(&circle, accent, 1.5, None);
                }
            }

            let glyphs: Vec<u16> = day.to_string().encode_utf16().collect();
            let brush = if is_today {
                self.on_accent.as_ref()
            } else if is_selected {
                self.accent.as_ref()
            } else {
                self.text.as_ref()
            };
            if let Some(brush) = brush {
                target.DrawText(
                    &glyphs,
                    &self.day_format,
                    &rect,
                    brush,
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }
        }

        if crate::gfx::end_frame(&target) {
            crate::trace::line("calendar: display device lost, rebuilding target");
            self.target = None;
        }
    }

    unsafe fn draw_arrow(&self, target: &ID2D1HwndRenderTarget, rect: D2D_RECT_F, direction: i32) {
        let highlighted = self.hovered_arrow == Some(direction);
        if highlighted {
            if let Some(panel) = &self.panel {
                let rounded = D2D1_ROUNDED_RECT {
                    rect,
                    radiusX: 6.0,
                    radiusY: 6.0,
                };
                target.FillRoundedRectangle(&rounded, panel);
            }
        }
        let Some(brush) = self.text.as_ref() else {
            return;
        };
        let glyph: Vec<u16> = if direction < 0 {
            "\u{2039}".encode_utf16().collect()
        } else {
            "\u{203A}".encode_utf16().collect()
        };
        target.DrawText(
            &glyph,
            &self.month_format,
            &rect,
            brush,
            D2D1_DRAW_TEXT_OPTIONS_NONE,
            DWRITE_MEASURING_MODE_NATURAL,
        );
    }

    fn mouse_dips(&self, lparam: LPARAM) -> (f32, f32) {
        let packed = lparam.0 as usize;
        let x = (packed & 0xFFFF) as u16 as i16 as f32;
        let y = ((packed >> 16) & 0xFFFF) as u16 as i16 as f32;
        let scale = unsafe { GetDpiForWindow(self.hwnd).max(96) as f32 } / 96.0;
        (x / scale, y / scale)
    }

    fn day_at(&self, x: f32, y: f32) -> Option<u32> {
        if y < GRID_TOP {
            return None;
        }
        let row = ((y - GRID_TOP) / CELL_HEIGHT) as usize;
        let column = ((x - PADDING) / CELL_WIDTH) as usize;
        if row >= ROWS || x < PADDING || column >= 7 {
            return None;
        }
        let first = days_from_civil(self.view.year, self.view.month, 1);
        let offset = weekday(first) as i32;
        let day = (row * 7 + column) as i32 - offset + 1;
        let total = days_in_month(self.view.year, self.view.month) as i32;
        (day >= 1 && day <= total).then_some(day as u32)
    }

    fn shift_view(&mut self, delta: i32) {
        self.view = self.view.shift_month(delta);
        self.selected = None;
        self.hovered_day = None;
    }
}

fn month_row_rect() -> D2D_RECT_F {
    D2D_RECT_F {
        left: PADDING + 34.0,
        top: PADDING + TIME_HEIGHT + DATE_HEIGHT + GAP + 1.0 + GAP,
        right: WIDTH - PADDING - 34.0,
        bottom: PADDING + TIME_HEIGHT + DATE_HEIGHT + GAP + 1.0 + GAP + MONTH_ROW,
    }
}

fn prev_rect() -> D2D_RECT_F {
    let row = month_row_rect();
    D2D_RECT_F {
        left: PADDING,
        top: row.top,
        right: PADDING + 30.0,
        bottom: row.bottom,
    }
}

fn next_rect() -> D2D_RECT_F {
    let row = month_row_rect();
    D2D_RECT_F {
        left: WIDTH - PADDING - 30.0,
        top: row.top,
        right: WIDTH - PADDING,
        bottom: row.bottom,
    }
}

fn cell_rect(row: usize, column: usize) -> D2D_RECT_F {
    D2D_RECT_F {
        left: PADDING + column as f32 * CELL_WIDTH,
        top: GRID_TOP + row as f32 * CELL_HEIGHT,
        right: PADDING + (column + 1) as f32 * CELL_WIDTH,
        bottom: GRID_TOP + (row + 1) as f32 * CELL_HEIGHT,
    }
}

fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

unsafe fn hide(hwnd: HWND) {
    let _ = ShowWindow(hwnd, SW_HIDE);
    VISIBLE.store(false, Ordering::Relaxed);
    LAST_CLOSED_MS.store(now_millis(), Ordering::Relaxed);
}

/// Toggles the flyout anchored to the taskbar clock.
#[allow(dead_code)]
pub unsafe fn toggle(anchor: crate::launcher::Anchor) {
    let hwnd = match ensure_window() {
        Ok(hwnd) => hwnd,
        Err(error) => {
            crate::trace::line(&format!("calendar: ensure_window failed: {error:?}"));
            return;
        }
    };
    crate::trace::line(&format!("calendar: toggle hwnd={:?}", hwnd.0));

    if IsWindowVisible(hwnd).as_bool() {
        hide(hwnd);
        return;
    }

    let now = now_millis();
    if now.saturating_sub(LAST_CLOSED_MS.load(Ordering::Relaxed)) < CLOSE_GUARD_MILLIS {
        crate::trace::line("calendar: closed guard");
        return;
    }

    if let Some(calendar) = state(hwnd) {
        calendar.today = Date::now();
        calendar.view = calendar.today;
        calendar.selected = None;
        calendar.hovered_day = None;
        calendar.hovered_arrow = None;
        // Set before positioning: moving to another monitor's DPI fires
        // WM_DPICHANGED synchronously, and that handler re-places the flyout
        // from `calendar.anchor`.
        calendar.anchor = Some(anchor);
        position(hwnd, anchor);
    }

    let _ = ShowWindow(hwnd, SW_SHOW);
    crate::anim::fade_in(hwnd);
    SwitchToThisWindow(hwnd, true);
    let _ = SetForegroundWindow(hwnd);
    let _ = SetFocus(Some(hwnd));
    VISIBLE.store(true, Ordering::Relaxed);
    let _ = InvalidateRect(Some(hwnd), None, false);
    crate::trace::line(&format!(
        "calendar: shown visible={}",
        IsWindowVisible(hwnd).as_bool()
    ));
}

unsafe fn position(hwnd: HWND, anchor: crate::launcher::Anchor) {
    let scale = anchor.dpi.max(96) as f32 / 96.0;
    let width = (WIDTH * scale).round() as i32;
    let height = (HEIGHT * scale).round() as i32;
    let gap = (8.0 * scale).round() as i32;

    let monitor = MonitorFromRect(&anchor.bar, MONITOR_DEFAULTTONEAREST);
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if !GetMonitorInfoW(monitor, &mut info).as_bool() {
        return;
    }
    let work = info.rcWork;

    let x = (anchor.bar.right - width - gap)
        .max(work.left)
        .min(work.right - width);
    let y = if anchor.edge == ABE_TOP {
        anchor.bar.bottom + gap
    } else {
        anchor.bar.top - height - gap
    };
    let y = y.max(work.top).min(work.bottom - height);

    let _ = SetWindowPos(
        hwnd,
        Some(HWND_TOPMOST),
        x,
        y,
        width,
        height,
        SWP_NOACTIVATE,
    );
}

unsafe fn ensure_window() -> windows::core::Result<HWND> {
    let existing = CALENDAR_HWND.load(Ordering::Relaxed);
    if existing != 0 {
        return Ok(HWND(existing as *mut _));
    }

    let instance = GetModuleHandleW(None)?;
    if !CLASS_REGISTERED.swap(true, Ordering::Relaxed) {
        let window_class = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: HINSTANCE(instance.0),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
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
    let _ = SetTimer(Some(hwnd), TIMER_ID, 1000, None);

    CALENDAR_HWND.store(hwnd.0 as isize, Ordering::Relaxed);
    Ok(hwnd)
}

unsafe fn state(hwnd: HWND) -> Option<&'static mut Calendar> {
    let pointer = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Calendar;
    if pointer.is_null() {
        None
    } else {
        Some(&mut *pointer)
    }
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
        WM_CREATE => match Calendar::new(hwnd) {
            Ok(calendar) => {
                let pointer = Box::into_raw(Box::new(calendar));
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, pointer as isize);
                LRESULT(0)
            }
            Err(_) => LRESULT(-1),
        },
        WM_PAINT => {
            if let Some(calendar) = state(hwnd) {
                calendar.paint();
            }
            LRESULT(0)
        }
        WM_TIMER => {
            if wparam.0 == TIMER_ID && IsWindowVisible(hwnd).as_bool() {
                if let Some(calendar) = state(hwnd) {
                    calendar.today = Date::now();
                }
                let _ = InvalidateRect(Some(hwnd), None, false);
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
        WM_DPICHANGED => {
            if let Some(calendar) = state(hwnd) {
                if let Some(mut anchor) = calendar.anchor {
                    anchor.dpi = ((wparam.0 >> 16) & 0xFFFF) as u32;
                    calendar.anchor = Some(anchor);
                    position(hwnd, anchor);
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            hide(hwnd);
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let key = wparam.0 as u16;
            if let Some(calendar) = state(hwnd) {
                if key == VK_ESCAPE.0 {
                    hide(hwnd);
                } else if key == VK_LEFT.0 {
                    calendar.shift_view(-1);
                    let _ = InvalidateRect(Some(hwnd), None, false);
                } else if key == VK_RIGHT.0 {
                    calendar.shift_view(1);
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            if let Some(calendar) = state(hwnd) {
                let (x, y) = calendar.mouse_dips(lparam);
                let day = calendar.day_at(x, y);
                let arrow = if contains(prev_rect(), x, y) {
                    Some(-1)
                } else if contains(next_rect(), x, y) {
                    Some(1)
                } else {
                    None
                };
                if day != calendar.hovered_day || arrow != calendar.hovered_arrow {
                    calendar.hovered_day = day;
                    calendar.hovered_arrow = arrow;
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            crate::trace::line(&format!("calendar LBUTTONUP {:?}", lparam.0));
            if let Some(calendar) = state(hwnd) {
                let (x, y) = calendar.mouse_dips(lparam);
                if contains(prev_rect(), x, y) {
                    calendar.shift_view(-1);
                } else if contains(next_rect(), x, y) {
                    calendar.shift_view(1);
                } else if let Some(day) = calendar.day_at(x, y) {
                    calendar.selected = Some(Date {
                        year: calendar.view.year,
                        month: calendar.view.month,
                        day,
                    });
                }
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam.0 >> 16) & 0xFFFF) as u16 as i16;
            if let Some(calendar) = state(hwnd) {
                calendar.shift_view(if delta > 0 { -1 } else { 1 });
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            let pointer = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Calendar;
            if !pointer.is_null() {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                drop(Box::from_raw(pointer));
            }
            let _ = KillTimer(Some(hwnd), TIMER_ID);
            CALENDAR_HWND.store(0, Ordering::Relaxed);
            VISIBLE.store(false, Ordering::Relaxed);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, message, wparam, lparam),
    }
}

fn contains(rect: D2D_RECT_F, x: f32, y: f32) -> bool {
    x >= rect.left && x < rect.right && y >= rect.top && y < rect.bottom
}

unsafe fn text_format(
    factory: &IDWriteFactory,
    size: f32,
    alignment: DWRITE_TEXT_ALIGNMENT,
) -> windows::core::Result<IDWriteTextFormat> {
    let format = factory
        .CreateTextFormat(
            FONT_PRIMARY,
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
    format.SetTextAlignment(alignment)?;
    format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
    format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
    Ok(format)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrips_civil_days() {
        for (year, month, day) in [(1970, 1, 1), (2000, 2, 29), (2026, 12, 8), (1999, 12, 31)] {
            let days = days_from_civil(year, month, day);
            assert_eq!(civil_from_days(days), (year, month, day));
        }
    }

    #[test]
    fn matches_known_weekdays() {
        // 8 grudnia 2026 to wtorek, 1 stycznia 1970 czwartek.
        assert_eq!(weekday(days_from_civil(2026, 12, 8)), 1);
        assert_eq!(weekday(days_from_civil(1970, 1, 1)), 3);
        assert_eq!(weekday(days_from_civil(2024, 2, 29)), 3);
    }

    #[test]
    fn month_lengths_and_leap_years() {
        assert_eq!(days_in_month(2026, 12), 31);
        assert_eq!(days_in_month(2026, 2), 28);
        assert_eq!(days_in_month(2028, 2), 29);
        assert_eq!(days_in_month(1900, 2), 28);
        assert_eq!(days_in_month(2000, 2), 29);
    }

    #[test]
    fn month_shift_wraps_years() {
        let date = Date {
            year: 2026,
            month: 12,
            day: 31,
        };
        let next = date.shift_month(1);
        assert_eq!((next.year, next.month), (2027, 1));
        let previous = date.shift_month(-12);
        assert_eq!((previous.year, previous.month), (2025, 12));
        let clamped = Date {
            year: 2026,
            month: 1,
            day: 31,
        }
        .shift_month(1);
        assert_eq!(clamped.day, 28);
    }

    #[test]
    fn grid_offset_points_at_first_weekday() {
        let first = days_from_civil(2026, 12, 1);
        // 1 grudnia 2026 to wtorek, czyli druga kolumna siatki (indeks 1).
        assert_eq!(weekday(first), 1);
        let cell = cell_rect(0, 1);
        assert!((cell.left + 10.0 - (PADDING + CELL_WIDTH + 10.0)).abs() < 0.01);
    }
}

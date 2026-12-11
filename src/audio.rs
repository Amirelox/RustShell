#![allow(unsafe_op_in_unsafe_fn)]

//! Default render endpoint volume and monitor brightness control.
//!
//! Both are thin wrappers: percentage conversions are pure functions so the
//! rounding and clamping rules can be tested without any hardware.

use std::cell::RefCell;

use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{IMMDeviceEnumerator, MMDeviceEnumerator, eConsole, eRender};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance};

thread_local! {
    static ENDPOINT: RefCell<Option<IAudioEndpointVolume>> = const { RefCell::new(None) };
}

pub fn percent_from_scalar(scalar: f32) -> u32 {
    (scalar.clamp(0.0, 1.0) * 100.0).round() as u32
}

pub fn scalar_from_percent(percent: u32) -> f32 {
    percent.min(100) as f32 / 100.0
}

fn endpoint() -> Option<IAudioEndpointVolume> {
    ENDPOINT.with(|slot| {
        if let Some(endpoint) = slot.borrow().as_ref() {
            return Some(endpoint.clone());
        }

        unsafe {
            let enumerator: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
            let device = enumerator.GetDefaultAudioEndpoint(eRender, eConsole).ok()?;
            let endpoint: IAudioEndpointVolume = device.Activate(CLSCTX_ALL, None).ok()?;
            *slot.borrow_mut() = Some(endpoint.clone());
            Some(endpoint)
        }
    })
}

/// Drops the cached endpoint so the next call picks up a device change.
#[allow(dead_code)]
pub fn invalidate() {
    ENDPOINT.with(|slot| *slot.borrow_mut() = None);
}

pub fn volume() -> Option<u32> {
    let endpoint = endpoint()?;
    unsafe { endpoint.GetMasterVolumeLevelScalar().ok() }.map(percent_from_scalar)
}

pub fn muted() -> bool {
    let Some(endpoint) = endpoint() else {
        return false;
    };
    unsafe { endpoint.GetMute().ok() }
        .map(|value| value.as_bool())
        .unwrap_or(false)
}

pub fn set_volume(percent: u32) {
    if let Some(endpoint) = endpoint() {
        unsafe {
            let _ =
                endpoint.SetMasterVolumeLevelScalar(scalar_from_percent(percent), std::ptr::null());
            if percent > 0
                && endpoint
                    .GetMute()
                    .map(|value| value.as_bool())
                    .unwrap_or(false)
            {
                let _ = endpoint.SetMute(false, std::ptr::null());
            }
        }
    }
}

/// True when the machine has a battery; Windows hides the tray battery icon
/// on desktops.
pub fn has_battery() -> bool {
    use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
    let mut status = SYSTEM_POWER_STATUS::default();
    unsafe { GetSystemPowerStatus(&mut status).is_ok() && status.BatteryFlag != 128 }
}

/// Battery level in percent, when the platform reports one.
#[allow(dead_code)]
pub fn battery_percent() -> Option<u32> {
    use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
    let mut status = SYSTEM_POWER_STATUS::default();
    if unsafe { GetSystemPowerStatus(&mut status) }.is_err() {
        return None;
    }
    (status.BatteryLifePercent <= 100).then_some(status.BatteryLifePercent as u32)
}

pub fn toggle_mute() {
    if let Some(endpoint) = endpoint() {
        unsafe {
            let muted = endpoint
                .GetMute()
                .map(|value| value.as_bool())
                .unwrap_or(false);
            let _ = endpoint.SetMute(!muted, std::ptr::null());
        }
    }
}

/// Changes the volume by `delta` percentage points and returns the new level.
pub fn step(delta: i32) -> u32 {
    let current = volume().unwrap_or(50) as i32;
    let next = (current + delta).clamp(0, 100) as u32;
    set_volume(next);
    next
}

/// Brightness straight from the first physical monitor of the primary display.
pub fn brightness() -> Option<u32> {
    unsafe {
        let monitor = windows::Win32::Graphics::Gdi::MonitorFromPoint(
            windows::Win32::Foundation::POINT { x: 0, y: 0 },
            windows::Win32::Graphics::Gdi::MONITOR_DEFAULTTOPRIMARY,
        );
        let mut count = 0u32;
        windows::Win32::Devices::Display::GetNumberOfPhysicalMonitorsFromHMONITOR(
            monitor, &mut count,
        )
        .ok()?;
        if count == 0 {
            return None;
        }
        let mut monitors =
            vec![windows::Win32::Devices::Display::PHYSICAL_MONITOR::default(); count as usize];
        windows::Win32::Devices::Display::GetPhysicalMonitorsFromHMONITOR(monitor, &mut monitors)
            .ok()?;

        let mut minimum = 0u32;
        let mut current = 0u32;
        let mut maximum = 0u32;
        let result = windows::Win32::Devices::Display::GetMonitorBrightness(
            monitors[0].hPhysicalMonitor,
            &mut minimum,
            &mut current,
            &mut maximum,
        );
        let _ = windows::Win32::Devices::Display::DestroyPhysicalMonitors(&monitors);
        if result == 0 || maximum <= minimum {
            return None;
        }
        Some(((current - minimum) as f32 / (maximum - minimum) as f32 * 100.0).round() as u32)
    }
}

/// Sets brightness on every physical monitor of the primary display.
pub unsafe fn set_brightness(percent: u32) -> bool {
    let monitor = windows::Win32::Graphics::Gdi::MonitorFromPoint(
        windows::Win32::Foundation::POINT { x: 0, y: 0 },
        windows::Win32::Graphics::Gdi::MONITOR_DEFAULTTOPRIMARY,
    );
    let mut count = 0u32;
    if windows::Win32::Devices::Display::GetNumberOfPhysicalMonitorsFromHMONITOR(
        monitor, &mut count,
    )
    .is_err()
        || count == 0
    {
        return false;
    }
    let mut monitors =
        vec![windows::Win32::Devices::Display::PHYSICAL_MONITOR::default(); count as usize];
    if windows::Win32::Devices::Display::GetPhysicalMonitorsFromHMONITOR(monitor, &mut monitors)
        .is_err()
    {
        return false;
    }

    let mut applied = false;
    for physical in &monitors {
        let mut minimum = 0u32;
        let mut current = 0u32;
        let mut maximum = 0u32;
        if windows::Win32::Devices::Display::GetMonitorBrightness(
            physical.hPhysicalMonitor,
            &mut minimum,
            &mut current,
            &mut maximum,
        ) == 0
            || maximum <= minimum
        {
            continue;
        }
        let target =
            minimum as f32 + (maximum - minimum) as f32 * (percent.min(100) as f32 / 100.0);
        if windows::Win32::Devices::Display::SetMonitorBrightness(
            physical.hPhysicalMonitor,
            target.round() as u32,
        ) != 0
        {
            applied = true;
        }
    }

    let _ = windows::Win32::Devices::Display::DestroyPhysicalMonitors(&monitors);
    applied
}

pub unsafe fn step_brightness(delta: i32) -> Option<u32> {
    let current = brightness().unwrap_or(50) as i32;
    let next = (current + delta).clamp(0, 100) as u32;
    set_brightness(next).then_some(next)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mute_toggle_flips_the_endpoint() {
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(
                None,
                windows::Win32::System::Com::COINIT_APARTMENTTHREADED,
            );
            let Some(original) = crate::audio::volume().map(|volume| {
                let muted = crate::audio::muted();
                (volume, muted)
            }) else {
                eprintln!("brak urzadzenia audio - pomijam test");
                return;
            };

            crate::audio::toggle_mute();
            let after = crate::audio::muted();
            assert_ne!(after, original.1, "SetMute nie zmienil stanu wyciszenia");

            crate::audio::toggle_mute();
            assert_eq!(
                crate::audio::muted(),
                original.1,
                "stan nie wrocil do poczatkowego"
            );
        }
    }

    #[test]
    fn converts_scalar_percentages() {
        assert_eq!(percent_from_scalar(0.0), 0);
        assert_eq!(percent_from_scalar(0.5), 50);
        assert_eq!(percent_from_scalar(0.334), 33);
        assert_eq!(percent_from_scalar(0.336), 34);
        assert_eq!(percent_from_scalar(1.0), 100);
        assert_eq!(percent_from_scalar(-1.0), 0);
        assert_eq!(percent_from_scalar(5.0), 100);
    }

    #[test]
    fn converts_percent_scalars() {
        assert!((scalar_from_percent(0) - 0.0).abs() < f32::EPSILON);
        assert!((scalar_from_percent(50) - 0.5).abs() < f32::EPSILON);
        assert!((scalar_from_percent(150) - 1.0).abs() < f32::EPSILON);
    }
}

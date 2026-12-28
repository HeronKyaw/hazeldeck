use std::collections::HashMap;
use std::mem::size_of;
use std::time::{Duration, Instant};

use thiserror::Error;
use windows::Win32::Devices::Display::{
    DISPLAY_BRIGHTNESS, IOCTL_VIDEO_QUERY_DISPLAY_BRIGHTNESS, IOCTL_VIDEO_SET_DISPLAY_BRIGHTNESS,
};
use windows::Win32::Foundation::{CloseHandle, GENERIC_READ, GENERIC_WRITE, HANDLE};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows::Win32::System::IO::DeviceIoControl;
use windows::core::w;

use crate::config::{BrightnessBackend, Config};
use crate::ipc::BrightnessSource;
use crate::platform::monitors::MonitorInfo;

use super::ddc::{DdcError, GuardedDdcController, Win32DdcBackend};

#[derive(Debug, Error)]
pub enum BrightnessError {
    #[error("brightness control disabled for monitor {0}")]
    Disabled(String),
    #[error("internal panel brightness unavailable: {0}")]
    InternalUnavailable(String),
    #[error(transparent)]
    Ddc(#[from] DdcError),
}

impl BrightnessError {
    pub fn source_kind(&self) -> BrightnessSource {
        match self {
            BrightnessError::Ddc(_) => BrightnessSource::DdcCi,
            _ => BrightnessSource::Internal,
        }
    }
}

const BRIGHTNESS_CACHE_TTL: Duration = Duration::from_secs(5);

pub struct BrightnessRouter {
    ddc: GuardedDdcController<Win32DdcBackend>,
    cached_levels: HashMap<String, (u8, Instant)>,
}

impl BrightnessRouter {
    pub fn new(config: &Config) -> Self {
        Self {
            ddc: GuardedDdcController::new(
                Win32DdcBackend,
                config.media_hw.ddc_timeout_ms,
                config.media_hw.ddc_max_consecutive_failures,
            ),
            cached_levels: HashMap::new(),
        }
    }

    pub fn reset_on_topology_change(&mut self, config: &Config) {
        self.ddc.update_limits(
            config.media_hw.ddc_timeout_ms,
            config.media_hw.ddc_max_consecutive_failures,
        );
        self.ddc.reset_circuit_breakers();
        self.cached_levels.clear();
    }

    pub fn set_brightness(
        &mut self,
        mon: &MonitorInfo,
        level: u8,
        config: &Config,
    ) -> Result<(u8, BrightnessSource), BrightnessError> {
        let clamped = level.min(100);
        let ov = config.monitors.find_override(&mon.id, &mon.gdi_name);
        let backend_pref = ov
            .map(|o| o.brightness_backend)
            .unwrap_or(BrightnessBackend::Auto);
        let (ddc_min, ddc_max) = ov
            .map(|o| (o.ddc_min_brightness, o.ddc_max_brightness))
            .unwrap_or((0, 100));

        match backend_pref {
            BrightnessBackend::Disabled => Err(BrightnessError::Disabled(mon.id.clone())),
            BrightnessBackend::Wmi => {
                set_internal_lcd_brightness(clamped)?;
                self.cached_levels.insert(mon.id.clone(), (clamped, Instant::now()));
                Ok((clamped, BrightnessSource::Internal))
            }
            BrightnessBackend::DdcCi => {
                let opted_out = config.is_ddc_opted_out(&mon.id, &mon.gdi_name);
                let hw_level = map_brightness_to_ddc_range(clamped, ddc_min, ddc_max);
                self.ddc
                    .set_brightness(&mon.id, mon.hmonitor, hw_level, opted_out)?;
                self.cached_levels.insert(mon.id.clone(), (clamped, Instant::now()));
                Ok((clamped, BrightnessSource::DdcCi))
            }
            BrightnessBackend::Auto => {
                // On primary laptop panels, try fast internal LCD ioctl first; fall back to guarded DDC-CI.
                if mon.is_primary && set_internal_lcd_brightness(clamped).is_ok() {
                    self.cached_levels.insert(mon.id.clone(), (clamped, Instant::now()));
                    return Ok((clamped, BrightnessSource::Internal));
                }
                let opted_out = config.is_ddc_opted_out(&mon.id, &mon.gdi_name);
                let hw_level = map_brightness_to_ddc_range(clamped, ddc_min, ddc_max);
                self.ddc
                    .set_brightness(&mon.id, mon.hmonitor, hw_level, opted_out)?;
                self.cached_levels.insert(mon.id.clone(), (clamped, Instant::now()));
                Ok((clamped, BrightnessSource::DdcCi))
            }
        }
    }

    pub fn adjust_brightness(
        &mut self,
        mon: &MonitorInfo,
        delta: i8,
        config: &Config,
    ) -> Result<(u8, BrightnessSource), BrightnessError> {
        let cached = self
            .cached_levels
            .get(&mon.id)
            .and_then(|&(val, ts)| (ts.elapsed() < BRIGHTNESS_CACHE_TTL).then_some(val));

        let current = if let Some(v) = cached {
            Some(v)
        } else if mon.is_primary {
            get_internal_lcd_brightness().ok()
        } else {
            None
        };

        let cur = match current {
            Some(v) => v,
            None => {
                let opted_out = config.is_ddc_opted_out(&mon.id, &mon.gdi_name);
                let raw = self.ddc.get_brightness(&mon.id, mon.hmonitor, opted_out)?;
                self.cached_levels.insert(mon.id.clone(), (raw, Instant::now()));
                raw
            }
        };

        let next = (cur as i16 + delta as i16).clamp(0, 100) as u8;
        self.set_brightness(mon, next, config)
    }
}

/// Maps logical 0..=100% brightness into a monitor's configured `[min, max]` DDC hardware range.
pub fn map_brightness_to_ddc_range(percent: u8, min_hw: u8, max_hw: u8) -> u8 {
    let min = min_hw.min(100);
    let max = max_hw.clamp(min, 100);
    let span = (max - min) as f32;
    let mapped = (min as f32) + (percent.min(100) as f32 / 100.0) * span;
    mapped.round().clamp(min as f32, max as f32) as u8
}

fn open_lcd_device() -> Result<HANDLE, BrightnessError> {
    unsafe {
        CreateFileW(
            w!("\\\\.\\LCD"),
            GENERIC_READ.0 | GENERIC_WRITE.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            FILE_FLAGS_AND_ATTRIBUTES(0),
            None,
        )
        .map_err(|e| BrightnessError::InternalUnavailable(e.to_string()))
    }
}

pub fn get_internal_lcd_brightness() -> Result<u8, BrightnessError> {
    let handle = open_lcd_device()?;
    let mut db = DISPLAY_BRIGHTNESS::default();
    let mut bytes_returned: u32 = 0;
    let res = unsafe {
        DeviceIoControl(
            handle,
            IOCTL_VIDEO_QUERY_DISPLAY_BRIGHTNESS,
            None,
            0,
            Some(&mut db as *mut DISPLAY_BRIGHTNESS as *mut _),
            size_of::<DISPLAY_BRIGHTNESS>() as u32,
            Some(&mut bytes_returned),
            None,
        )
    };
    unsafe {
        let _ = CloseHandle(handle);
    }
    res.map_err(|e| BrightnessError::InternalUnavailable(e.to_string()))?;
    let val = if db.ucDisplayPolicy == 1 {
        db.ucACBrightness
    } else {
        db.ucDCBrightness
    };
    Ok(val.min(100))
}

pub fn set_internal_lcd_brightness(level: u8) -> Result<(), BrightnessError> {
    let handle = open_lcd_device()?;
    let clamped = level.min(100);
    let db = DISPLAY_BRIGHTNESS {
        ucDisplayPolicy: 3, // apply to both AC and DC
        ucACBrightness: clamped,
        ucDCBrightness: clamped,
    };
    let mut bytes_returned: u32 = 0;
    let res = unsafe {
        DeviceIoControl(
            handle,
            IOCTL_VIDEO_SET_DISPLAY_BRIGHTNESS,
            Some(&db as *const DISPLAY_BRIGHTNESS as *const _),
            size_of::<DISPLAY_BRIGHTNESS>() as u32,
            None,
            0,
            Some(&mut bytes_returned),
            None,
        )
    };
    unsafe {
        let _ = CloseHandle(handle);
    }
    res.map_err(|e| BrightnessError::InternalUnavailable(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ddc_range_mapping_clamps_and_scales_cleanly() {
        assert_eq!(map_brightness_to_ddc_range(0, 0, 100), 0);
        assert_eq!(map_brightness_to_ddc_range(100, 0, 100), 100);
        assert_eq!(map_brightness_to_ddc_range(0, 20, 80), 20);
        assert_eq!(map_brightness_to_ddc_range(50, 20, 80), 50);
        assert_eq!(map_brightness_to_ddc_range(100, 20, 80), 80);
    }
}

use std::mem::size_of;

use windows::Win32::Foundation::{BOOL, LPARAM, POINT, RECT};
use windows::Win32::Graphics::Gdi::{
    DISPLAY_DEVICEW, EnumDisplayDevicesW, EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR,
    MONITOR_DEFAULTTONEAREST, MONITORINFO, MONITORINFOEXW, MonitorFromPoint, MonitorFromWindow,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::{GetCursorPos, GetForegroundWindow, MONITORINFOF_PRIMARY};
use windows::core::PCWSTR;

use crate::config::OverlayTarget;

use super::dpi::{BASE_DPI, dip_to_px};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MonitorRect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl MonitorRect {
    pub fn from_rect(r: RECT) -> Self {
        Self {
            left: r.left,
            top: r.top,
            right: r.right,
            bottom: r.bottom,
        }
    }

    pub fn width(self) -> i32 {
        self.right - self.left
    }

    pub fn height(self) -> i32 {
        self.bottom - self.top
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MonitorInfo {
    pub hmonitor: isize,
    /// Stable hardware ID (e.g. `MONITOR\DEL41A2\...`), falling back to `gdi_name`.
    pub id: String,
    /// GDI device name (e.g. `\\.\DISPLAY1`).
    pub gdi_name: String,
    pub is_primary: bool,
    pub dpi: u32,
    pub bounds: MonitorRect,
    pub work_area: MonitorRect,
}

impl MonitorInfo {
    /// Computes a centered bottom overlay rect (e.g. HUD pill) in physical pixels on this monitor.
    pub fn centered_bottom_overlay_rect(
        &self,
        width_dip: i32,
        height_dip: i32,
        bottom_margin_dip: i32,
    ) -> MonitorRect {
        let w = dip_to_px(width_dip, self.dpi);
        let h = dip_to_px(height_dip, self.dpi);
        let margin = dip_to_px(bottom_margin_dip, self.dpi);
        let left = self.work_area.left + (self.work_area.width() - w) / 2;
        let bottom = self.work_area.bottom - margin;
        MonitorRect {
            left,
            top: bottom - h,
            right: left + w,
            bottom,
        }
    }
}

/// Enumerates all active displays with per-monitor effective DPI and stable hardware IDs.
pub fn enumerate_monitors() -> Vec<MonitorInfo> {
    let mut monitors: Vec<MonitorInfo> = Vec::new();
    let ptr = &mut monitors as *mut Vec<MonitorInfo>;
    unsafe {
        let _ = EnumDisplayMonitors(HDC::default(), None, Some(enum_monitor_proc), LPARAM(ptr as isize));
    }
    // Keep primary first, then deterministic left-to-right / top-to-bottom ordering.
    monitors.sort_by(|a, b| {
        b.is_primary
            .cmp(&a.is_primary)
            .then_with(|| a.bounds.left.cmp(&b.bounds.left))
            .then_with(|| a.bounds.top.cmp(&b.bounds.top))
    });
    monitors
}

/// Resolves which monitor should host transient overlays (HUD, Search, Launcher, Switcher).
#[allow(dead_code)]
pub fn resolve_active_monitor<'a>(
    monitors: &'a [MonitorInfo],
    target: OverlayTarget,
) -> Option<&'a MonitorInfo> {
    if monitors.is_empty() {
        return None;
    }

    let target_hmon = match target {
        OverlayTarget::Primary => return monitors.iter().find(|m| m.is_primary).or(monitors.first()),
        OverlayTarget::Cursor => unsafe {
            let mut pt = POINT::default();
            if GetCursorPos(&mut pt).is_ok() {
                Some(MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST))
            } else {
                None
            }
        },
        OverlayTarget::Focused => unsafe {
            let fg = GetForegroundWindow();
            if !fg.0.is_null() {
                Some(MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST))
            } else {
                None
            }
        },
    };

    if let Some(hm) = target_hmon {
        let raw = hm.0 as isize;
        if let Some(found) = monitors.iter().find(|m| m.hmonitor == raw) {
            return Some(found);
        }
    }

    monitors.iter().find(|m| m.is_primary).or(monitors.first())
}

unsafe extern "system" fn enum_monitor_proc(
    hmonitor: HMONITOR,
    _hdc: HDC,
    _rect: *mut RECT,
    lparam: LPARAM,
) -> BOOL {
    let list = unsafe { &mut *(lparam.0 as *mut Vec<MonitorInfo>) };

    let mut mi = MONITORINFOEXW::default();
    mi.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    let ok = unsafe {
        GetMonitorInfoW(
            hmonitor,
            &mut mi as *mut MONITORINFOEXW as *mut MONITORINFO,
        )
    };
    if !ok.as_bool() {
        return BOOL(1);
    }

    let gdi_name = utf16_slice_to_string(&mi.szDevice);
    let device_id = resolve_stable_monitor_id(&mi.szDevice).unwrap_or_else(|| gdi_name.clone());

    let mut dpi_x = BASE_DPI;
    let mut dpi_y = BASE_DPI;
    let dpi = unsafe {
        if GetDpiForMonitor(hmonitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y).is_ok()
            && dpi_x > 0
        {
            dpi_x
        } else {
            BASE_DPI
        }
    };

    let is_primary = (mi.monitorInfo.dwFlags & MONITORINFOF_PRIMARY) != 0;

    list.push(MonitorInfo {
        hmonitor: hmonitor.0 as isize,
        id: device_id,
        gdi_name,
        is_primary,
        dpi,
        bounds: MonitorRect::from_rect(mi.monitorInfo.rcMonitor),
        work_area: MonitorRect::from_rect(mi.monitorInfo.rcWork),
    });

    BOOL(1)
}

fn resolve_stable_monitor_id(gdi_device: &[u16]) -> Option<String> {
    let mut dd = DISPLAY_DEVICEW::default();
    dd.cb = size_of::<DISPLAY_DEVICEW>() as u32;
    let ok = unsafe { EnumDisplayDevicesW(PCWSTR(gdi_device.as_ptr()), 0, &mut dd, 0) };
    if ok.as_bool() {
        let id = utf16_slice_to_string(&dd.DeviceID);
        if !id.is_empty() {
            return Some(id);
        }
    }
    None
}

fn utf16_slice_to_string(buf: &[u16]) -> String {
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..len])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixed_dpi_negative_coordinate_overlay_placement() {
        // Left secondary monitor at 150% DPI (144) with negative X coordinates
        let left_mon = MonitorInfo {
            hmonitor: 2,
            id: "MONITOR\\LEFT\\1".into(),
            gdi_name: "\\\\.\\DISPLAY2".into(),
            is_primary: false,
            dpi: 144,
            bounds: MonitorRect {
                left: -2560,
                top: 0,
                right: 0,
                bottom: 1440,
            },
            work_area: MonitorRect {
                left: -2560,
                top: 0,
                right: 0,
                bottom: 1400,
            },
        };

        // 200x48 DIP pill with 64 DIP bottom margin -> 300x72 px, 96 px margin at 144 DPI
        let rect = left_mon.centered_bottom_overlay_rect(200, 48, 64);
        assert_eq!(rect.width(), 300);
        assert_eq!(rect.height(), 72);
        assert_eq!(rect.left, -2560 + (2560 - 300) / 2);
        assert_eq!(rect.bottom, 1400 - 96);
    }
}

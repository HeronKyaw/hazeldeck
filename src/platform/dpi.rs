use tracing::warn;
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
};

pub const BASE_DPI: u32 = 96;

/// Enables Per-Monitor DPI Awareness V2 before any HWND is created.
pub fn init_per_monitor_v2() {
    unsafe {
        if let Err(err) = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) {
            warn!(error = %err, "SetProcessDpiAwarenessContext(PerMonitorV2) returned error (may already be set by manifest)");
        }
    }
}

/// Converts logical DIPs (at 96 DPI baseline) to physical pixels for a monitor's DPI.
#[inline]
pub fn dip_to_px(dip: i32, dpi: u32) -> i32 {
    let effective_dpi = if dpi == 0 { BASE_DPI } else { dpi };
    ((dip as f64) * (effective_dpi as f64) / (BASE_DPI as f64)).round() as i32
}

/// Converts physical pixels to logical DIPs for a monitor's DPI.
#[allow(dead_code)]
#[inline]
pub fn px_to_dip(px: i32, dpi: u32) -> f32 {
    let effective_dpi = if dpi == 0 { BASE_DPI } else { dpi };
    (px as f32) * (BASE_DPI as f32) / (effective_dpi as f32)
}

#[allow(dead_code)]
#[inline]
pub fn scale_factor(dpi: u32) -> f32 {
    let effective_dpi = if dpi == 0 { BASE_DPI } else { dpi };
    (effective_dpi as f32) / (BASE_DPI as f32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dip_px_conversions_across_standard_windows_scales() {
        // 100%, 125%, 150%, 175%, 200%
        assert_eq!(dip_to_px(32, 96), 32);
        assert_eq!(dip_to_px(32, 120), 40);
        assert_eq!(dip_to_px(32, 144), 48);
        assert_eq!(dip_to_px(32, 168), 56);
        assert_eq!(dip_to_px(32, 192), 64);

        assert!((px_to_dip(48, 144) - 32.0).abs() < 0.001);
        assert!((scale_factor(144) - 1.5).abs() < 0.001);
    }

    #[test]
    fn zero_dpi_falls_back_to_96() {
        assert_eq!(dip_to_px(40, 0), 40);
        assert!((px_to_dip(40, 0) - 40.0).abs() < 0.001);
    }
}

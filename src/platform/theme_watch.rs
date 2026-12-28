use std::mem::size_of;

use windows::Win32::System::Registry::{
    HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW,
};
use windows::core::w;

use crate::ipc::SystemThemeSnapshot;

const DEFAULT_FLUENT_ACCENT: u32 = 0xFF0078D4;

/// Reads current Windows dark/light theme preference and DWM accent color from the registry.
pub fn query_system_theme() -> SystemThemeSnapshot {
    let apps_use_light = read_hkcu_dword(
        w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
        w!("AppsUseLightTheme"),
    )
    .unwrap_or(0);

    let accent_argb = read_hkcu_dword(
        w!("Software\\Microsoft\\Windows\\DWM"),
        w!("ColorizationColor"),
    )
    .unwrap_or(DEFAULT_FLUENT_ACCENT);

    SystemThemeSnapshot {
        dark_mode: apps_use_light == 0,
        accent_argb,
    }
}

fn read_hkcu_dword(subkey: windows::core::PCWSTR, value: windows::core::PCWSTR) -> Option<u32> {
    let mut data: u32 = 0;
    let mut size = size_of::<u32>() as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            subkey,
            value,
            RRF_RT_REG_DWORD,
            None,
            Some(&mut data as *mut u32 as *mut _),
            Some(&mut size),
        )
    };
    if status.is_ok() { Some(data) } else { None }
}

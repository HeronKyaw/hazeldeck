use std::mem::size_of;

use windows::Win32::Devices::Bluetooth::{
    BLUETOOTH_FIND_RADIO_PARAMS, BluetoothFindFirstRadio, BluetoothFindRadioClose,
};
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, WPARAM};
use windows::Win32::Globalization::{
    GetLocaleInfoW, LOCALE_SISO639LANGNAME2, LOCALE_SLOCALIZEDDISPLAYNAME,
};
use windows::Win32::Networking::WinInet::{INTERNET_CONNECTION, InternetGetConnectedState};
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    ActivateKeyboardLayout, GetKeyboardLayout, GetKeyboardLayoutList, HKL, KLF_ACTIVATE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetForegroundWindow, GetWindowThreadProcessId, PostMessageW, WM_INPUTLANGCHANGEREQUEST,
};

use crate::ipc::ConnectivityInfo;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyboardLayoutInfo {
    pub hkl: isize,
    pub short_code: String,
    pub display_name: String,
    pub is_active: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InputLanguageState {
    pub active_code: String,
    pub active_name: String,
    pub layouts: Vec<KeyboardLayoutInfo>,
}

impl Default for InputLanguageState {
    fn default() -> Self {
        Self {
            active_code: "ENG".to_string(),
            active_name: "English".to_string(),
            layouts: Vec::new(),
        }
    }
}

fn locale_info_string(lang_id: u16, lctype: u32) -> String {
    let lcid = lang_id as u32;
    let mut buf = [0u16; 128];
    let len = unsafe { GetLocaleInfoW(lcid, lctype, Some(&mut buf)) };
    if len > 1 {
        String::from_utf16_lossy(&buf[..(len as usize - 1)])
            .trim()
            .to_string()
    } else {
        String::new()
    }
}

fn hkl_to_code_and_name(hkl: HKL) -> (String, String) {
    let lang_id = ((hkl.0 as usize) & 0xFFFF) as u16;
    let mut code = locale_info_string(lang_id, LOCALE_SISO639LANGNAME2);
    if code.is_empty() {
        code = "ENG".to_string();
    } else {
        code = code.to_ascii_uppercase();
    }
    let mut name = locale_info_string(lang_id, LOCALE_SLOCALIZEDDISPLAYNAME);
    if name.is_empty() {
        name = code.clone();
    }
    (code, name)
}

/// Queries the active keyboard input language (for the focused window) and all installed layouts.
pub fn query_input_language(preferred_hwnd: Option<isize>) -> InputLanguageState {
    let target_hwnd = preferred_hwnd
        .filter(|&h| h != 0)
        .map(|h| HWND(h as *mut _))
        .unwrap_or_else(|| unsafe { GetForegroundWindow() });

    let tid = if !target_hwnd.0.is_null() {
        unsafe { GetWindowThreadProcessId(target_hwnd, None) }
    } else {
        0
    };
    let active_hkl = unsafe { GetKeyboardLayout(tid) };
    let (active_code, active_name) = hkl_to_code_and_name(active_hkl);

    let count = unsafe { GetKeyboardLayoutList(None) };
    let mut layouts = Vec::new();
    if count > 0 {
        let mut raw = vec![HKL::default(); (count as usize).min(32)];
        let filled = unsafe { GetKeyboardLayoutList(Some(&mut raw)) } as usize;
        for &hkl in raw.iter().take(filled) {
            let (code, name) = hkl_to_code_and_name(hkl);
            layouts.push(KeyboardLayoutInfo {
                hkl: hkl.0 as isize,
                short_code: code,
                display_name: name,
                is_active: hkl.0 == active_hkl.0,
            });
        }
    }

    if layouts.is_empty() {
        layouts.push(KeyboardLayoutInfo {
            hkl: active_hkl.0 as isize,
            short_code: active_code.clone(),
            display_name: active_name.clone(),
            is_active: true,
        });
    }

    InputLanguageState {
        active_code,
        active_name,
        layouts,
    }
}

/// Switches the active input keyboard layout for the foreground window.
pub fn switch_input_language(target_hkl: isize, preferred_hwnd: Option<isize>) {
    let target_hwnd = preferred_hwnd
        .filter(|&h| h != 0)
        .map(|h| HWND(h as *mut _))
        .unwrap_or_else(|| unsafe { GetForegroundWindow() });

    unsafe {
        if !target_hwnd.0.is_null() {
            let _ = PostMessageW(
                target_hwnd,
                WM_INPUTLANGCHANGEREQUEST,
                WPARAM(0),
                LPARAM(target_hkl),
            );
        }
        let _ = ActivateKeyboardLayout(HKL(target_hkl as *mut _), KLF_ACTIVATE);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BatteryStatus {
    pub has_battery: bool,
    pub percent: u8,
    pub charging: bool,
    pub ac_plugged: bool,
    pub energy_saver: bool,
    pub life_time_secs: Option<u32>,
}

/// Queries Windows battery percentage, AC charging state, energy saver, and time remaining.
pub fn query_battery_status() -> BatteryStatus {
    let mut sps = SYSTEM_POWER_STATUS::default();
    if unsafe { GetSystemPowerStatus(&mut sps) }.is_err() {
        return BatteryStatus {
            has_battery: false,
            percent: 0,
            charging: false,
            ac_plugged: false,
            energy_saver: false,
            life_time_secs: None,
        };
    }
    if (sps.BatteryFlag & 128) != 0 || sps.BatteryLifePercent == 255 {
        return BatteryStatus {
            has_battery: false,
            percent: 0,
            charging: false,
            ac_plugged: sps.ACLineStatus == 1,
            energy_saver: sps.SystemStatusFlag != 0,
            life_time_secs: None,
        };
    }
    let life_time_secs = if sps.BatteryLifeTime != u32::MAX && sps.BatteryLifeTime > 0 {
        Some(sps.BatteryLifeTime)
    } else {
        None
    };
    BatteryStatus {
        has_battery: true,
        percent: sps.BatteryLifePercent.min(100),
        charging: (sps.BatteryFlag & 8) != 0,
        ac_plugged: sps.ACLineStatus == 1,
        energy_saver: sps.SystemStatusFlag != 0,
        life_time_secs,
    }
}

/// Queries lightweight native Windows connectivity state (Wi-Fi/Internet, Bluetooth radio, VPN).
pub fn query_connectivity_status() -> ConnectivityInfo {
    let mut flags = INTERNET_CONNECTION::default();
    let wifi_connected = unsafe { InternetGetConnectedState(&mut flags, 0).is_ok() };

    let bluetooth_on = unsafe {
        let params = BLUETOOTH_FIND_RADIO_PARAMS {
            dwSize: size_of::<BLUETOOTH_FIND_RADIO_PARAMS>() as u32,
        };
        let mut radio = HANDLE::default();
        if let Ok(find) = BluetoothFindFirstRadio(&params, &mut radio) {
            if !radio.is_invalid() {
                let _ = CloseHandle(radio);
            }
            let _ = BluetoothFindRadioClose(find);
            true
        } else {
            false
        }
    };

    // Fast non-blocking VPN check: look for common active VPN/RAS adapter or tunnel flag.
    // INTERNET_CONNECTION_PROXY (0x04) is not VPN; full RAS check runs off-thread if needed.
    let vpn_connected = detect_active_vpn_interface();
    let airplane_mode = query_airplane_mode();

    ConnectivityInfo {
        wifi_radio_on: wifi_connected,
        wifi_connected,
        bluetooth_on,
        vpn_connected,
        airplane_mode,
        ..Default::default()
    }
}

pub fn query_airplane_mode() -> bool {
    use windows::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RegGetValueW};
    use windows::core::w;

    let mut val: u32 = 0;
    let mut size = size_of::<u32>() as u32;
    let ok = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!("SYSTEM\\CurrentControlSet\\Control\\RadioManagement\\SystemRadioState"),
            w!(""),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut val as *mut u32 as *mut _),
            Some(&mut size),
        )
        .is_ok()
    };
    ok && val != 0
}

fn detect_active_vpn_interface() -> bool {
    use windows::Win32::NetworkManagement::Rras::{RASCONNW, RasEnumConnectionsW};

    let mut conns = vec![RASCONNW::default(); 8];
    conns[0].dwSize = size_of::<RASCONNW>() as u32;
    let mut cb = (conns.len() * size_of::<RASCONNW>()) as u32;
    let mut count: u32 = 0;
    let rc = unsafe { RasEnumConnectionsW(Some(conns.as_mut_ptr()), &mut cb, &mut count) };
    rc == 0 && count > 0
}

/// Formats local Windows wall-clock time honoring strftime-like tokens in `config.topbar.clock_format`
/// (`%a`, `%b`, `%d`, `%H`, `%I`, `%M`, `%S`, `%p`).
pub fn format_local_clock_with_fmt(fmt: &str) -> String {
    let st = unsafe { GetLocalTime() };
    format_systemtime_parts(
        fmt,
        st.wDayOfWeek,
        st.wMonth,
        st.wDay,
        st.wHour,
        st.wMinute,
        st.wSecond,
    )
}

#[allow(dead_code)]
pub fn format_local_clock() -> String {
    format_local_clock_with_fmt("%a %b %d  %H:%M")
}

pub fn format_systemtime_parts(
    fmt: &str,
    dow: u16,
    month: u16,
    day: u16,
    hour: u16,
    minute: u16,
    second: u16,
) -> String {
    let day_name = match dow {
        0 => "Sun",
        1 => "Mon",
        2 => "Tue",
        3 => "Wed",
        4 => "Thu",
        5 => "Fri",
        _ => "Sat",
    };
    let month_name = match month {
        1 => "Jan",
        2 => "Feb",
        3 => "Mar",
        4 => "Apr",
        5 => "May",
        6 => "Jun",
        7 => "Jul",
        8 => "Aug",
        9 => "Sep",
        10 => "Oct",
        11 => "Nov",
        _ => "Dec",
    };
    let hour12 = match hour % 12 {
        0 => 12,
        h => h,
    };
    let ampm = if hour < 12 { "AM" } else { "PM" };

    let effective_fmt = if fmt.trim().is_empty() {
        "%a %b %d  %H:%M"
    } else {
        fmt
    };

    effective_fmt
        .replace("%a", day_name)
        .replace("%b", month_name)
        .replace("%d", &format!("{day:02}"))
        .replace("%H", &format!("{hour:02}"))
        .replace("%I", &format!("{hour12:02}"))
        .replace("%M", &format!("{minute:02}"))
        .replace("%S", &format!("{second:02}"))
        .replace("%p", ampm)
}

#[derive(Debug, Clone, Default)]
pub struct SystemTelemetrySnapshot {
    pub cpu_percent: u8,
    pub ram_percent: u8,
    pub net_down_bps: u64,
    pub net_up_bps: u64,
}

/// Lightweight zero-allocation sampler for opt-in Top Bar telemetry pills (CPU / RAM / Net).
/// Only sampled while the Top Bar is visible and the corresponding pills are enabled.
pub struct SystemTelemetrySampler {
    prev_idle: u64,
    prev_kernel: u64,
    prev_user: u64,
    prev_net_in: u64,
    prev_net_out: u64,
    prev_net_time: Option<std::time::Instant>,
    pub snapshot: SystemTelemetrySnapshot,
}

impl Default for SystemTelemetrySampler {
    fn default() -> Self {
        Self::new()
    }
}

impl SystemTelemetrySampler {
    pub fn new() -> Self {
        Self {
            prev_idle: 0,
            prev_kernel: 0,
            prev_user: 0,
            prev_net_in: 0,
            prev_net_out: 0,
            prev_net_time: None,
            snapshot: SystemTelemetrySnapshot::default(),
        }
    }

    pub fn sample(&mut self, want_cpu: bool, want_ram: bool, want_net: bool) {
        if want_cpu {
            self.sample_cpu();
        }
        if want_ram {
            self.sample_ram();
        }
        if want_net {
            self.sample_net();
        }
    }

    fn sample_cpu(&mut self) {
        use windows::Win32::Foundation::FILETIME;
        use windows::Win32::System::Threading::GetSystemTimes;

        let mut idle = FILETIME::default();
        let mut kernel = FILETIME::default();
        let mut user = FILETIME::default();
        if unsafe { GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)) }.is_err() {
            return;
        }
        let idle_u = ((idle.dwHighDateTime as u64) << 32) | (idle.dwLowDateTime as u64);
        let kernel_u = ((kernel.dwHighDateTime as u64) << 32) | (kernel.dwLowDateTime as u64);
        let user_u = ((user.dwHighDateTime as u64) << 32) | (user.dwLowDateTime as u64);

        if self.prev_kernel != 0 || self.prev_user != 0 {
            let d_idle = idle_u.saturating_sub(self.prev_idle);
            let d_total = kernel_u
                .saturating_sub(self.prev_kernel)
                .saturating_add(user_u.saturating_sub(self.prev_user));
            if d_total > 0 {
                let busy = d_total.saturating_sub(d_idle);
                let pct = ((busy.saturating_mul(100)) / d_total).min(100) as u8;
                self.snapshot.cpu_percent = pct;
            }
        }
        self.prev_idle = idle_u;
        self.prev_kernel = kernel_u;
        self.prev_user = user_u;
    }

    fn sample_ram(&mut self) {
        use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};

        let mut mem = MEMORYSTATUSEX {
            dwLength: size_of::<MEMORYSTATUSEX>() as u32,
            ..Default::default()
        };
        if unsafe { GlobalMemoryStatusEx(&mut mem) }.is_ok() {
            self.snapshot.ram_percent = (mem.dwMemoryLoad as u8).min(100);
        }
    }

    fn sample_net(&mut self) {
        use windows::Win32::NetworkManagement::IpHelper::{
            FreeMibTable, GetIfTable2, MIB_IF_TABLE2,
        };
        use windows::Win32::NetworkManagement::Ndis::IfOperStatusUp;

        let mut table_ptr: *mut MIB_IF_TABLE2 = std::ptr::null_mut();
        if unsafe { GetIfTable2(&mut table_ptr) }.is_err() || table_ptr.is_null() {
            return;
        }
        let mut total_in: u64 = 0;
        let mut total_out: u64 = 0;
        unsafe {
            let num = (*table_ptr).NumEntries as usize;
            let rows = std::slice::from_raw_parts((*table_ptr).Table.as_ptr(), num);
            for row in rows {
                // Skip software loopback (Type 24) and down interfaces
                if row.Type == 24 || row.OperStatus != IfOperStatusUp {
                    continue;
                }
                total_in = total_in.saturating_add(row.InOctets);
                total_out = total_out.saturating_add(row.OutOctets);
            }
            FreeMibTable(table_ptr as *const _);
        }

        let now = std::time::Instant::now();
        if let Some(prev_t) = self.prev_net_time {
            let dt = now.duration_since(prev_t).as_secs_f64();
            if dt >= 0.25 {
                let d_in = total_in.saturating_sub(self.prev_net_in) as f64;
                let d_out = total_out.saturating_sub(self.prev_net_out) as f64;
                self.snapshot.net_down_bps = (d_in / dt).round() as u64;
                self.snapshot.net_up_bps = (d_out / dt).round() as u64;
            }
        }
        self.prev_net_in = total_in;
        self.prev_net_out = total_out;
        self.prev_net_time = Some(now);
    }
}

pub fn format_net_speed_compact(down_bps: u64, up_bps: u64) -> String {
    let bps = down_bps.max(up_bps);
    let arrow = if up_bps > down_bps && up_bps >= 1024 {
        "↑"
    } else {
        "↓"
    };
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    if (bps as f64) >= MB {
        format!("{arrow}{:.1}M", bps as f64 / MB)
    } else if (bps as f64) >= KB {
        format!("{arrow}{:.0}K", bps as f64 / KB)
    } else {
        format!("{arrow}0K")
    }
}

/// Fetches a compact weather string (e.g. `22°C`) off-thread via WinInet (wttr.in).
pub fn fetch_weather_compact(location: &str) -> Option<String> {
    use windows::Win32::Networking::WinInet::{
        INTERNET_FLAG_NO_CACHE_WRITE, INTERNET_FLAG_RELOAD, INTERNET_OPEN_TYPE_PRECONFIG,
        InternetCloseHandle, InternetOpenUrlW, InternetOpenW, InternetReadFile,
    };
    use windows::core::{PCWSTR, w};

    let loc = location.trim().replace(' ', "+");
    let url = if loc.is_empty() {
        "https://wttr.in/?format=%t".to_string()
    } else {
        format!("https://wttr.in/{loc}?format=%t")
    };
    let url_w: Vec<u16> = url.encode_utf16().chain(std::iter::once(0)).collect();

    unsafe {
        let h_inet = InternetOpenW(
            w!("HazelDeck/0.1"),
            INTERNET_OPEN_TYPE_PRECONFIG.0,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        );
        if h_inet.is_null() {
            return None;
        }
        let h_url = InternetOpenUrlW(
            h_inet,
            PCWSTR(url_w.as_ptr()),
            None,
            INTERNET_FLAG_RELOAD | INTERNET_FLAG_NO_CACHE_WRITE,
            0,
        );
        if h_url.is_null() {
            let _ = InternetCloseHandle(h_inet);
            return None;
        }
        let mut buf = [0u8; 64];
        let mut read = 0u32;
        let ok = InternetReadFile(
            h_url,
            buf.as_mut_ptr() as *mut _,
            buf.len() as u32,
            &mut read,
        )
        .is_ok();
        let _ = InternetCloseHandle(h_url);
        let _ = InternetCloseHandle(h_inet);
        if !ok || read == 0 {
            return None;
        }
        let raw = String::from_utf8_lossy(&buf[..read as usize]).trim().to_string();
        if raw.is_empty() || raw.len() > 16 || raw.contains("Unknown") || raw.contains('<') {
            None
        } else {
            Some(raw.trim_start_matches('+').to_string())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clock_formatter_supports_24h_and_12h_tokens() {
        let s24 = format_systemtime_parts("%a %b %d  %H:%M", 3, 12, 24, 14, 5, 9);
        assert_eq!(s24, "Wed Dec 24  14:05");

        let s12 = format_systemtime_parts("%I:%M %p", 0, 1, 5, 0, 30, 0);
        assert_eq!(s12, "12:30 AM");

        let s12_pm = format_systemtime_parts("%I:%M:%S %p", 5, 7, 4, 18, 9, 42);
        assert_eq!(s12_pm, "06:09:42 PM");
    }
}

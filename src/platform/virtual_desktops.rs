#![allow(dead_code)]

use std::mem::size_of;

use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance};
use windows::Win32::System::Registry::{
    HKEY_CURRENT_USER, RRF_RT_REG_BINARY, RRF_RT_REG_SZ, RegGetValueW,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, SendInput,
    VIRTUAL_KEY, VK_CONTROL, VK_D, VK_F4, VK_LEFT, VK_LWIN, VK_RIGHT,
};
use windows::Win32::UI::Shell::{IVirtualDesktopManager, VirtualDesktopManager};
use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
use windows::core::{GUID, PCWSTR, w};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VirtualDesktopInfo {
    pub index: usize,
    pub guid_str: String,
    pub name: String,
    pub is_current: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VirtualDesktopSnapshot {
    pub desktops: Vec<VirtualDesktopInfo>,
    pub current_index: usize,
}

/// Queries Windows Virtual Desktops from the Explorer registry state with an
/// `IVirtualDesktopManager` fallback for resolving the active desktop on older builds.
pub fn query_virtual_desktops() -> VirtualDesktopSnapshot {
    let raw_ids = read_reg_binary(
        w!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\VirtualDesktops"),
        w!("VirtualDesktopIDs"),
    );

    let mut guids: Vec<GUID> = raw_ids
        .as_deref()
        .map(parse_guid_list)
        .unwrap_or_default();

    let mut current_guid = read_reg_binary(
        w!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\VirtualDesktops"),
        w!("CurrentVirtualDesktop"),
    )
    .as_deref()
    .and_then(parse_single_guid);

    if current_guid.is_none() {
        current_guid = query_foreground_desktop_guid();
    }

    if guids.is_empty() {
        // Always expose at least Desktop 1 so the widget stays predictable.
        return VirtualDesktopSnapshot {
            desktops: vec![VirtualDesktopInfo {
                index: 0,
                guid_str: String::new(),
                name: "1".to_string(),
                is_current: true,
            }],
            current_index: 0,
        };
    }

    let mut current_index = 0usize;
    if let Some(cur) = current_guid {
        if let Some(pos) = guids.iter().position(|g| *g == cur) {
            current_index = pos;
        }
    }

    let desktops = guids
        .drain(..)
        .enumerate()
        .map(|(idx, g)| {
            let guid_str = format_guid_braced(&g);
            let name = read_desktop_name(&guid_str)
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| format!("{}", idx + 1));
            VirtualDesktopInfo {
                index: idx,
                guid_str,
                name,
                is_current: idx == current_index,
            }
        })
        .collect();

    VirtualDesktopSnapshot {
        desktops,
        current_index,
    }
}

/// Switches from `current_index` to `target_index` using Win+Ctrl+Left/Right.
pub fn switch_virtual_desktop(current_index: usize, target_index: usize) {
    let delta = target_index as isize - current_index as isize;
    if delta == 0 {
        return;
    }
    let key = if delta > 0 { VK_RIGHT } else { VK_LEFT };
    let steps = delta.unsigned_abs().min(16);
    for _ in 0..steps {
        send_win_ctrl_key(key, true);
    }
}

/// Steps virtual desktop by `-1` (left) or `+1` (right).
pub fn step_virtual_desktop(delta: i32) {
    if delta == 0 {
        return;
    }
    let key = if delta > 0 { VK_RIGHT } else { VK_LEFT };
    send_win_ctrl_key(key, true);
}

/// Creates a new virtual desktop (`Win+Ctrl+D`).
pub fn create_virtual_desktop() {
    send_win_ctrl_key(VK_D, false);
}

/// Closes the current virtual desktop (`Win+Ctrl+F4`).
pub fn close_current_virtual_desktop() {
    send_win_ctrl_key(VK_F4, false);
}

fn send_win_ctrl_key(vk: VIRTUAL_KEY, extended: bool) {
    let key_flags = if extended {
        KEYEVENTF_EXTENDEDKEY
    } else {
        Default::default()
    };
    let inputs = [
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VK_LWIN,
                    dwFlags: KEYEVENTF_EXTENDEDKEY,
                    ..Default::default()
                },
            },
        },
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VK_CONTROL,
                    ..Default::default()
                },
            },
        },
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: vk,
                    dwFlags: key_flags,
                    ..Default::default()
                },
            },
        },
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: vk,
                    dwFlags: key_flags | KEYEVENTF_KEYUP,
                    ..Default::default()
                },
            },
        },
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VK_CONTROL,
                    dwFlags: KEYEVENTF_KEYUP,
                    ..Default::default()
                },
            },
        },
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VK_LWIN,
                    dwFlags: KEYEVENTF_EXTENDEDKEY | KEYEVENTF_KEYUP,
                    ..Default::default()
                },
            },
        },
    ];
    unsafe {
        let _ = SendInput(&inputs, size_of::<INPUT>() as i32);
    }
}

fn query_foreground_desktop_guid() -> Option<GUID> {
    unsafe {
        let fg: HWND = GetForegroundWindow();
        if fg.0.is_null() {
            return None;
        }
        let mgr: IVirtualDesktopManager =
            CoCreateInstance(&VirtualDesktopManager, None, CLSCTX_ALL).ok()?;
        mgr.GetWindowDesktopId(fg).ok()
    }
}

fn read_desktop_name(guid_braced: &str) -> Option<String> {
    let subkey = format!(
        "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\VirtualDesktops\\Desktops\\{guid_braced}"
    );
    let subkey_w: Vec<u16> = subkey.encode_utf16().chain(std::iter::once(0)).collect();
    let mut buf = [0u16; 128];
    let mut bytes = (buf.len() * size_of::<u16>()) as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey_w.as_ptr()),
            w!("Name"),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr() as *mut _),
            Some(&mut bytes),
        )
    };
    if status.is_ok() && bytes >= 2 {
        let len = (bytes as usize / 2).saturating_sub(1);
        return Some(String::from_utf16_lossy(&buf[..len]));
    }
    None
}

fn read_reg_binary(subkey: PCWSTR, value_name: PCWSTR) -> Option<Vec<u8>> {
    let mut size: u32 = 0;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            subkey,
            value_name,
            RRF_RT_REG_BINARY,
            None,
            None,
            Some(&mut size),
        )
    };
    if status.is_err() || size == 0 || size > 16 * 1024 {
        return None;
    }
    let mut buf = vec![0u8; size as usize];
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            subkey,
            value_name,
            RRF_RT_REG_BINARY,
            None,
            Some(buf.as_mut_ptr() as *mut _),
            Some(&mut size),
        )
    };
    if status.is_ok() {
        buf.truncate(size as usize);
        Some(buf)
    } else {
        None
    }
}

fn parse_single_guid(bytes: &[u8]) -> Option<GUID> {
    if bytes.len() < 16 {
        return None;
    }
    let data1 = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
    let data2 = u16::from_le_bytes([bytes[4], bytes[5]]);
    let data3 = u16::from_le_bytes([bytes[6], bytes[7]]);
    let mut data4 = [0u8; 8];
    data4.copy_from_slice(&bytes[8..16]);
    Some(GUID {
        data1,
        data2,
        data3,
        data4,
    })
}

fn parse_guid_list(bytes: &[u8]) -> Vec<GUID> {
    bytes.chunks_exact(16).filter_map(parse_single_guid).collect()
}

pub fn format_guid_braced(g: &GUID) -> String {
    format!(
        "{{{:08X}-{:04X}-{:04X}-{:02X}{:02X}-{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}}}",
        g.data1,
        g.data2,
        g.data3,
        g.data4[0],
        g.data4[1],
        g.data4[2],
        g.data4[3],
        g.data4[4],
        g.data4[5],
        g.data4[6],
        g.data4[7],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_formats_guid_list() {
        let bytes: [u8; 16] = [
            0x78, 0x56, 0x34, 0x12, // data1 = 0x12345678
            0xBC, 0x9A, // data2 = 0x9ABC
            0xF0, 0xDE, // data3 = 0xDEF0
            0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88,
        ];
        let guids = parse_guid_list(&bytes);
        assert_eq!(guids.len(), 1);
        assert_eq!(
            format_guid_braced(&guids[0]),
            "{12345678-9ABC-DEF0-1122-334455667788}"
        );
    }
}

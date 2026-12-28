use thiserror::Error;
use tracing::{info, warn};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN, RegisterHotKey,
    UnregisterHotKey, VK_OEM_3, VK_SPACE, VK_TAB,
};

use crate::ipc::HotkeyId;

#[derive(Debug, Error)]
pub enum HotkeyError {
    #[error("empty hotkey specification")]
    Empty,
    #[error("unknown hotkey token '{0}'")]
    UnknownToken(String),
    #[error("missing virtual key in hotkey specification '{0}'")]
    MissingKey(String),
    #[error("RegisterHotKey failed for '{spec}': {source}")]
    Win32 {
        spec: String,
        #[source]
        source: windows::core::Error,
    },
}

pub struct HotkeyManager {
    registered: Vec<HotkeyId>,
}

impl HotkeyManager {
    pub fn new() -> Self {
        Self {
            registered: Vec::new(),
        }
    }

    pub fn register(
        &mut self,
        hwnd: HWND,
        id: HotkeyId,
        spec: &str,
    ) -> Result<(), HotkeyError> {
        let (mods, vk) = parse_hotkey(spec)?;
        unsafe {
            RegisterHotKey(hwnd, id as i32, mods | MOD_NOREPEAT, vk).map_err(|source| {
                HotkeyError::Win32 {
                    spec: spec.to_string(),
                    source,
                }
            })?;
        }
        self.registered.push(id);
        info!(hotkey = spec, id = ?id, "registered global hotkey");
        Ok(())
    }

    pub fn unregister_all(&mut self, hwnd: HWND) {
        for id in self.registered.drain(..) {
            unsafe {
                if let Err(err) = UnregisterHotKey(hwnd, id as i32) {
                    warn!(error = %err, id = ?id, "UnregisterHotKey failed");
                }
            }
        }
    }
}

pub fn parse_hotkey(spec: &str) -> Result<(HOT_KEY_MODIFIERS, u32), HotkeyError> {
    let trimmed = spec.trim();
    if trimmed.is_empty() {
        return Err(HotkeyError::Empty);
    }

    let mut mods = HOT_KEY_MODIFIERS(0);
    let mut vk: Option<u32> = None;

    for raw_part in trimmed.split('+') {
        let part = raw_part.trim();
        if part.is_empty() {
            continue;
        }
        match part.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => mods |= MOD_CONTROL,
            "alt" => mods |= MOD_ALT,
            "shift" => mods |= MOD_SHIFT,
            "win" | "super" | "meta" => mods |= MOD_WIN,
            "space" => vk = Some(VK_SPACE.0 as u32),
            "tab" => vk = Some(VK_TAB.0 as u32),
            "grave" | "`" | "tilde" => vk = Some(VK_OEM_3.0 as u32),
            "printscreen" | "prtsc" | "prtscr" | "snapshot" => vk = Some(0x2C),
            "esc" | "escape" => vk = Some(0x1B),
            "enter" | "return" => vk = Some(0x0D),
            other => {
                if other.len() == 1 {
                    let b = other.as_bytes()[0].to_ascii_uppercase();
                    if b.is_ascii_alphanumeric() {
                        vk = Some(b as u32);
                        continue;
                    }
                }
                if let Some(fnum) = other.strip_prefix('f').and_then(|n| n.parse::<u32>().ok()) {
                    if (1..=12).contains(&fnum) {
                        vk = Some(0x70 + (fnum - 1)); // VK_F1..VK_F12
                        continue;
                    }
                }
                return Err(HotkeyError::UnknownToken(part.to_string()));
            }
        }
    }

    let key = vk.ok_or_else(|| HotkeyError::MissingKey(spec.to_string()))?;
    Ok((mods, key))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_recovery_and_shell_hotkeys() {
        let (mods, vk) = parse_hotkey("Ctrl+Alt+Shift+R").unwrap();
        assert_eq!(mods, MOD_CONTROL | MOD_ALT | MOD_SHIFT);
        assert_eq!(vk, b'R' as u32);

        let (mods, vk) = parse_hotkey("Alt+Space").unwrap();
        assert_eq!(mods, MOD_ALT);
        assert_eq!(vk, VK_SPACE.0 as u32);

        let (mods, vk) = parse_hotkey("Alt+Grave").unwrap();
        assert_eq!(mods, MOD_ALT);
        assert_eq!(vk, VK_OEM_3.0 as u32);
    }

    #[test]
    fn rejects_invalid_hotkey_specs() {
        assert!(parse_hotkey("").is_err());
        assert!(parse_hotkey("Ctrl+Alt").is_err());
        assert!(parse_hotkey("Ctrl+InvalidKey").is_err());
    }
}

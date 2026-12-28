//! Syncs HazelDeck's Windows startup registration in
//! `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`.

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;

use tracing::{info, warn};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE, REG_SZ, RegCloseKey, RegDeleteValueW, RegOpenKeyExW,
    RegSetValueExW,
};
use windows::core::w;

const RUN_VALUE_NAME: windows::core::PCWSTR = w!("HazelDeck");
const LEGACY_RUN_VALUE_NAME: windows::core::PCWSTR = w!("AquaDock");

/// Ensures the per-user Windows startup Run key matches `enabled`.
/// Safe to call on startup and on config hot-reload; logs and continues on error.
pub fn sync_start_with_windows(enabled: bool) {
    unsafe {
        let mut hkey = HKEY::default();
        if let Err(err) = RegOpenKeyExW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run"),
            0,
            KEY_SET_VALUE,
            &mut hkey,
        )
        .ok()
        {
            warn!(error = %err, "failed to open HKCU Run registry key");
            return;
        }

        // Remove any legacy startup value so both entries don't coexist.
        let _ = RegDeleteValueW(hkey, LEGACY_RUN_VALUE_NAME);

        if enabled {
            match std::env::current_exe() {
                Ok(exe) => {
                    let cmd = format!("\"{}\"", exe.display());
                    let wide: Vec<u16> = OsStr::new(&cmd)
                        .encode_wide()
                        .chain(std::iter::once(0))
                        .collect();
                    let bytes =
                        std::slice::from_raw_parts(wide.as_ptr().cast::<u8>(), wide.len() * 2);
                    if let Err(err) =
                        RegSetValueExW(hkey, RUN_VALUE_NAME, 0, REG_SZ, Some(bytes)).ok()
                    {
                        warn!(error = %err, "failed to register HazelDeck startup entry");
                    } else {
                        info!(command = %cmd, "enabled Start with Windows");
                    }
                }
                Err(err) => {
                    warn!(error = %err, "current_exe failed; skipping Start with Windows sync");
                }
            }
        } else {
            // Ignore ERROR_FILE_NOT_FOUND when already absent.
            let _ = RegDeleteValueW(hkey, RUN_VALUE_NAME);
        }

        let _ = RegCloseKey(hkey);
    }
}

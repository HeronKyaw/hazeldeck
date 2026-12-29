use std::process::Command;

use tracing::{info, warn};
use windows::Win32::System::Power::SetSuspendState;
use windows::Win32::System::Shutdown::{EWX_LOGOFF, ExitWindowsEx, LockWorkStation, SHUTDOWN_REASON};

use crate::platform::win_events::{empty_recycle_bin, launch_path};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SystemActionKind {
    HazelDeckSettings,
    OpenLauncher,
    LockScreen,
    Sleep,
    Hibernate,
    SignOut,
    Restart,
    Shutdown,
    WindowsSettings,
    DisplaySettings,
    TaskManager,
    VolumeMixer,
    OpenRecycleBin,
    EmptyRecycleBin,
    ScreenshotSelection,
    ScreenshotFull,
    ScreenshotToolbar,
}

pub struct SystemActionDef {
    pub kind: SystemActionKind,
    pub title: &'static str,
    pub subtitle: &'static str,
    pub keywords: &'static str,
}

pub const SYSTEM_ACTIONS: &[SystemActionDef] = &[
    SystemActionDef {
        kind: SystemActionKind::HazelDeckSettings,
        title: "HazelDeck Settings",
        subtitle: "HazelDeck · Configure shell, theme, dock & taskbar cutover",
        keywords: "hazeldeck settings config preferences theme dock taskbar",
    },
    SystemActionDef {
        kind: SystemActionKind::OpenLauncher,
        title: "App Launcher",
        subtitle: "HazelDeck · Browse installed apps grid",
        keywords: "launcher apps grid drawer programs",
    },
    SystemActionDef {
        kind: SystemActionKind::LockScreen,
        title: "Lock Screen",
        subtitle: "System Action · Lock workstation",
        keywords: "lock screen workstation",
    },
    SystemActionDef {
        kind: SystemActionKind::Sleep,
        title: "Sleep",
        subtitle: "System Action · Put PC to sleep",
        keywords: "sleep suspend standby power",
    },
    SystemActionDef {
        kind: SystemActionKind::Hibernate,
        title: "Hibernate",
        subtitle: "System Action · Save session to disk and power off",
        keywords: "hibernate power deep sleep",
    },
    SystemActionDef {
        kind: SystemActionKind::SignOut,
        title: "Sign Out",
        subtitle: "System Action · Log off current Windows user",
        keywords: "sign out log off logout user",
    },
    SystemActionDef {
        kind: SystemActionKind::Restart,
        title: "Restart PC",
        subtitle: "System Action · Reboot Windows",
        keywords: "restart reboot power",
    },
    SystemActionDef {
        kind: SystemActionKind::Shutdown,
        title: "Shut Down PC",
        subtitle: "System Action · Power off computer",
        keywords: "shutdown shut down power off turn off",
    },
    SystemActionDef {
        kind: SystemActionKind::WindowsSettings,
        title: "Windows Settings",
        subtitle: "System Action · Open Settings",
        keywords: "settings preferences control panel",
    },
    SystemActionDef {
        kind: SystemActionKind::DisplaySettings,
        title: "Display Settings",
        subtitle: "System Action · Monitors, DPI & brightness",
        keywords: "display monitor resolution dpi scale brightness",
    },
    SystemActionDef {
        kind: SystemActionKind::TaskManager,
        title: "Task Manager",
        subtitle: "System Action · Inspect CPU & memory",
        keywords: "task manager processes cpu memory performance",
    },
    SystemActionDef {
        kind: SystemActionKind::VolumeMixer,
        title: "Sound & Volume Mixer",
        subtitle: "System Action · Audio outputs & per-app volume",
        keywords: "sound audio volume mixer speakers headphones",
    },
    SystemActionDef {
        kind: SystemActionKind::OpenRecycleBin,
        title: "Open Recycle Bin",
        subtitle: "System Action · View deleted files",
        keywords: "open recycle bin trash deleted files",
    },
    SystemActionDef {
        kind: SystemActionKind::EmptyRecycleBin,
        title: "Empty Recycle Bin",
        subtitle: "System Action · Permanently delete items in Recycle Bin",
        keywords: "empty recycle bin trash clear delete",
    },
    SystemActionDef {
        kind: SystemActionKind::ScreenshotSelection,
        title: "Screenshot Selection or Window",
        subtitle: "HazelDeck · Capture region or press Space for window (Win+Shift+4)",
        keywords: "screenshot snip capture region area window macos",
    },
    SystemActionDef {
        kind: SystemActionKind::ScreenshotFull,
        title: "Screenshot Entire Screen",
        subtitle: "HazelDeck · Instant full-screen capture (Win+Shift+3)",
        keywords: "screenshot full screen capture desktop printscreen",
    },
    SystemActionDef {
        kind: SystemActionKind::ScreenshotToolbar,
        title: "Screenshot & Record Toolbar",
        subtitle: "HazelDeck · Open interactive capture, record & timer bar (Win+Shift+5)",
        keywords: "screenshot toolbar record video options timer capture panel",
    },
];

pub fn execute_system_action(kind: SystemActionKind) {
    info!(action = ?kind, "executing system action from Search");
    match kind {
        SystemActionKind::HazelDeckSettings
        | SystemActionKind::OpenLauncher
        | SystemActionKind::ScreenshotSelection
        | SystemActionKind::ScreenshotFull
        | SystemActionKind::ScreenshotToolbar => {}
        SystemActionKind::LockScreen => unsafe {
            if let Err(err) = LockWorkStation() {
                warn!(error = %err, "LockWorkStation failed");
            }
        },
        SystemActionKind::Sleep => unsafe {
            // bHibernate = false -> genuine S3/Modern Standby sleep (not hibernate).
            if !SetSuspendState(false, false, false).as_bool() {
                warn!("SetSuspendState(sleep) returned false");
            }
        },
        SystemActionKind::Hibernate => unsafe {
            if !SetSuspendState(true, false, false).as_bool() {
                warn!("SetSuspendState(hibernate) returned false");
            }
        },
        SystemActionKind::SignOut => unsafe {
            if let Err(err) = ExitWindowsEx(EWX_LOGOFF, SHUTDOWN_REASON(0)) {
                warn!(error = %err, "ExitWindowsEx(EWX_LOGOFF) failed");
            }
        },
        SystemActionKind::Restart => {
            let _ = Command::new("shutdown.exe").args(["/r", "/t", "0"]).spawn();
        }
        SystemActionKind::Shutdown => {
            let _ = Command::new("shutdown.exe").args(["/s", "/t", "0"]).spawn();
        }
        SystemActionKind::WindowsSettings => launch_path("ms-settings:"),
        SystemActionKind::DisplaySettings => launch_path("ms-settings:display"),
        SystemActionKind::TaskManager => launch_path("taskmgr.exe"),
        SystemActionKind::VolumeMixer => launch_path("ms-settings:apps-volume"),
        SystemActionKind::OpenRecycleBin => launch_path("shell:RecycleBinFolder"),
        SystemActionKind::EmptyRecycleBin => empty_recycle_bin(),
    }
}

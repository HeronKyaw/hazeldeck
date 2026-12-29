pub mod icons;
pub mod mru;
pub mod windows;

use std::collections::{HashMap, HashSet};

use tracing::debug;

use crate::config::Config;
use crate::daily_log::DailyLogStore;
use crate::index::IndexedApp;
use crate::todo::TodoStore;
use crate::ipc::{
    AudioMixerSnapshot, CalendarSnapshot, ConnectivityInfo, IconRequest, MediaEvent,
    NotificationSnapshot, NowPlayingInfo, PlatformEvent, ShellEvent, SystemThemeSnapshot,
    TilingWorkspaceSnapshot, UiInvalidation, WindowEvent,
};
use crate::platform::fullscreen::is_monitor_fullscreen_now;
use crate::platform::monitors::{MonitorInfo, enumerate_monitors};
use crate::platform::win_events::{
    enumerate_existing_windows, get_window_title, is_taskbar_eligible_window,
};
use crate::ui::theme::FluentTokens;

use self::icons::{IconCache, IconWorker, dpi_to_bucket};
use self::mru::MruAppTracker;
use self::windows::WindowRegistry;

#[derive(Debug, Clone, Copy, Default)]
pub struct AudioState {
    pub level: f32,
    pub muted: bool,
}

/// Single-writer main-thread shell state consumed lock-free by UI surfaces.
pub struct ShellState {
    pub config: Config,
    pub monitors: Vec<MonitorInfo>,
    pub system_theme: SystemThemeSnapshot,
    pub tokens: FluentTokens,
    pub windows: WindowRegistry,
    pub mru: MruAppTracker,
    pub icons: IconCache,
    pub audio: AudioState,
    pub monitor_brightness: HashMap<String, u8>,
    pub now_playing: NowPlayingInfo,
    pub connectivity: ConnectivityInfo,
    pub notifications: NotificationSnapshot,
    pub calendar: CalendarSnapshot,
    pub daily_log: DailyLogStore,
    pub todo: TodoStore,
    acknowledged_notif_ids: HashSet<i64>,
    pub audio_mixer: AudioMixerSnapshot,
    pub tiling_workspaces: TilingWorkspaceSnapshot,
    pub indexed_apps: Vec<IndexedApp>,
    icon_worker: IconWorker,
}

impl ShellState {
    pub fn new(
        config: Config,
        monitors: Vec<MonitorInfo>,
        system_theme: SystemThemeSnapshot,
        icon_worker: IconWorker,
    ) -> Self {
        let tokens = FluentTokens::resolve_with_theme(
            config.general.theme_mode,
            system_theme,
            &config.theme,
        );

        let mut state = Self {
            config,
            monitors,
            system_theme,
            tokens,
            windows: WindowRegistry::new(),
            mru: MruAppTracker::new(),
            icons: IconCache::new(512),
            audio: AudioState::default(),
            monitor_brightness: HashMap::new(),
            now_playing: NowPlayingInfo::default(),
            connectivity: ConnectivityInfo::default(),
            notifications: NotificationSnapshot::default(),
            calendar: CalendarSnapshot::default(),
            daily_log: DailyLogStore::default(),
            todo: TodoStore::default(),
            acknowledged_notif_ids: HashSet::new(),
            audio_mixer: AudioMixerSnapshot::default(),
            tiling_workspaces: TilingWorkspaceSnapshot::default(),
            indexed_apps: Vec::new(),
            icon_worker,
        };

        state.seed_existing_windows();
        state
    }

    fn seed_existing_windows(&mut self) {
        let primary_dpi = self
            .monitors
            .iter()
            .find(|m| m.is_primary)
            .map(|m| m.dpi)
            .unwrap_or(96);
        let bucket = dpi_to_bucket(primary_dpi);

        for raw_hwnd in enumerate_existing_windows() {
            if let Some(entry) = self.windows.upsert(raw_hwnd) {
                self.mru.upsert_window(entry.hwnd, &entry.app_key);
                self.request_icon_if_missing(&entry.app_key, &entry.exe_path, entry.hwnd, bucket);
            }
        }
        let pinned: Vec<String> = self.config.dock.pinned_apps.clone();
        for p in pinned {
            self.request_icon_for_path(&p);
        }
        debug!(
            windows = self.windows.len(),
            app_groups = self.mru.groups().len(),
            "seeded existing windows into ShellState"
        );
    }

    pub fn request_icon_for_path(&mut self, exe_path: &str) {
        let app_key = std::path::Path::new(exe_path)
            .file_name()
            .map(|n| n.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_else(|| exe_path.to_ascii_lowercase());
        self.request_icon_for_path_with_hwnd(&app_key, exe_path, 0);
    }

    pub fn request_icon_for_path_with_hwnd(&mut self, app_key: &str, exe_path: &str, hwnd: isize) {
        let primary_dpi = self
            .monitors
            .iter()
            .find(|m| m.is_primary)
            .map(|m| m.dpi)
            .unwrap_or(96);
        let bucket = dpi_to_bucket(primary_dpi);
        self.request_icon_if_missing(app_key, exe_path, hwnd, bucket);
    }

    pub fn mark_notifications_seen(&mut self) {
        for item in &self.notifications.items {
            self.acknowledged_notif_ids.insert(item.id);
        }
        self.notifications.unread_count = 0;
    }

    /// Counts unread notifications belonging to a given Dock app (by app_key or pretty label).
    pub fn unread_count_for_app(&self, app_key: &str, label: &str) -> usize {
        if self.notifications.items.is_empty() {
            return 0;
        }
        let stem = app_key
            .trim_end_matches(".exe")
            .to_ascii_lowercase();
        let lbl = label.to_ascii_lowercase();
        self.notifications
            .items
            .iter()
            .filter(|n| !self.acknowledged_notif_ids.contains(&n.id))
            .filter(|n| {
                let sender = n.app_name.to_ascii_lowercase();
                if sender.is_empty() {
                    return false;
                }
                (!lbl.is_empty() && (sender == lbl || sender.contains(&lbl) || lbl.contains(&sender)))
                    || (stem.len() >= 3 && (sender == stem || sender.contains(&stem)))
            })
            .count()
    }

    pub fn is_monitor_fullscreen(&self, monitor: &MonitorInfo) -> bool {
        self.config.general.fullscreen_bypass && is_monitor_fullscreen_now(monitor)
    }

    fn request_icon_if_missing(&mut self, app_key: &str, exe_path: &str, hwnd: isize, dpi_bucket: u32) {
        let effective_path = self
            .config
            .dock
            .find_pin_override(app_key, exe_path)
            .and_then(|ov| ov.icon_path.as_deref())
            .filter(|p| !p.trim().is_empty())
            .unwrap_or(exe_path);
        if effective_path.is_empty() {
            return;
        }
        if self.icons.mark_pending_if_needed(app_key, dpi_bucket) {
            if !self.icon_worker.request(IconRequest {
                app_key: app_key.to_string(),
                exe_path: effective_path.to_string(),
                hwnd,
                dpi_bucket,
            }) {
                self.icons.clear_pending(app_key, dpi_bucket);
            }
        }
    }

    pub fn apply_event(&mut self, event: &ShellEvent) -> UiInvalidation {
        match event {
            ShellEvent::ConfigReloaded(new_cfg) => {
                self.config = (**new_cfg).clone();
                self.tokens = FluentTokens::resolve_with_theme(
                    self.config.general.theme_mode,
                    self.system_theme,
                    &self.config.theme,
                );
                UiInvalidation::THEME
                    .union(UiInvalidation::TOPBAR)
                    .union(UiInvalidation::DOCK)
                    .union(UiInvalidation::HUD)
            }
            ShellEvent::Platform(PlatformEvent::MonitorsChanged) => {
                self.monitors = enumerate_monitors();
                UiInvalidation::MONITORS
                    .union(UiInvalidation::TOPBAR)
                    .union(UiInvalidation::DOCK)
                    .union(UiInvalidation::HUD)
            }
            ShellEvent::Platform(PlatformEvent::ThemeChanged(snapshot)) => {
                if *snapshot != self.system_theme {
                    self.system_theme = *snapshot;
                    self.tokens = FluentTokens::resolve_with_theme(
                        self.config.general.theme_mode,
                        self.system_theme,
                        &self.config.theme,
                    );
                    UiInvalidation::THEME
                        .union(UiInvalidation::TOPBAR)
                        .union(UiInvalidation::DOCK)
                        .union(UiInvalidation::HUD)
                } else {
                    UiInvalidation::NONE
                }
            }
            ShellEvent::Window(win_ev) => self.apply_window_event(win_ev),
            ShellEvent::AppIndexUpdated(apps) => {
                self.indexed_apps = apps.clone();
                // Pre-warm top app icons in the background so Spotlight renders crisp icons immediately.
                let preload_paths: Vec<String> = self
                    .indexed_apps
                    .iter()
                    .take(16)
                    .map(|a| a.path.clone())
                    .collect();
                for path in preload_paths {
                    self.request_icon_for_path(&path);
                }
                UiInvalidation::SEARCH
            }
            ShellEvent::NowPlayingChanged(np) => {
                self.now_playing = np.clone();
                UiInvalidation::TOPBAR
            }
            ShellEvent::ConnectivityChanged(conn) => {
                self.connectivity = conn.clone();
                UiInvalidation::TOPBAR
            }
            ShellEvent::NotificationsChanged(snap) => {
                let mut next = snap.clone();
                let live: HashSet<i64> = next.items.iter().map(|i| i.id).collect();
                self.acknowledged_notif_ids.retain(|id| live.contains(id));
                next.unread_count = next
                    .items
                    .iter()
                    .filter(|i| !self.acknowledged_notif_ids.contains(&i.id))
                    .count();
                self.notifications = next;
                UiInvalidation::TOPBAR.union(UiInvalidation::DOCK)
            }
            ShellEvent::CalendarChanged(snap) => {
                self.calendar = snap.clone();
                UiInvalidation::NONE
            }
            ShellEvent::AudioMixerChanged(mixer) => {
                let topbar_changed = self.audio_mixer.mic_in_use != mixer.mic_in_use
                    || self.audio_mixer.mic_muted != mixer.mic_muted;
                self.audio_mixer = mixer.clone();
                if topbar_changed {
                    UiInvalidation::TOPBAR
                } else {
                    UiInvalidation::NONE
                }
            }
            ShellEvent::TilingWorkspacesChanged(ws) => {
                self.tiling_workspaces = ws.clone();
                UiInvalidation::TOPBAR
            }
            ShellEvent::IconReady(icon) => {
                self.icons.insert(icon.clone());
                UiInvalidation::DOCK.union(UiInvalidation::SWITCHER)
            }
            ShellEvent::Media(MediaEvent::VolumeChanged { level, muted, .. }) => {
                self.audio = AudioState {
                    level: *level,
                    muted: *muted,
                };
                UiInvalidation::HUD.union(UiInvalidation::TOPBAR)
            }
            ShellEvent::Media(MediaEvent::BrightnessChanged {
                monitor_id, level, ..
            }) => {
                self.monitor_brightness.insert(monitor_id.clone(), *level);
                UiInvalidation::HUD
            }
            _ => UiInvalidation::NONE,
        }
    }

    fn apply_window_event(&mut self, ev: &WindowEvent) -> UiInvalidation {
        let primary_dpi = self
            .monitors
            .iter()
            .find(|m| m.is_primary)
            .map(|m| m.dpi)
            .unwrap_or(96);
        let bucket = dpi_to_bucket(primary_dpi);

        match *ev {
            WindowEvent::CreatedOrShown { hwnd } => {
                let h = ::windows::Win32::Foundation::HWND(hwnd as *mut _);
                if !is_taskbar_eligible_window(h) {
                    return UiInvalidation::NONE;
                }
                if let Some(entry) = self.windows.upsert(hwnd) {
                    self.mru.upsert_window(entry.hwnd, &entry.app_key);
                    self.request_icon_if_missing(&entry.app_key, &entry.exe_path, hwnd, bucket);
                    return UiInvalidation::DOCK.union(UiInvalidation::SWITCHER);
                }
                UiInvalidation::NONE
            }
            WindowEvent::DestroyedOrHidden { hwnd } => {
                if self.windows.remove(hwnd).is_some() {
                    self.mru.remove_window(hwnd);
                    return UiInvalidation::DOCK
                        .union(UiInvalidation::TOPBAR)
                        .union(UiInvalidation::SWITCHER);
                }
                UiInvalidation::NONE
            }
            WindowEvent::Focused { hwnd } => {
                let h = ::windows::Win32::Foundation::HWND(hwnd as *mut _);
                if is_taskbar_eligible_window(h) {
                    if let Some(entry) = self.windows.upsert(hwnd) {
                        self.mru.focus_window(entry.hwnd, &entry.app_key);
                        self.request_icon_if_missing(&entry.app_key, &entry.exe_path, hwnd, bucket);
                        return UiInvalidation::TOPBAR
                            .union(UiInvalidation::DOCK)
                            .union(UiInvalidation::SWITCHER);
                    }
                }
                UiInvalidation::TOPBAR
            }
            WindowEvent::TitleChanged { hwnd } => {
                if let Some(entry) = self.windows.get_mut(hwnd) {
                    let h = ::windows::Win32::Foundation::HWND(hwnd as *mut _);
                    let new_title = get_window_title(h);
                    if new_title != entry.title {
                        entry.title = new_title;
                        return UiInvalidation::TOPBAR.union(UiInvalidation::DOCK);
                    }
                }
                UiInvalidation::NONE
            }
            WindowEvent::Minimized { hwnd, minimized } => {
                if let Some(entry) = self.windows.get_mut(hwnd) {
                    entry.minimized = minimized;
                    return UiInvalidation::DOCK;
                }
                UiInvalidation::NONE
            }
            WindowEvent::MovedOrResized { .. } => UiInvalidation::NONE,
        }
    }
}

use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::mem::size_of;
use std::os::windows::process::CommandExt;
use std::process::Command;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender, bounded};
use tracing::{debug, info, warn};
use windows::Devices::Radios::{Radio, RadioAccessStatus, RadioKind, RadioState};
use windows::Foundation::{EventRegistrationToken, TypedEventHandler};
use windows::Media::Control::{
    CurrentSessionChangedEventArgs, GlobalSystemMediaTransportControlsSession,
    GlobalSystemMediaTransportControlsSessionManager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus, MediaPropertiesChangedEventArgs,
    PlaybackInfoChangedEventArgs, TimelinePropertiesChangedEventArgs,
};
use windows::Storage::Streams::DataReader;
use windows::Win32::Devices::Bluetooth::{
    BLUETOOTH_DEVICE_INFO, BLUETOOTH_DEVICE_SEARCH_PARAMS, BluetoothFindDeviceClose,
    BluetoothFindFirstDevice, BluetoothFindNextDevice,
};
use windows::Win32::Foundation::BOOL;
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICImagingFactory,
    WICBitmapDitherTypeNone, WICBitmapInterpolationModeFant, WICBitmapPaletteTypeCustom,
    WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::NetworkManagement::Rras::{
    HRASCONN, RASCONNW, RASDIALPARAMSW, RasDialW, RasEnumConnectionsW, RasGetEntryDialParamsW,
    RasHangUpW,
};
use windows::Win32::NetworkManagement::WiFi::{
    DOT11_AUTH_ALGO_80211_OPEN, DOT11_AUTH_ALGO_WPA, DOT11_AUTH_ALGO_WPA_PSK,
    DOT11_AUTH_ALGO_WPA3, DOT11_AUTH_ALGO_WPA3_SAE, WLAN_AVAILABLE_NETWORK_CONNECTED,
    WLAN_AVAILABLE_NETWORK_LIST, WLAN_CONNECTION_PARAMETERS, WLAN_INTERFACE_INFO_LIST,
    WLAN_PHY_RADIO_STATE, WLAN_PROFILE_INFO_LIST, WlanCloseHandle, WlanConnect, WlanDeleteProfile,
    WlanDisconnect, WlanEnumInterfaces, WlanFreeMemory, WlanGetAvailableNetworkList,
    WlanGetProfileList, WlanOpenHandle, WlanScan, WlanSetInterface, WlanSetProfile,
    dot11_BSS_type_infrastructure, dot11_radio_state_off, dot11_radio_state_on,
    wlan_connection_mode_profile, wlan_intf_opcode_radio_state,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
    CoUninitialize,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput,
    VIRTUAL_KEY, VK_MEDIA_NEXT_TRACK, VK_MEDIA_PLAY_PAUSE, VK_MEDIA_PREV_TRACK,
};
use windows::core::{GUID, HRESULT, Interface, PCWSTR};

use crate::ipc::{
    BluetoothDeviceInfo, ConnectivityInfo, EventBus, LyricLine, NowPlayingInfo, PowerMode,
    ShellEvent, VpnProfileInfo, WifiAuthType, WifiNetworkInfo,
};

use super::telemetry::{query_battery_status, query_connectivity_status};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub enum MediaSmtcCmd {
    PlayPause,
    Next,
    Prev,
    SeekTo(u64),
    ToggleShuffle,
    CycleRepeat,
    RefreshNow,
    SmtcSessionChanged,
    SmtcMediaChanged,
    SmtcEvent,
    LyricsFetched {
        key: (String, String),
        lyrics: Option<String>,
        synced_lyrics: Vec<LyricLine>,
    },
    ScanWifi,
    ConnectWifi {
        ssid: String,
        profile_name: String,
        password: Option<String>,
        auth_type: WifiAuthType,
    },
    DisconnectWifi,
    ToggleWifiRadio,
    ToggleBluetooth,
    ToggleAirplaneMode,
    ToggleVpn { name: String, connect: bool },
    SetPowerMode(PowerMode),
    ToggleEnergySaver,
    Shutdown,
}

/// Background MTA worker for Windows SMTC (Album Art + Lyrics), native WLAN scan,
/// Bluetooth, silent RAS VPN, and Windows Power Modes.
pub struct MediaSmtcService {
    tx: Option<Sender<MediaSmtcCmd>>,
    thread: Option<JoinHandle<()>>,
}

impl MediaSmtcService {
    pub fn start(bus: EventBus) -> Self {
        let (tx, rx) = bounded::<MediaSmtcCmd>(64);
        let worker_tx = tx.clone();
        let handle = thread::Builder::new()
            .name("hazeldeck-smtc".to_string())
            .spawn(move || smtc_worker_loop(bus, rx, worker_tx))
            .expect("failed to spawn SMTC worker");
        Self {
            tx: Some(tx),
            thread: Some(handle),
        }
    }

    pub fn send(&self, cmd: MediaSmtcCmd) {
        if let Some(tx) = &self.tx {
            let _ = tx.try_send(cmd);
        }
    }
}

impl Drop for MediaSmtcService {
    fn drop(&mut self) {
        if let Some(tx) = self.tx.take() {
            let _ = tx.try_send(MediaSmtcCmd::Shutdown);
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

const THUMB_RECHECK_DELAYS_MS: [u64; 5] = [250, 500, 900, 1500, 2500];

struct MediaCache {
    last_track_key: (String, String),
    thumbnail: Option<(u32, u32, Vec<u8>)>,
    thumbnail_hash: u64,
    prev_track_thumb_hash: u64,
    thumb_retries: u8,
    next_thumb_recheck: Option<Instant>,
    lyrics_cache: HashMap<(String, String), (Option<String>, Vec<LyricLine>)>,
    lyrics_in_flight: HashSet<(String, String)>,
}

impl MediaCache {
    fn new() -> Self {
        Self {
            last_track_key: (String::new(), String::new()),
            thumbnail: None,
            thumbnail_hash: 0,
            prev_track_thumb_hash: 0,
            thumb_retries: 0,
            next_thumb_recheck: None,
            lyrics_cache: HashMap::new(),
            lyrics_in_flight: HashSet::new(),
        }
    }

    fn clear_track(&mut self) {
        self.last_track_key = (String::new(), String::new());
        self.thumbnail = None;
        self.thumbnail_hash = 0;
        self.prev_track_thumb_hash = 0;
        self.thumb_retries = 0;
        self.next_thumb_recheck = None;
    }
}

fn hash_thumbnail(w: u32, h: u32, bgra: &[u8]) -> u64 {
    let mut hasher = DefaultHasher::new();
    w.hash(&mut hasher);
    h.hash(&mut hasher);
    bgra.hash(&mut hasher);
    let digest = hasher.finish();
    if digest == 0 { 1 } else { digest }
}

struct SessionSub {
    session: GlobalSystemMediaTransportControlsSession,
    media_token: Option<EventRegistrationToken>,
    playback_token: Option<EventRegistrationToken>,
    timeline_token: Option<EventRegistrationToken>,
}

impl SessionSub {
    fn attach(
        session: GlobalSystemMediaTransportControlsSession,
        tx: &Sender<MediaSmtcCmd>,
    ) -> Self {
        let tx_m = tx.clone();
        let media_token = session
            .MediaPropertiesChanged(&TypedEventHandler::<
                GlobalSystemMediaTransportControlsSession,
                MediaPropertiesChangedEventArgs,
            >::new(move |_, _| {
                let _ = tx_m.try_send(MediaSmtcCmd::SmtcMediaChanged);
                Ok(())
            }))
            .ok();

        let tx_p = tx.clone();
        let playback_token = session
            .PlaybackInfoChanged(&TypedEventHandler::<
                GlobalSystemMediaTransportControlsSession,
                PlaybackInfoChangedEventArgs,
            >::new(move |_, _| {
                let _ = tx_p.try_send(MediaSmtcCmd::SmtcEvent);
                Ok(())
            }))
            .ok();

        let tx_t = tx.clone();
        let timeline_token = session
            .TimelinePropertiesChanged(&TypedEventHandler::<
                GlobalSystemMediaTransportControlsSession,
                TimelinePropertiesChangedEventArgs,
            >::new(move |_, _| {
                let _ = tx_t.try_send(MediaSmtcCmd::SmtcEvent);
                Ok(())
            }))
            .ok();

        Self {
            session,
            media_token,
            playback_token,
            timeline_token,
        }
    }

    fn detach(self) {
        if let Some(tok) = self.media_token {
            let _ = self.session.RemoveMediaPropertiesChanged(tok);
        }
        if let Some(tok) = self.playback_token {
            let _ = self.session.RemovePlaybackInfoChanged(tok);
        }
        if let Some(tok) = self.timeline_token {
            let _ = self.session.RemoveTimelinePropertiesChanged(tok);
        }
    }
}

fn rebind_session_sub(
    mgr: &Option<GlobalSystemMediaTransportControlsSessionManager>,
    sub: &mut Option<SessionSub>,
    tx: &Sender<MediaSmtcCmd>,
) {
    let Some(m) = mgr.as_ref() else {
        if let Some(old) = sub.take() {
            old.detach();
        }
        return;
    };
    let next_session = m.GetCurrentSession().ok();
    match (sub.as_ref(), next_session) {
        (Some(cur), Some(next)) if cur.session == next => {
            // Same COM session object; keep existing subscriptions.
        }
        (_, Some(next)) => {
            if let Some(old) = sub.take() {
                old.detach();
            }
            *sub = Some(SessionSub::attach(next, tx));
        }
        (_, None) => {
            if let Some(old) = sub.take() {
                old.detach();
            }
        }
    }
}

fn smtc_worker_loop(bus: EventBus, rx: Receiver<MediaSmtcCmd>, self_tx: Sender<MediaSmtcCmd>) {
    let com_ok = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).is_ok() };
    let mgr = GlobalSystemMediaTransportControlsSessionManager::RequestAsync()
        .ok()
        .and_then(|op| op.get().ok());

    let mgr_token = mgr.as_ref().and_then(|m| {
        let tx_s = self_tx.clone();
        m.CurrentSessionChanged(&TypedEventHandler::<
            GlobalSystemMediaTransportControlsSessionManager,
            CurrentSessionChangedEventArgs,
        >::new(move |_, _| {
            let _ = tx_s.try_send(MediaSmtcCmd::SmtcSessionChanged);
            Ok(())
        }))
        .ok()
    });

    let mut session_sub: Option<SessionSub> = None;
    rebind_session_sub(&mgr, &mut session_sub, &self_tx);

    info!(
        smtc_ready = mgr.is_some(),
        smtc_push_events = mgr_token.is_some(),
        "SMTC & connectivity worker started"
    );

    let mut media_cache = MediaCache::new();
    let mut last_np = NowPlayingInfo::default();
    refresh_smtc(&mgr, &mut media_cache, &mut last_np, &bus, &self_tx, true);

    let mut last_conn = query_full_connectivity(false);
    bus.emit(ShellEvent::ConnectivityChanged(last_conn.clone()));

    let mut tick_count: u32 = 0;
    let mut last_periodic_tick = Instant::now();

    loop {
        let now = Instant::now();
        let periodic_rem = Duration::from_secs(3).saturating_sub(now.saturating_duration_since(last_periodic_tick));
        let wait = match media_cache.next_thumb_recheck {
            Some(due) => periodic_rem.min(due.saturating_duration_since(now)),
            None => periodic_rem,
        };
        match rx.recv_timeout(wait) {
            Ok(cmd) => match cmd {
                MediaSmtcCmd::Shutdown => break,
                MediaSmtcCmd::SmtcSessionChanged => {
                    rebind_session_sub(&mgr, &mut session_sub, &self_tx);
                    refresh_smtc(&mgr, &mut media_cache, &mut last_np, &bus, &self_tx, true);
                }
                MediaSmtcCmd::SmtcMediaChanged => {
                    refresh_smtc(&mgr, &mut media_cache, &mut last_np, &bus, &self_tx, true);
                }
                MediaSmtcCmd::SmtcEvent => {
                    refresh_smtc(&mgr, &mut media_cache, &mut last_np, &bus, &self_tx, false);
                }
                MediaSmtcCmd::LyricsFetched {
                    key,
                    lyrics,
                    synced_lyrics,
                } => {
                    media_cache.lyrics_in_flight.remove(&key);
                    if media_cache.lyrics_cache.len() >= 32 {
                        media_cache.lyrics_cache.clear();
                    }
                    media_cache
                        .lyrics_cache
                        .insert(key.clone(), (lyrics.clone(), synced_lyrics.clone()));
                    if key == media_cache.last_track_key
                        && (last_np.lyrics != lyrics || last_np.synced_lyrics != synced_lyrics)
                    {
                        last_np.lyrics = lyrics;
                        last_np.synced_lyrics = synced_lyrics;
                        bus.emit(ShellEvent::NowPlayingChanged(last_np.clone()));
                    }
                }
                MediaSmtcCmd::PlayPause => {
                    let ok = mgr
                        .as_ref()
                        .and_then(|m| m.GetCurrentSession().ok())
                        .and_then(|s| s.TryTogglePlayPauseAsync().ok())
                        .and_then(|op| op.get().ok())
                        .unwrap_or(false);
                    if !ok {
                        send_media_vk(VK_MEDIA_PLAY_PAUSE);
                    }
                    thread::sleep(Duration::from_millis(35));
                    refresh_smtc(&mgr, &mut media_cache, &mut last_np, &bus, &self_tx, false);
                }
                MediaSmtcCmd::Next => {
                    let ok = mgr
                        .as_ref()
                        .and_then(|m| m.GetCurrentSession().ok())
                        .and_then(|s| s.TrySkipNextAsync().ok())
                        .and_then(|op| op.get().ok())
                        .unwrap_or(false);
                    if !ok {
                        send_media_vk(VK_MEDIA_NEXT_TRACK);
                    }
                    thread::sleep(Duration::from_millis(50));
                    refresh_smtc(&mgr, &mut media_cache, &mut last_np, &bus, &self_tx, true);
                }
                MediaSmtcCmd::Prev => {
                    let ok = mgr
                        .as_ref()
                        .and_then(|m| m.GetCurrentSession().ok())
                        .and_then(|s| s.TrySkipPreviousAsync().ok())
                        .and_then(|op| op.get().ok())
                        .unwrap_or(false);
                    if !ok {
                        send_media_vk(VK_MEDIA_PREV_TRACK);
                    }
                    thread::sleep(Duration::from_millis(50));
                    refresh_smtc(&mgr, &mut media_cache, &mut last_np, &bus, &self_tx, true);
                }
                MediaSmtcCmd::SeekTo(pos_ms) => {
                    let pos_100ns = (pos_ms as i64).saturating_mul(10_000);
                    let _ = mgr
                        .as_ref()
                        .and_then(|m| m.GetCurrentSession().ok())
                        .and_then(|s| s.TryChangePlaybackPositionAsync(pos_100ns).ok())
                        .and_then(|op| op.get().ok());
                    thread::sleep(Duration::from_millis(35));
                    refresh_smtc(&mgr, &mut media_cache, &mut last_np, &bus, &self_tx, false);
                }
                MediaSmtcCmd::ToggleShuffle => {
                    let target = !last_np.shuffle_active;
                    let _ = mgr
                        .as_ref()
                        .and_then(|m| m.GetCurrentSession().ok())
                        .and_then(|s| s.TryChangeShuffleActiveAsync(target).ok())
                        .and_then(|op| op.get().ok());
                    thread::sleep(Duration::from_millis(35));
                    refresh_smtc(&mgr, &mut media_cache, &mut last_np, &bus, &self_tx, false);
                }
                MediaSmtcCmd::CycleRepeat => {
                    use windows::Media::MediaPlaybackAutoRepeatMode;
                    let next = match last_np.repeat_mode {
                        0 => MediaPlaybackAutoRepeatMode::List,
                        2 => MediaPlaybackAutoRepeatMode::Track,
                        _ => MediaPlaybackAutoRepeatMode::None,
                    };
                    let _ = mgr
                        .as_ref()
                        .and_then(|m| m.GetCurrentSession().ok())
                        .and_then(|s| s.TryChangeAutoRepeatModeAsync(next).ok())
                        .and_then(|op| op.get().ok());
                    thread::sleep(Duration::from_millis(35));
                    refresh_smtc(&mgr, &mut media_cache, &mut last_np, &bus, &self_tx, false);
                }
                MediaSmtcCmd::RefreshNow => {
                    rebind_session_sub(&mgr, &mut session_sub, &self_tx);
                    refresh_smtc(&mgr, &mut media_cache, &mut last_np, &bus, &self_tx, true);
                    let conn = query_full_connectivity(true);
                    if conn != last_conn {
                        last_conn = conn.clone();
                        bus.emit(ShellEvent::ConnectivityChanged(conn));
                    }
                }
                MediaSmtcCmd::ScanWifi => {
                    let conn = query_full_connectivity(true);
                    last_conn = conn.clone();
                    bus.emit(ShellEvent::ConnectivityChanged(conn));
                }
                MediaSmtcCmd::ConnectWifi {
                    ssid,
                    profile_name,
                    password,
                    auth_type,
                } => {
                    info!(ssid = %ssid, has_pw = password.is_some(), "connecting to Wi-Fi natively via Win32 WLAN");
                    let err_msg = wlan_connect_native(&ssid, &profile_name, password.as_deref(), auth_type).err();
                    let mut conn = query_full_connectivity(true);
                    conn.wifi_status_msg = err_msg;
                    last_conn = conn.clone();
                    bus.emit(ShellEvent::ConnectivityChanged(conn));
                }
                MediaSmtcCmd::DisconnectWifi => {
                    info!("disconnecting Wi-Fi natively via Win32 WLAN");
                    wlan_disconnect_native();
                    thread::sleep(Duration::from_millis(250));
                    let conn = query_full_connectivity(true);
                    last_conn = conn.clone();
                    bus.emit(ShellEvent::ConnectivityChanged(conn));
                }
                MediaSmtcCmd::ToggleWifiRadio => {
                    let turn_on = !last_conn.wifi_radio_on;
                    info!(turn_on, "toggling Wi-Fi radio natively via WinRT");
                    set_radio_kind_native(RadioKind::WiFi, turn_on);
                    thread::sleep(Duration::from_millis(120));
                    let conn = query_full_connectivity(turn_on);
                    last_conn = conn.clone();
                    bus.emit(ShellEvent::ConnectivityChanged(conn));
                }
                MediaSmtcCmd::ToggleBluetooth => {
                    let turn_on = !last_conn.bluetooth_on;
                    info!(turn_on, "toggling Bluetooth radio natively via WinRT");
                    set_radio_kind_native(RadioKind::Bluetooth, turn_on);
                    thread::sleep(Duration::from_millis(120));
                    let conn = query_full_connectivity(true);
                    last_conn = conn.clone();
                    bus.emit(ShellEvent::ConnectivityChanged(conn));
                }
                MediaSmtcCmd::ToggleAirplaneMode => {
                    let currently_on =
                        query_system_airplane_mode().unwrap_or(last_conn.airplane_mode);
                    let enable_airplane = !currently_on;
                    info!(
                        enable_airplane,
                        "toggling Windows system Airplane Mode via IRadioManager"
                    );
                    if !set_system_airplane_mode(enable_airplane) {
                        warn!("IRadioManager::SetSystemRadioState failed; falling back to per-radio toggle");
                        set_airplane_radios_native(enable_airplane);
                    }
                    thread::sleep(Duration::from_millis(250));
                    let conn = query_full_connectivity(!enable_airplane);
                    last_conn = conn.clone();
                    bus.emit(ShellEvent::ConnectivityChanged(conn));
                }
                MediaSmtcCmd::ToggleVpn { name, connect } => {
                    info!(vpn = %name, connect, "toggling VPN profile silently via Win32 RAS");
                    if connect {
                        if let Err(code) = silent_ras_connect(&name) {
                            warn!(vpn = %name, ras_error = code, "RasDialW failed");
                        }
                    } else {
                        silent_ras_disconnect(&name);
                    }
                    let conn = query_full_connectivity(true);
                    last_conn = conn.clone();
                    bus.emit(ShellEvent::ConnectivityChanged(conn));
                }
                MediaSmtcCmd::SetPowerMode(mode) => {
                    info!(?mode, "applying Windows power mode");
                    apply_power_mode(mode);
                    bus.emit(ShellEvent::Ui(crate::ipc::UiAction::RefreshPowerState));
                }
                MediaSmtcCmd::ToggleEnergySaver => {
                    let cur = query_battery_status();
                    let enable = !cur.energy_saver;
                    info!(enable, ac_plugged = cur.ac_plugged, percent = cur.percent, "toggling Windows Energy Saver");
                    let dc_thresh = if enable {
                        "100"
                    } else if cur.percent <= 20 {
                        "0"
                    } else {
                        "20"
                    };
                    let ac_thresh = if enable { "100" } else { "0" };
                    let _ = run_hidden(
                        "powercfg",
                        &["/setdcvalueindex", "SCHEME_CURRENT", "SUB_ENERGYSAVER", "ESBATTTHRESHOLD", dc_thresh],
                    );
                    let _ = run_hidden(
                        "powercfg",
                        &["/setacvalueindex", "SCHEME_CURRENT", "SUB_ENERGYSAVER", "ESBATTTHRESHOLD", ac_thresh],
                    );
                    let _ = run_hidden("powercfg", &["/setactive", "SCHEME_CURRENT"]);
                    // Give Windows power service a moment to update SystemStatusFlag before UI sync.
                    std::thread::sleep(Duration::from_millis(120));
                    bus.emit(ShellEvent::Ui(crate::ipc::UiAction::RefreshPowerState));
                }
            },
            Err(crossbeam_channel::RecvTimeoutError::Timeout) => {
                let now = Instant::now();
                let thumb_due = media_cache
                    .next_thumb_recheck
                    .map(|due| now >= due)
                    .unwrap_or(false);
                let periodic_due = now.saturating_duration_since(last_periodic_tick) >= Duration::from_secs(3);

                if thumb_due {
                    media_cache.next_thumb_recheck = None;
                    media_cache.thumb_retries = media_cache.thumb_retries.saturating_add(1);
                    refresh_smtc(&mgr, &mut media_cache, &mut last_np, &bus, &self_tx, true);
                }

                if periodic_due {
                    last_periodic_tick = now;
                    rebind_session_sub(&mgr, &mut session_sub, &self_tx);
                    if !thumb_due {
                        refresh_smtc(&mgr, &mut media_cache, &mut last_np, &bus, &self_tx, false);
                    }
                    tick_count = tick_count.wrapping_add(1);
                    if tick_count.is_multiple_of(5) {
                        let base = query_connectivity_status();
                        let radios = query_radios_native();
                        let wifi_radio_changed = radios
                            .as_ref()
                            .map(|r| r.wifi_on != last_conn.wifi_radio_on)
                            .unwrap_or(false);
                        let bt_changed = radios
                            .as_ref()
                            .map(|r| r.bt_on != last_conn.bluetooth_on)
                            .unwrap_or(base.bluetooth_on != last_conn.bluetooth_on);
                        let ap_changed = query_system_airplane_mode()
                            .map(|ap| ap != last_conn.airplane_mode)
                            .unwrap_or(base.airplane_mode != last_conn.airplane_mode);
                        if base.wifi_connected != last_conn.wifi_connected
                            || wifi_radio_changed
                            || bt_changed
                            || base.vpn_connected != last_conn.vpn_connected
                            || ap_changed
                        {
                            let conn = query_full_connectivity(false);
                            last_conn = conn.clone();
                            bus.emit(ShellEvent::ConnectivityChanged(conn));
                        }
                    }
                }
            }
            Err(crossbeam_channel::RecvTimeoutError::Disconnected) => break,
        }
    }

    if let Some(old) = session_sub.take() {
        old.detach();
    }
    if let (Some(m), Some(tok)) = (mgr.as_ref(), mgr_token) {
        let _ = m.RemoveCurrentSessionChanged(tok);
    }

    if com_ok {
        unsafe { CoUninitialize() };
    }
    debug!("SMTC worker stopped");
}

const GUID_SCHEME_POWER_SAVER: windows::core::GUID =
    windows::core::GUID::from_u128(0xa1841308_3541_4fab_bc81_f71556f20b4a);
const GUID_SCHEME_BALANCED: windows::core::GUID =
    windows::core::GUID::from_u128(0x381b4222_f694_41f0_9685_ff5bb260df2e);
const GUID_SCHEME_HIGH_PERF: windows::core::GUID =
    windows::core::GUID::from_u128(0x8c5e7fda_e8bf_4a96_9a85_a6e23a8c635c);
const GUID_SCHEME_ULTIMATE_PERF: windows::core::GUID =
    windows::core::GUID::from_u128(0xe9a42b02_d5df_448d_aa00_03f14749eb61);

const GUID_OVERLAY_POWER_SAVER: windows::core::GUID =
    windows::core::GUID::from_u128(0x961cc777_2547_4f9d_8174_7d86181b8a7a);
const GUID_OVERLAY_BALANCED: windows::core::GUID = windows::core::GUID::from_u128(0);
const GUID_OVERLAY_HIGH_PERF: windows::core::GUID =
    windows::core::GUID::from_u128(0xded574b5_45a0_4f42_8737_46345c09c238);

fn query_active_base_scheme() -> Option<windows::core::GUID> {
    type GetActiveSchemeFn =
        unsafe extern "system" fn(*const std::ffi::c_void, *mut *mut windows::core::GUID) -> u32;
    unsafe {
        let hmod =
            windows::Win32::System::LibraryLoader::LoadLibraryW(windows::core::w!("powrprof.dll"))
                .ok()?;
        let res = windows::Win32::System::LibraryLoader::GetProcAddress(
            hmod,
            windows::core::s!("PowerGetActiveScheme"),
        )
        .and_then(|proc_fn| {
            let func: GetActiveSchemeFn = std::mem::transmute(proc_fn);
            let mut ptr: *mut windows::core::GUID = std::ptr::null_mut();
            if func(std::ptr::null(), &mut ptr) == 0 && !ptr.is_null() {
                let g = *ptr;
                let _ = windows::Win32::Foundation::LocalFree(
                    windows::Win32::Foundation::HLOCAL(ptr.cast()),
                );
                Some(g)
            } else {
                None
            }
        });
        let _ = windows::Win32::Foundation::FreeLibrary(hmod);
        res
    }
}

/// Queries the active Windows 11 Power Mode.
/// Inspects the active classic base power scheme first (since Windows 11 ignores overlay
/// schemes whenever the base plan isn't `Balanced`), then reads `PowerGetActualOverlayScheme`.
pub fn query_active_power_mode() -> PowerMode {
    if let Some(base) = query_active_base_scheme() {
        if base == GUID_SCHEME_POWER_SAVER {
            return PowerMode::PowerSaver;
        }
        if base == GUID_SCHEME_HIGH_PERF || base == GUID_SCHEME_ULTIMATE_PERF {
            return PowerMode::HighPerformance;
        }
        if base != GUID_SCHEME_BALANCED {
            // Custom OEM scheme (e.g. "Ultimate" / vendor performance plan): inspect friendly name.
            if let Some(out) = run_hidden("powercfg", &["/getactivescheme"]) {
                let lower = out.to_ascii_lowercase();
                if lower.contains("power saver") || lower.contains("eco") {
                    return PowerMode::PowerSaver;
                }
                if lower.contains("high performance")
                    || lower.contains("ultimate")
                    || lower.contains("turbo")
                    || lower.contains("gaming")
                {
                    return PowerMode::HighPerformance;
                }
            }
        }
    }

    type GetActualOverlayFn = unsafe extern "system" fn(*mut windows::core::GUID) -> u32;
    unsafe {
        if let Ok(hmod) = windows::Win32::System::LibraryLoader::LoadLibraryW(windows::core::w!("powrprof.dll")) {
            let res = windows::Win32::System::LibraryLoader::GetProcAddress(
                hmod,
                windows::core::s!("PowerGetActualOverlayScheme"),
            )
            .and_then(|proc_fn| {
                let func: GetActualOverlayFn = std::mem::transmute(proc_fn);
                let mut guid = windows::core::GUID::zeroed();
                if func(&mut guid) == 0 {
                    Some(guid)
                } else {
                    None
                }
            });
            let _ = windows::Win32::Foundation::FreeLibrary(hmod);
            if let Some(g) = res {
                if g == GUID_OVERLAY_POWER_SAVER {
                    return PowerMode::PowerSaver;
                } else if g == GUID_OVERLAY_HIGH_PERF {
                    return PowerMode::HighPerformance;
                } else {
                    return PowerMode::Balanced;
                }
            }
        }
    }

    if let Some(out) = run_hidden("powercfg", &["/getactivescheme"]) {
        let lower = out.to_ascii_lowercase();
        if lower.contains("a1841308-3541-4fab-bc81-f71556f20b4a") {
            return PowerMode::PowerSaver;
        }
        if lower.contains("8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c")
            || lower.contains("ultimate")
        {
            return PowerMode::HighPerformance;
        }
    }
    PowerMode::Balanced
}

fn apply_power_mode(mode: PowerMode) {
    type SetActiveSchemeFn =
        unsafe extern "system" fn(*const std::ffi::c_void, *const windows::core::GUID) -> u32;
    type SetActiveOverlayFn = unsafe extern "system" fn(*const windows::core::GUID) -> u32;
    let (overlay_guid, scheme_guid) = match mode {
        PowerMode::PowerSaver => (
            GUID_OVERLAY_POWER_SAVER,
            "a1841308-3541-4fab-bc81-f71556f20b4a",
        ),
        PowerMode::Balanced => (
            GUID_OVERLAY_BALANCED,
            "381b4222-f694-41f0-9685-ff5bb260df2e",
        ),
        PowerMode::HighPerformance => (
            GUID_OVERLAY_HIGH_PERF,
            "8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c",
        ),
    };

    // Windows 11 Power Mode overlays ONLY take effect when the active base power plan is
    // `Balanced` (`381b4222-...`). Switch base plan to Balanced first if needed.
    let mut overlay_ok = false;
    unsafe {
        if let Ok(hmod) = windows::Win32::System::LibraryLoader::LoadLibraryW(windows::core::w!("powrprof.dll")) {
            if query_active_base_scheme() != Some(GUID_SCHEME_BALANCED) {
                if let Some(proc_fn) = windows::Win32::System::LibraryLoader::GetProcAddress(
                    hmod,
                    windows::core::s!("PowerSetActiveScheme"),
                ) {
                    let set_scheme: SetActiveSchemeFn = std::mem::transmute(proc_fn);
                    let code = set_scheme(std::ptr::null(), &GUID_SCHEME_BALANCED);
                    if code == 0 {
                        info!("switched base Windows power plan to Balanced for Power Mode overlay");
                    } else {
                        warn!(code, "PowerSetActiveScheme(Balanced) returned non-zero");
                    }
                }
            }
            if let Some(proc_fn) = windows::Win32::System::LibraryLoader::GetProcAddress(
                hmod,
                windows::core::s!("PowerSetActiveOverlayScheme"),
            ) {
                let func: SetActiveOverlayFn = std::mem::transmute(proc_fn);
                let code = func(&overlay_guid);
                if code == 0 {
                    overlay_ok = true;
                    info!(?mode, "applied Windows Power Mode via PowerSetActiveOverlayScheme");
                } else {
                    warn!(?mode, code, "PowerSetActiveOverlayScheme returned non-zero");
                }
            }
            let _ = windows::Win32::Foundation::FreeLibrary(hmod);
        }
    }

    // Fallback for classic desktop power plans (or systems without overlay schemes).
    if !overlay_ok {
        let _ = run_hidden("powercfg", &["/setactive", scheme_guid]);
    }
}

fn run_hidden(program: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(program)
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()?;
    Some(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn query_full_connectivity(include_scan: bool) -> ConnectivityInfo {
    let mut info = query_connectivity_status();

    if let Some(rs) = query_radios_native() {
        if rs.has_wifi {
            info.wifi_radio_on = rs.wifi_on;
            if !rs.wifi_on {
                info.wifi_connected = false;
                info.wifi_ssid.clear();
                info.wifi_signal = 0;
            }
        }
        if rs.has_bt {
            info.bluetooth_on = rs.bt_on;
        }
    }
    if let Some(ap) = query_system_airplane_mode() {
        info.airplane_mode = ap;
    }

    if info.wifi_radio_on {
        if let Some(iface_out) = run_hidden("netsh", &["wlan", "show", "interfaces"]) {
            for line in iface_out.lines() {
                let trimmed = line.trim();
                if let Some((k, v)) = trimmed.split_once(':') {
                    let key = k.trim();
                    let val = v.trim();
                    if key.eq_ignore_ascii_case("State") {
                        if val.eq_ignore_ascii_case("connected") {
                            info.wifi_connected = true;
                        } else if val.eq_ignore_ascii_case("disconnected") {
                            info.wifi_connected = false;
                        }
                    } else if key.eq_ignore_ascii_case("SSID") && !val.is_empty() {
                        info.wifi_ssid = val.to_string();
                    } else if key.eq_ignore_ascii_case("Signal") {
                        if let Ok(pct) = val.trim_end_matches('%').trim().parse::<u8>() {
                            info.wifi_signal = pct.min(100);
                        }
                    }
                }
            }
        }
    }

    if include_scan {
        if info.wifi_radio_on {
            let (networks, location_blocked) = scan_wifi_networks_native(&info.wifi_ssid);
            info.wifi_networks = networks;
            info.wifi_location_blocked = location_blocked;
        } else {
            info.wifi_networks.clear();
            info.wifi_location_blocked = false;
        }
        info.bluetooth_devices = query_bluetooth_devices();
        info.vpn_profiles = query_vpn_profiles();
        info.vpn_connected = info.vpn_profiles.iter().any(|v| v.connected);
    }

    info
}

/// Native Win32 WLAN API scan (`WlanScan` + `WlanGetAvailableNetworkList` + `WlanGetProfileList`).
/// Triggers an active adapter scan AND includes saved Wi-Fi profiles even when Windows 11
/// Location Services restricts unconfigured BSSID scanning.
fn scan_wifi_networks_native(current_ssid: &str) -> (Vec<WifiNetworkInfo>, bool) {
    let mut map: HashMap<String, WifiNetworkInfo> = HashMap::new();
    let mut location_blocked = false;

    let mut negotiated = 0u32;
    let mut client = windows::Win32::Foundation::HANDLE::default();
    if unsafe { WlanOpenHandle(2, None, &mut negotiated, &mut client) } != 0 {
        return (Vec::new(), false);
    }

    let mut if_list_ptr: *mut WLAN_INTERFACE_INFO_LIST = std::ptr::null_mut();
    if unsafe { WlanEnumInterfaces(client, None, &mut if_list_ptr) } == 0 && !if_list_ptr.is_null()
    {
        let if_count = unsafe { (*if_list_ptr).dwNumberOfItems } as usize;
        let if_slice = unsafe {
            std::slice::from_raw_parts((*if_list_ptr).InterfaceInfo.as_ptr(), if_count)
        };

        for iface in if_slice {
            let guid = iface.InterfaceGuid;
            // Trigger fresh active scan on the Wi-Fi adapter
            unsafe {
                let _ = WlanScan(client, &guid, None, None, None);
            }

            // 1. Live visible networks
            let mut net_list_ptr: *mut WLAN_AVAILABLE_NETWORK_LIST = std::ptr::null_mut();
            let rc = unsafe {
                WlanGetAvailableNetworkList(client, &guid, 0, None, &mut net_list_ptr)
            };
            if rc == 5 {
                location_blocked = true;
            } else if rc == 0 && !net_list_ptr.is_null() {
                let count = unsafe { (*net_list_ptr).dwNumberOfItems } as usize;
                let nets = unsafe {
                    std::slice::from_raw_parts((*net_list_ptr).Network.as_ptr(), count)
                };
                for n in nets {
                    let len = (n.dot11Ssid.uSSIDLength as usize).min(n.dot11Ssid.ucSSID.len());
                    let ssid = String::from_utf8_lossy(&n.dot11Ssid.ucSSID[..len])
                        .trim()
                        .to_string();
                    if ssid.is_empty() {
                        continue;
                    }
                    let connected = (n.dwFlags & WLAN_AVAILABLE_NETWORK_CONNECTED) != 0
                        || (!current_ssid.is_empty() && ssid.eq_ignore_ascii_case(current_ssid));
                    let sig = n.wlanSignalQuality.min(100) as u8;
                    let secured = n.bSecurityEnabled.as_bool();
                    let prof_len = n
                        .strProfileName
                        .iter()
                        .position(|&c| c == 0)
                        .unwrap_or(n.strProfileName.len());
                    let prof_name = String::from_utf16_lossy(&n.strProfileName[..prof_len])
                        .trim()
                        .to_string();
                    let saved = !prof_name.is_empty();
                    let auth_type = if !secured || n.dot11DefaultAuthAlgorithm == DOT11_AUTH_ALGO_80211_OPEN {
                        WifiAuthType::Open
                    } else if n.dot11DefaultAuthAlgorithm == DOT11_AUTH_ALGO_WPA3_SAE
                        || n.dot11DefaultAuthAlgorithm == DOT11_AUTH_ALGO_WPA3
                    {
                        WifiAuthType::Wpa3Sae
                    } else if n.dot11DefaultAuthAlgorithm == DOT11_AUTH_ALGO_WPA_PSK
                        || n.dot11DefaultAuthAlgorithm == DOT11_AUTH_ALGO_WPA
                    {
                        WifiAuthType::WpaPsk
                    } else {
                        WifiAuthType::Wpa2Psk
                    };
                    let entry = map.entry(ssid.clone()).or_insert_with(|| WifiNetworkInfo {
                        ssid,
                        profile_name: prof_name.clone(),
                        signal: sig,
                        secured,
                        saved,
                        connected,
                        auth_type,
                    });
                    entry.signal = entry.signal.max(sig);
                    entry.connected |= connected;
                    if saved && !entry.saved {
                        entry.saved = true;
                        entry.profile_name = prof_name;
                    }
                }
                unsafe {
                    WlanFreeMemory(net_list_ptr as *const _);
                }
            }

            // 2. Saved Wi-Fi profiles (always accessible even when Windows 11 Location is Off)
            let mut prof_list_ptr: *mut WLAN_PROFILE_INFO_LIST = std::ptr::null_mut();
            if unsafe { WlanGetProfileList(client, &guid, None, &mut prof_list_ptr) } == 0
                && !prof_list_ptr.is_null()
            {
                let count = unsafe { (*prof_list_ptr).dwNumberOfItems } as usize;
                let profs = unsafe {
                    std::slice::from_raw_parts((*prof_list_ptr).ProfileInfo.as_ptr(), count)
                };
                for p in profs {
                    let len = p
                        .strProfileName
                        .iter()
                        .position(|&c| c == 0)
                        .unwrap_or(p.strProfileName.len());
                    let ssid = String::from_utf16_lossy(&p.strProfileName[..len])
                        .trim()
                        .to_string();
                    if ssid.is_empty() {
                        continue;
                    }
                    let connected =
                        !current_ssid.is_empty() && ssid.eq_ignore_ascii_case(current_ssid);
                    let entry = map.entry(ssid.clone()).or_insert_with(|| WifiNetworkInfo {
                        ssid: ssid.clone(),
                        profile_name: ssid.clone(),
                        signal: 0,
                        secured: true,
                        saved: true,
                        connected,
                        auth_type: WifiAuthType::Wpa2Psk,
                    });
                    entry.saved = true;
                    if entry.profile_name.is_empty() {
                        entry.profile_name = ssid;
                    }
                }
                unsafe {
                    WlanFreeMemory(prof_list_ptr as *const _);
                }
            }
        }
        unsafe {
            WlanFreeMemory(if_list_ptr as *const _);
        }
    }

    unsafe {
        let _ = WlanCloseHandle(client, None);
    }

    let mut list: Vec<WifiNetworkInfo> = map.into_values().collect();
    list.sort_by(|a, b| {
        b.connected
            .cmp(&a.connected)
            .then_with(|| b.signal.cmp(&a.signal))
            .then_with(|| a.ssid.cmp(&b.ssid))
    });
    list.truncate(50);
    (list, location_blocked)
}

fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(c),
        }
    }
    out
}

fn ssid_to_hex(ssid: &str) -> String {
    let mut out = String::with_capacity(ssid.len() * 2);
    for b in ssid.as_bytes() {
        out.push_str(&format!("{b:02X}"));
    }
    out
}

fn build_wlan_profile_xml(ssid: &str, password: Option<&str>, auth_type: WifiAuthType) -> String {
    let name_esc = xml_escape(ssid);
    let hex = ssid_to_hex(ssid);
    let security_xml = match (password, auth_type) {
        (None, _) | (_, WifiAuthType::Open) => {
            "<authEncryption><authentication>open</authentication><encryption>none</encryption><useOneX>false</useOneX></authEncryption>".to_string()
        }
        (Some(pw), auth) => {
            let (auth_str, enc_str) = match auth {
                WifiAuthType::Wpa3Sae => ("WPA3SAE", "AES"),
                WifiAuthType::WpaPsk => ("WPAPSK", "TKIP"),
                _ => ("WPA2PSK", "AES"),
            };
            let pw_esc = xml_escape(pw);
            format!(
                "<authEncryption><authentication>{auth_str}</authentication><encryption>{enc_str}</encryption><useOneX>false</useOneX></authEncryption>\
                 <sharedKey><keyType>passPhrase</keyType><protected>false</protected><keyMaterial>{pw_esc}</keyMaterial></sharedKey>"
            )
        }
    };

    format!(
        "<?xml version=\"1.0\"?>\
         <WLANProfile xmlns=\"http://www.microsoft.com/networking/WLAN/profile/v1\">\
         <name>{name_esc}</name>\
         <SSIDConfig><SSID><hex>{hex}</hex><name>{name_esc}</name></SSID></SSIDConfig>\
         <connectionType>ESS</connectionType>\
         <connectionMode>auto</connectionMode>\
         <MSM><security>{security_xml}</security></MSM>\
         </WLANProfile>"
    )
}

fn wlan_disconnect_native() {
    let mut negotiated = 0u32;
    let mut client = windows::Win32::Foundation::HANDLE::default();
    if unsafe { WlanOpenHandle(2, None, &mut negotiated, &mut client) } != 0 {
        return;
    }
    let mut if_list_ptr: *mut WLAN_INTERFACE_INFO_LIST = std::ptr::null_mut();
    if unsafe { WlanEnumInterfaces(client, None, &mut if_list_ptr) } == 0 && !if_list_ptr.is_null()
    {
        let if_count = unsafe { (*if_list_ptr).dwNumberOfItems } as usize;
        let if_slice = unsafe {
            std::slice::from_raw_parts((*if_list_ptr).InterfaceInfo.as_ptr(), if_count)
        };
        for iface in if_slice {
            let guid = iface.InterfaceGuid;
            unsafe {
                let _ = WlanDisconnect(client, &guid, None);
            }
        }
        unsafe {
            WlanFreeMemory(if_list_ptr as *const _);
        }
    }
    unsafe {
        let _ = WlanCloseHandle(client, None);
    }
}

fn wlan_connect_native(
    ssid: &str,
    profile_name: &str,
    password: Option<&str>,
    auth_type: WifiAuthType,
) -> Result<(), String> {
    let mut negotiated = 0u32;
    let mut client = windows::Win32::Foundation::HANDLE::default();
    let rc = unsafe { WlanOpenHandle(2, None, &mut negotiated, &mut client) };
    if rc != 0 {
        return Err(format!("Wi-Fi service unavailable ({rc})"));
    }

    let mut if_list_ptr: *mut WLAN_INTERFACE_INFO_LIST = std::ptr::null_mut();
    let enum_rc = unsafe { WlanEnumInterfaces(client, None, &mut if_list_ptr) };
    if enum_rc != 0 || if_list_ptr.is_null() {
        unsafe {
            let _ = WlanCloseHandle(client, None);
        }
        return Err("No Wi-Fi adapter found".to_string());
    }

    let if_count = unsafe { (*if_list_ptr).dwNumberOfItems } as usize;
    let guid = if if_count > 0 {
        Some(unsafe { (*(*if_list_ptr).InterfaceInfo.as_ptr()).InterfaceGuid })
    } else {
        None
    };
    unsafe {
        WlanFreeMemory(if_list_ptr as *const _);
    }

    let Some(guid) = guid else {
        unsafe {
            let _ = WlanCloseHandle(client, None);
        }
        return Err("No Wi-Fi adapter found".to_string());
    };

    let created_new_profile = password.is_some() || profile_name.is_empty();
    let effective_profile = if !profile_name.is_empty() && password.is_none() {
        profile_name.to_string()
    } else {
        ssid.to_string()
    };

    if created_new_profile {
        let xml = build_wlan_profile_xml(ssid, password, auth_type);
        let mut xml_w: Vec<u16> = xml.encode_utf16().chain(std::iter::once(0)).collect();
        let mut reason: u32 = 0;
        let mut set_rc = unsafe {
            WlanSetProfile(
                client,
                &guid,
                0,
                PCWSTR(xml_w.as_ptr()),
                PCWSTR::null(),
                true,
                None,
                &mut reason,
            )
        };
        // Many routers advertise WPA3/WPA2 transition mode; fall back to WPA2PSK if WPA3SAE profile fails.
        if set_rc != 0 && auth_type == WifiAuthType::Wpa3Sae {
            let fallback_xml = build_wlan_profile_xml(ssid, password, WifiAuthType::Wpa2Psk);
            xml_w = fallback_xml.encode_utf16().chain(std::iter::once(0)).collect();
            set_rc = unsafe {
                WlanSetProfile(
                    client,
                    &guid,
                    0,
                    PCWSTR(xml_w.as_ptr()),
                    PCWSTR::null(),
                    true,
                    None,
                    &mut reason,
                )
            };
        }
        if set_rc != 0 {
            warn!(ssid = %ssid, set_rc, reason, "WlanSetProfile failed");
            unsafe {
                let _ = WlanCloseHandle(client, None);
            }
            return Err("Invalid security key format".to_string());
        }
    }

    let prof_w: Vec<u16> = effective_profile
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let params = WLAN_CONNECTION_PARAMETERS {
        wlanConnectionMode: wlan_connection_mode_profile,
        strProfile: PCWSTR(prof_w.as_ptr()),
        pDot11Ssid: std::ptr::null_mut(),
        pDesiredBssidList: std::ptr::null_mut(),
        dot11BssType: dot11_BSS_type_infrastructure,
        dwFlags: 0,
    };

    let conn_rc = unsafe { WlanConnect(client, &guid, &params, None) };
    if conn_rc != 0 {
        warn!(ssid = %ssid, conn_rc, "WlanConnect failed");
        if created_new_profile && password.is_some() {
            unsafe {
                let _ = WlanDeleteProfile(client, &guid, PCWSTR(prof_w.as_ptr()), None);
            }
        }
        unsafe {
            let _ = WlanCloseHandle(client, None);
        }
        return Err(format!("Could not connect (error {conn_rc})"));
    }

    // Wait up to ~5s for association to complete so the UI shows accurate Connected/Failed state.
    let mut connected_ok = false;
    for _ in 0..12 {
        thread::sleep(Duration::from_millis(400));
        if let Some(out) = run_hidden("netsh", &["wlan", "show", "interfaces"]) {
            let mut is_conn = false;
            let mut cur_ssid = String::new();
            for line in out.lines() {
                if let Some((k, v)) = line.trim().split_once(':') {
                    let key = k.trim();
                    let val = v.trim();
                    if key.eq_ignore_ascii_case("State") && val.eq_ignore_ascii_case("connected") {
                        is_conn = true;
                    } else if key.eq_ignore_ascii_case("SSID") && !val.is_empty() {
                        cur_ssid = val.to_string();
                    }
                }
            }
            if is_conn && cur_ssid.eq_ignore_ascii_case(ssid) {
                connected_ok = true;
                break;
            }
        }
    }

    if !connected_ok && created_new_profile && password.is_some() {
        // Don't leave a broken profile with a wrong password saved in Windows.
        unsafe {
            let _ = WlanDeleteProfile(client, &guid, PCWSTR(prof_w.as_ptr()), None);
        }
        unsafe {
            let _ = WlanCloseHandle(client, None);
        }
        return Err("Couldn't connect — check password".to_string());
    }

    unsafe {
        let _ = WlanCloseHandle(client, None);
    }
    if connected_ok {
        Ok(())
    } else {
        Err("Connection timed out".to_string())
    }
}

fn query_bluetooth_devices() -> Vec<BluetoothDeviceInfo> {
    let mut devices = Vec::new();
    let params = BLUETOOTH_DEVICE_SEARCH_PARAMS {
        dwSize: size_of::<BLUETOOTH_DEVICE_SEARCH_PARAMS>() as u32,
        fReturnAuthenticated: BOOL::from(true),
        fReturnRemembered: BOOL::from(true),
        fReturnUnknown: BOOL::from(false),
        fReturnConnected: BOOL::from(true),
        fIssueInquiry: BOOL::from(false),
        cTimeoutMultiplier: 0,
        hRadio: Default::default(),
    };
    let mut info = BLUETOOTH_DEVICE_INFO {
        dwSize: size_of::<BLUETOOTH_DEVICE_INFO>() as u32,
        ..Default::default()
    };

    unsafe {
        if let Ok(find) = BluetoothFindFirstDevice(&params, &mut info) {
            loop {
                let len = info
                    .szName
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(info.szName.len());
                let name = String::from_utf16_lossy(&info.szName[..len]).trim().to_string();
                if !name.is_empty() {
                    devices.push(BluetoothDeviceInfo {
                        name,
                        connected: info.fConnected.as_bool(),
                    });
                }
                if BluetoothFindNextDevice(find, &mut info).is_err() || devices.len() >= 6 {
                    break;
                }
            }
            let _ = BluetoothFindDeviceClose(find);
        }
    }

    devices.sort_by(|a, b| b.connected.cmp(&a.connected).then_with(|| a.name.cmp(&b.name)));
    devices
}

fn silent_ras_connect(entry_name: &str) -> Result<(), u32> {
    let mut params = RASDIALPARAMSW {
        dwSize: size_of::<RASDIALPARAMSW>() as u32,
        ..Default::default()
    };
    let wide: Vec<u16> = entry_name.encode_utf16().collect();
    let copy_len = wide.len().min(params.szEntryName.len().saturating_sub(1));
    params.szEntryName[..copy_len].copy_from_slice(&wide[..copy_len]);

    let mut got_password = BOOL::from(false);
    unsafe {
        let _ = RasGetEntryDialParamsW(PCWSTR::null(), &mut params, &mut got_password);
    }

    let mut hconn = HRASCONN::default();
    let rc = unsafe { RasDialW(None, PCWSTR::null(), &params, 0, None, &mut hconn) };
    if rc == 0 {
        Ok(())
    } else {
        if !hconn.is_invalid() {
            unsafe {
                let _ = RasHangUpW(hconn);
            }
        }
        Err(rc)
    }
}

fn silent_ras_disconnect(entry_name: &str) {
    let mut conns = vec![RASCONNW::default(); 8];
    conns[0].dwSize = size_of::<RASCONNW>() as u32;
    let mut cb = (conns.len() * size_of::<RASCONNW>()) as u32;
    let mut count: u32 = 0;
    let rc = unsafe { RasEnumConnectionsW(Some(conns.as_mut_ptr()), &mut cb, &mut count) };
    if rc == 0 {
        for c in conns.iter().take(count as usize) {
            let len = c
                .szEntryName
                .iter()
                .position(|&ch| ch == 0)
                .unwrap_or(c.szEntryName.len());
            let name = String::from_utf16_lossy(&c.szEntryName[..len]);
            let hconn = c.hrasconn;
            if name.eq_ignore_ascii_case(entry_name) && !hconn.is_invalid() {
                unsafe {
                    let _ = RasHangUpW(hconn);
                }
            }
        }
    }
}

fn active_ras_connection_names() -> Vec<String> {
    let mut conns = vec![RASCONNW::default(); 8];
    conns[0].dwSize = size_of::<RASCONNW>() as u32;
    let mut cb = (conns.len() * size_of::<RASCONNW>()) as u32;
    let mut count: u32 = 0;
    let rc = unsafe { RasEnumConnectionsW(Some(conns.as_mut_ptr()), &mut cb, &mut count) };
    if rc != 0 {
        return Vec::new();
    }
    conns
        .iter()
        .take(count as usize)
        .map(|c| {
            let len = c
                .szEntryName
                .iter()
                .position(|&ch| ch == 0)
                .unwrap_or(c.szEntryName.len());
            String::from_utf16_lossy(&c.szEntryName[..len])
        })
        .filter(|s| !s.is_empty())
        .collect()
}

fn query_vpn_profiles() -> Vec<VpnProfileInfo> {
    let active_names = active_ras_connection_names();
    let mut names = Vec::new();
    let pbk_paths = [
        std::env::var("APPDATA")
            .ok()
            .map(|a| format!("{a}\\Microsoft\\Network\\Connections\\Pbk\\rasphone.pbk")),
        std::env::var("PROGRAMDATA")
            .ok()
            .map(|p| format!("{p}\\Microsoft\\Network\\Connections\\Pbk\\rasphone.pbk")),
    ];
    for path in pbk_paths.into_iter().flatten() {
        if let Ok(content) = std::fs::read_to_string(path) {
            for line in content.lines() {
                let t = line.trim();
                if t.starts_with('[') && t.ends_with(']') && t.len() > 2 {
                    let name = t[1..t.len() - 1].to_string();
                    if !names.iter().any(|n: &String| n.eq_ignore_ascii_case(&name)) {
                        names.push(name);
                    }
                }
            }
        }
    }
    for act in &active_names {
        if !names.iter().any(|n| n.eq_ignore_ascii_case(act)) {
            names.push(act.clone());
        }
    }

    names
        .into_iter()
        .take(5)
        .map(|name| {
            let connected = active_names.iter().any(|a| a.eq_ignore_ascii_case(&name));
            VpnProfileInfo { name, connected }
        })
        .collect()
}

struct NativeRadioStates {
    has_wifi: bool,
    wifi_on: bool,
    has_bt: bool,
    bt_on: bool,
}

fn query_radios_native() -> Option<NativeRadioStates> {
    let radios = Radio::GetRadiosAsync().ok()?.get().ok()?;
    let count = radios.Size().ok()?;
    let mut st = NativeRadioStates {
        has_wifi: false,
        wifi_on: false,
        has_bt: false,
        bt_on: false,
    };
    for i in 0..count {
        let Ok(r) = radios.GetAt(i) else { continue };
        let Ok(kind) = r.Kind() else { continue };
        let on = r.State().ok() == Some(RadioState::On);
        if kind == RadioKind::WiFi {
            st.has_wifi = true;
            st.wifi_on |= on;
        } else if kind == RadioKind::Bluetooth {
            st.has_bt = true;
            st.bt_on |= on;
        }
    }
    Some(st)
}

// Windows Radio Management COM API (`RMApi.dll` / `RMsvc`) — the exact interface
// Windows Quick Settings uses to query and toggle system-wide Airplane Mode.
const CLSID_RADIO_MANAGEMENT_API: GUID = GUID::from_u128(0x581333f6_28db_41be_bc7a_ff201f12f3f6);
const IID_IRADIO_MANAGER: GUID = GUID::from_u128(0xdb3afbfb_08e6_46c6_aa70_bf9a34c30ab7);

#[repr(C)]
struct IRadioManagerVtbl {
    query_interface: unsafe extern "system" fn(
        *mut core::ffi::c_void,
        *const GUID,
        *mut *mut core::ffi::c_void,
    ) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut core::ffi::c_void) -> u32,
    release: unsafe extern "system" fn(*mut core::ffi::c_void) -> u32,
    is_rm_supported: unsafe extern "system" fn(*mut core::ffi::c_void, *mut u32) -> HRESULT,
    get_ui_radio_instances:
        unsafe extern "system" fn(*mut core::ffi::c_void, *mut *mut core::ffi::c_void) -> HRESULT,
    get_system_radio_state: unsafe extern "system" fn(
        *mut core::ffi::c_void,
        *mut i32,
        *mut i32,
        *mut u32,
    ) -> HRESULT,
    set_system_radio_state: unsafe extern "system" fn(*mut core::ffi::c_void, i32) -> HRESULT,
}

#[repr(C)]
struct IRadioManagerRaw {
    vtbl: *const IRadioManagerVtbl,
}

unsafe fn create_radio_manager() -> Option<*mut IRadioManagerRaw> {
    use windows::Win32::System::Com::CoCreateInstance as ComCreate;
    // Use raw IUnknown creation via CoCreateInstance + QueryInterface for IID_IRadioManager.
    let unk: windows::core::IUnknown =
        unsafe { ComCreate(&CLSID_RADIO_MANAGEMENT_API, None, CLSCTX_ALL).ok()? };
    let mut raw: *mut core::ffi::c_void = std::ptr::null_mut();
    let hr = unsafe {
        let vtbl = *(unk.as_raw() as *const *const IRadioManagerVtbl);
        ((*vtbl).query_interface)(unk.as_raw(), &IID_IRADIO_MANAGER, &mut raw)
    };
    if hr.is_ok() && !raw.is_null() {
        Some(raw as *mut IRadioManagerRaw)
    } else {
        None
    }
}

/// Queries Windows' true system-wide Airplane Mode state (`true` = Airplane Mode ON).
fn query_system_airplane_mode() -> Option<bool> {
    unsafe {
        let mgr = create_radio_manager()?;
        let mut sys_radios_enabled: i32 = 1;
        let mut unk2: i32 = 0;
        let mut reason: u32 = 0;
        let hr = ((*(*mgr).vtbl).get_system_radio_state)(
            mgr as *mut _,
            &mut sys_radios_enabled,
            &mut unk2,
            &mut reason,
        );
        let _ = ((*(*mgr).vtbl).release)(mgr as *mut _);
        if hr.is_ok() {
            // bEnabled == 0 means system radios are disabled => Airplane Mode is ON.
            Some(sys_radios_enabled == 0)
        } else {
            None
        }
    }
}

/// Toggles Windows' true system-wide Airplane Mode (`enable_airplane = true` turns Airplane Mode ON).
fn set_system_airplane_mode(enable_airplane: bool) -> bool {
    unsafe {
        let Some(mgr) = create_radio_manager() else {
            return false;
        };
        let b_enabled = if enable_airplane { 0 } else { 1 };
        let hr = ((*(*mgr).vtbl).set_system_radio_state)(mgr as *mut _, b_enabled);
        let _ = ((*(*mgr).vtbl).release)(mgr as *mut _);
        hr.is_ok()
    }
}

fn wlan_set_software_radio_native(turn_on: bool) -> bool {
    let mut negotiated = 0u32;
    let mut client = windows::Win32::Foundation::HANDLE::default();
    if unsafe { WlanOpenHandle(2, None, &mut negotiated, &mut client) } != 0 {
        return false;
    }
    let mut changed = false;
    let mut if_list_ptr: *mut WLAN_INTERFACE_INFO_LIST = std::ptr::null_mut();
    if unsafe { WlanEnumInterfaces(client, None, &mut if_list_ptr) } == 0 && !if_list_ptr.is_null()
    {
        let if_count = unsafe { (*if_list_ptr).dwNumberOfItems } as usize;
        let if_slice = unsafe {
            std::slice::from_raw_parts((*if_list_ptr).InterfaceInfo.as_ptr(), if_count)
        };
        let state = if turn_on {
            dot11_radio_state_on
        } else {
            dot11_radio_state_off
        };
        for iface in if_slice {
            let guid = iface.InterfaceGuid;
            for phy_idx in 0..4u32 {
                let phy_state = WLAN_PHY_RADIO_STATE {
                    dwPhyIndex: phy_idx,
                    dot11SoftwareRadioState: state,
                    dot11HardwareRadioState: state,
                };
                let rc = unsafe {
                    WlanSetInterface(
                        client,
                        &guid,
                        wlan_intf_opcode_radio_state,
                        size_of::<WLAN_PHY_RADIO_STATE>() as u32,
                        &phy_state as *const _ as *const _,
                        None,
                    )
                };
                if rc == 0 {
                    changed = true;
                }
            }
        }
        unsafe {
            WlanFreeMemory(if_list_ptr as *const _);
        }
    }
    unsafe {
        let _ = WlanCloseHandle(client, None);
    }
    changed
}

fn set_radio_kind_native(target_kind: RadioKind, turn_on: bool) -> bool {
    let access = Radio::RequestAccessAsync().and_then(|op| op.get()).ok();
    let mut changed = false;
    if access == Some(RadioAccessStatus::Allowed) {
        if let Ok(radios) = Radio::GetRadiosAsync().and_then(|op| op.get()) {
            let desired = if turn_on {
                RadioState::On
            } else {
                RadioState::Off
            };
            if let Ok(count) = radios.Size() {
                for i in 0..count {
                    let Ok(r) = radios.GetAt(i) else { continue };
                    if r.Kind().ok() == Some(target_kind) {
                        if let Ok(status) = r.SetStateAsync(desired).and_then(|op| op.get()) {
                            if status == RadioAccessStatus::Allowed {
                                changed = true;
                            } else {
                                warn!(?target_kind, ?status, "WinRT Radio::SetStateAsync denied");
                            }
                        }
                    }
                }
            }
        }
    } else {
        warn!(?target_kind, ?access, "WinRT Radio::RequestAccessAsync not allowed");
    }

    if !changed && target_kind == RadioKind::WiFi {
        changed = wlan_set_software_radio_native(turn_on);
    }
    changed
}

fn set_airplane_radios_native(enable_airplane: bool) -> bool {
    let wifi_ok = set_radio_kind_native(RadioKind::WiFi, !enable_airplane);
    let bt_ok = set_radio_kind_native(RadioKind::Bluetooth, !enable_airplane);
    let mb_ok = set_radio_kind_native(RadioKind::MobileBroadband, !enable_airplane);
    wifi_ok || bt_ok || mb_ok
}

fn refresh_smtc(
    mgr: &Option<GlobalSystemMediaTransportControlsSessionManager>,
    cache: &mut MediaCache,
    last_np: &mut NowPlayingInfo,
    bus: &EventBus,
    self_tx: &Sender<MediaSmtcCmd>,
    force_thumb_check: bool,
) {
    let Some(m) = mgr.as_ref() else {
        return;
    };
    let np = read_now_playing(m, cache, self_tx, force_thumb_check);
    if np != *last_np {
        *last_np = np.clone();
        bus.emit(ShellEvent::NowPlayingChanged(np));
    }
}

fn read_now_playing(
    mgr: &GlobalSystemMediaTransportControlsSessionManager,
    cache: &mut MediaCache,
    self_tx: &Sender<MediaSmtcCmd>,
    force_thumb_check: bool,
) -> NowPlayingInfo {
    let Ok(session) = mgr.GetCurrentSession() else {
        cache.clear_track();
        return NowPlayingInfo::default();
    };
    let is_playing = session
        .GetPlaybackInfo()
        .ok()
        .and_then(|info| info.PlaybackStatus().ok())
        .map(|st| st == GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing)
        .unwrap_or(false);

    let Ok(props) = session.TryGetMediaPropertiesAsync().and_then(|op| op.get()) else {
        return NowPlayingInfo {
            is_playing,
            has_session: is_playing,
            ..Default::default()
        };
    };

    let title = props.Title().map(|h| h.to_string()).unwrap_or_default();
    let artist = props.Artist().map(|h| h.to_string()).unwrap_or_default();
    let has_session = !title.trim().is_empty() || is_playing;

    let key = (title.clone(), artist.clone());
    if key != cache.last_track_key {
        let had_prev_track = !cache.last_track_key.0.trim().is_empty();
        cache.prev_track_thumb_hash = if had_prev_track {
            cache.thumbnail_hash
        } else {
            0
        };
        cache.last_track_key = key.clone();
        cache.thumb_retries = 0;

        let decoded = props
            .Thumbnail()
            .ok()
            .and_then(|thumb_ref| decode_smtc_thumbnail(&thumb_ref));
        match decoded {
            Some((w, h, bgra)) => {
                let hval = hash_thumbnail(w, h, &bgra);
                if cache.prev_track_thumb_hash != 0 && hval == cache.prev_track_thumb_hash {
                    // Media players like Apple Music often update Title/Artist before updating
                    // SMTC's Thumbnail stream. Avoid showing the previous track's artwork while
                    // we re-check shortly (same-album covers are accepted after 2 retries).
                    cache.thumbnail = None;
                    cache.thumbnail_hash = 0;
                } else {
                    cache.thumbnail = Some((w, h, bgra));
                    cache.thumbnail_hash = hval;
                }
            }
            None => {
                cache.thumbnail = None;
                cache.thumbnail_hash = 0;
            }
        }

        // Schedule a bounded re-check even if an initial image was returned, because players
        // may initially serve a placeholder icon or the previous track's artwork before loading
        // the real cover asynchronously.
        cache.next_thumb_recheck = if !title.trim().is_empty() {
            Some(Instant::now() + Duration::from_millis(THUMB_RECHECK_DELAYS_MS[0]))
        } else {
            None
        };

        if !title.trim().is_empty()
            && !cache.lyrics_cache.contains_key(&key)
            && cache.lyrics_in_flight.insert(key.clone())
        {
            let tx = self_tx.clone();
            let req_key = key.clone();
            let req_artist = artist.clone();
            let req_title = title.clone();
            let _ = thread::Builder::new()
                .name("hazeldeck-lyrics".to_string())
                .spawn(move || {
                    let (lyrics, synced_lyrics) = fetch_lyrics_lrclib(&req_artist, &req_title);
                    let _ = tx.try_send(MediaSmtcCmd::LyricsFetched {
                        key: req_key,
                        lyrics,
                        synced_lyrics,
                    });
                });
        }
    } else if force_thumb_check
        || (cache.thumbnail.is_none() && (cache.thumb_retries as usize) < THUMB_RECHECK_DELAYS_MS.len())
    {
        let decoded = props
            .Thumbnail()
            .ok()
            .and_then(|thumb_ref| decode_smtc_thumbnail(&thumb_ref));
        match decoded {
            Some((w, h, bgra)) => {
                let hval = hash_thumbnail(w, h, &bgra);
                let is_stale_prev =
                    cache.prev_track_thumb_hash != 0 && hval == cache.prev_track_thumb_hash;
                if is_stale_prev && cache.thumb_retries < 2 {
                    // Still returning the previous track's cover; keep waiting briefly.
                    cache.thumbnail = None;
                    cache.thumbnail_hash = 0;
                } else if hval != cache.thumbnail_hash {
                    cache.thumbnail = Some((w, h, bgra));
                    cache.thumbnail_hash = hval;
                }
            }
            None => {
                if title.trim().is_empty() {
                    cache.thumbnail = None;
                    cache.thumbnail_hash = 0;
                }
            }
        }

        // Continue bounded re-checks if artwork is still missing, still matches the previous
        // track's artwork, or we haven't done the quick post-change confirmation pass yet.
        let still_prev = cache.prev_track_thumb_hash != 0
            && (cache.thumbnail_hash == 0 || cache.thumbnail_hash == cache.prev_track_thumb_hash);
        let need_more = !title.trim().is_empty()
            && (cache.thumbnail.is_none() || still_prev || cache.thumb_retries < 2);
        if need_more {
            if let Some(&delay_ms) = THUMB_RECHECK_DELAYS_MS.get(cache.thumb_retries as usize) {
                if cache.next_thumb_recheck.is_none() {
                    cache.next_thumb_recheck =
                        Some(Instant::now() + Duration::from_millis(delay_ms));
                }
            }
        } else {
            cache.next_thumb_recheck = None;
        }
    }

    let (lyrics, synced_lyrics) = cache
        .lyrics_cache
        .get(&key)
        .cloned()
        .unwrap_or((None, Vec::new()));

    let (position_ms, duration_ms, position_updated_ms) = {
        const FILETIME_EPOCH_DIFF_100NS: i64 = 116_444_736_000_000_000;
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        session
            .GetTimelineProperties()
            .ok()
            .map(|tl| {
                let pos = tl
                    .Position()
                    .ok()
                    .map(|d| (d.Duration.max(0) as u64) / 10_000)
                    .unwrap_or(0);
                let dur = tl
                    .EndTime()
                    .ok()
                    .map(|d| (d.Duration.max(0) as u64) / 10_000)
                    .unwrap_or(0);
                // Use SMTC's exact LastUpdatedTime so lyrics & seekbar never lag behind!
                let updated = tl
                    .LastUpdatedTime()
                    .ok()
                    .and_then(|dt| {
                        let ut = dt.UniversalTime;
                        if ut > FILETIME_EPOCH_DIFF_100NS {
                            let ms = ((ut - FILETIME_EPOCH_DIFF_100NS) / 10_000) as u64;
                            if ms <= now_ms + 5_000 && now_ms.saturating_sub(ms) < 3_600_000 {
                                return Some(ms);
                            }
                        }
                        None
                    })
                    .unwrap_or(now_ms);
                (pos, dur, updated)
            })
            .unwrap_or((0, 0, now_ms))
    };

    let (shuffle_active, repeat_mode) = session
        .GetPlaybackInfo()
        .ok()
        .map(|info| {
            let shuf = info
                .IsShuffleActive()
                .ok()
                .and_then(|r| r.Value().ok())
                .unwrap_or(false);
            let rep = info
                .AutoRepeatMode()
                .ok()
                .and_then(|r| r.Value().ok())
                .map(|m| {
                    use windows::Media::MediaPlaybackAutoRepeatMode;
                    if m == MediaPlaybackAutoRepeatMode::Track {
                        1u8
                    } else if m == MediaPlaybackAutoRepeatMode::List {
                        2u8
                    } else {
                        0u8
                    }
                })
                .unwrap_or(0);
            (shuf, rep)
        })
        .unwrap_or((false, 0));

    let source_app = session
        .SourceAppUserModelId()
        .ok()
        .map(|h| crate::platform::notifications::friendly_app_name(&h.to_string()))
        .unwrap_or_default();

    NowPlayingInfo {
        title,
        artist,
        is_playing,
        has_session,
        thumbnail: cache.thumbnail.clone(),
        thumbnail_hash: cache.thumbnail_hash,
        lyrics,
        synced_lyrics,
        position_ms,
        duration_ms,
        position_updated_ms,
        shuffle_active,
        repeat_mode,
        source_app,
    }
}

/// Decodes SMTC album art stream into a 96x96 premultiplied BGRA8 buffer via native Windows WIC.
fn decode_smtc_thumbnail(
    thumb_ref: &windows::Storage::Streams::IRandomAccessStreamReference,
) -> Option<(u32, u32, Vec<u8>)> {
    let stream = thumb_ref.OpenReadAsync().ok()?.get().ok()?;
    let size = stream.Size().ok()?;
    if size == 0 || size > 8 * 1024 * 1024 {
        return None;
    }
    let reader = DataReader::CreateDataReader(&stream).ok()?;
    let loaded = reader.LoadAsync(size as u32).ok()?.get().ok()?;
    if loaded == 0 {
        return None;
    }
    let mut bytes = vec![0u8; loaded as usize];
    reader.ReadBytes(&mut bytes).ok()?;

    unsafe {
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
        let wic_stream = factory.CreateStream().ok()?;
        wic_stream.InitializeFromMemory(&bytes).ok()?;
        let decoder = factory
            .CreateDecoderFromStream(&wic_stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)
            .ok()?;
        let frame = decoder.GetFrame(0).ok()?;

        let target_sz = 96u32;
        let scaler = factory.CreateBitmapScaler().ok()?;
        scaler
            .Initialize(&frame, target_sz, target_sz, WICBitmapInterpolationModeFant)
            .ok()?;

        let converter = factory.CreateFormatConverter().ok()?;
        converter
            .Initialize(
                &scaler,
                &GUID_WICPixelFormat32bppPBGRA,
                WICBitmapDitherTypeNone,
                None,
                0.0,
                WICBitmapPaletteTypeCustom,
            )
            .ok()?;

        let stride = target_sz * 4;
        let mut bgra = vec![0u8; (stride * target_sz) as usize];
        converter.CopyPixels(std::ptr::null(), stride, &mut bgra).ok()?;
        Some((target_sz, target_sz, bgra))
    }
}

/// Timeout-bounded (3s) lyrics lookup via LRCLIB (works for Apple Music, Spotify, YouTube, etc.).
/// Prefers timestamped `syncedLyrics` (LRC) for live karaoke highlighting, with `plainLyrics` fallback.
fn fetch_lyrics_lrclib(artist: &str, title: &str) -> (Option<String>, Vec<LyricLine>) {
    let t = title.trim();
    if t.is_empty() {
        return (None, Vec::new());
    }
    // Strip common suffixes like " (Official Video)" or " - Single"
    let clean_title = t.split('(').next().unwrap_or(t).trim();
    let clean_artist = artist.split('—').next().unwrap_or(artist).trim();
    let url = format!(
        "https://lrclib.net/api/get?artist_name={}&track_name={}",
        url_encode(clean_artist),
        url_encode(clean_title)
    );
    let Some(body) = run_hidden("curl.exe", &["-sS", "--max-time", "3", &url]) else {
        return (None, Vec::new());
    };

    let synced_raw = extract_json_string_field(&body, "syncedLyrics")
        .filter(|s| !s.trim().is_empty());
    let plain_raw = extract_json_string_field(&body, "plainLyrics")
        .filter(|s| !s.trim().is_empty());

    if let Some(ref synced) = synced_raw {
        let parsed = parse_lrc_lines(synced);
        let plain = plain_raw
            .clone()
            .unwrap_or_else(|| strip_lrc_timestamps(synced));
        if !parsed.is_empty() {
            return (Some(plain), parsed);
        }
    }

    if let Some(plain) = plain_raw {
        let lines: Vec<LyricLine> = plain
            .lines()
            .map(|l| l.trim())
            .filter(|l| !l.is_empty())
            .map(|l| LyricLine {
                time_ms: None,
                text: l.to_string(),
            })
            .collect();
        return (Some(plain), lines);
    }

    (None, Vec::new())
}

fn parse_lrc_lines(lrc: &str) -> Vec<LyricLine> {
    let mut out = Vec::new();
    for raw_line in lrc.lines() {
        let mut rest = raw_line.trim();
        let mut timestamps: Vec<u64> = Vec::new();
        while rest.starts_with('[') {
            let Some(end) = rest.find(']') else {
                break;
            };
            let tag = &rest[1..end];
            if let Some(ms) = parse_lrc_timestamp_ms(tag) {
                timestamps.push(ms);
            }
            rest = rest[end + 1..].trim_start();
        }
        let text = rest.trim();
        if text.is_empty() {
            continue;
        }
        if timestamps.is_empty() {
            out.push(LyricLine {
                time_ms: None,
                text: text.to_string(),
            });
        } else {
            for ts in timestamps {
                out.push(LyricLine {
                    time_ms: Some(ts),
                    text: text.to_string(),
                });
            }
        }
    }
    out.sort_by_key(|l| l.time_ms.unwrap_or(u64::MAX));
    out
}

fn parse_lrc_timestamp_ms(tag: &str) -> Option<u64> {
    let (min_s, sec_s) = tag.split_once(':')?;
    let mins: u64 = min_s.trim().parse().ok()?;
    let (whole_s, frac_s) = match sec_s.split_once('.') {
        Some((w, f)) => (w, f),
        None => (sec_s, "0"),
    };
    let secs: u64 = whole_s.trim().parse().ok()?;
    let frac_digits = frac_s.trim();
    let frac_val: u64 = frac_digits.parse().ok().unwrap_or(0);
    let ms = match frac_digits.len() {
        1 => frac_val * 100,
        2 => frac_val * 10,
        _ => frac_val.min(999),
    };
    Some(mins * 60_000 + secs * 1_000 + ms)
}

fn url_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len() * 2);
    for b in input.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else if b == b' ' {
            out.push_str("%20");
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn extract_json_string_field(json: &str, key: &str) -> Option<String> {
    let needle = format!("\"{key}\":");
    let start = json.find(&needle)? + needle.len();
    let rest = json[start..].trim_start();
    if !rest.starts_with('"') {
        return None;
    }
    let mut out = String::new();
    let mut chars = rest[1..].chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => return Some(out),
            '\\' => match chars.next()? {
                'n' => out.push('\n'),
                'r' => {}
                't' => out.push(' '),
                '"' => out.push('"'),
                '\\' => out.push('\\'),
                'u' => {
                    let hex: String = chars.by_ref().take(4).collect();
                    if let Ok(cp) = u32::from_str_radix(&hex, 16) {
                        if let Some(ch) = char::from_u32(cp) {
                            out.push(ch);
                        }
                    }
                }
                other => out.push(other),
            },
            other => out.push(other),
        }
    }
    None
}

fn strip_lrc_timestamps(lrc: &str) -> String {
    lrc.lines()
        .map(|line| {
            let trimmed = line.trim();
            if trimmed.starts_with('[') {
                if let Some(end) = trimmed.find(']') {
                    return trimmed[end + 1..].trim();
                }
            }
            trimmed
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn send_media_vk(vk: VIRTUAL_KEY) {
    let inputs = [
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: vk,
                    wScan: 0,
                    dwFlags: KEYBD_EVENT_FLAGS(0),
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        },
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: vk,
                    wScan: 0,
                    dwFlags: KEYEVENTF_KEYUP,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        },
    ];
    unsafe {
        let _ = SendInput(&inputs, size_of::<INPUT>() as i32);
    }
}

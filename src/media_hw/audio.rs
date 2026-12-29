use std::ffi::c_void;

use crossbeam_channel::Sender;
use tracing::{debug, info, warn};
use windows::Win32::Foundation::{CloseHandle, S_OK};
use windows::Win32::Media::Audio::Endpoints::{
    IAudioEndpointVolume, IAudioEndpointVolumeCallback, IAudioEndpointVolumeCallback_Impl,
};
use windows::Win32::Media::Audio::{
    AUDIO_VOLUME_NOTIFICATION_DATA, AudioSessionStateActive, AudioSessionStateExpired,
    DEVICE_STATE, DEVICE_STATE_ACTIVE, EDataFlow, ERole, IAudioSessionControl2,
    IAudioSessionManager2, IMMDevice, IMMDeviceEnumerator, IMMNotificationClient,
    IMMNotificationClient_Impl, ISimpleAudioVolume, MMDeviceEnumerator, eCapture, eCommunications,
    eConsole, eMultimedia, eRender,
};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree, STGM_READ};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::Shell::PropertiesSystem::PROPERTYKEY;
use windows::core::{
    GUID, HRESULT, IUnknown, IUnknown_Vtbl, Interface, PCWSTR, PWSTR, Result, implement,
};

use crate::ipc::{
    AppAudioSession, AudioMixerSnapshot, AudioOutputDevice, EventBus, MediaEvent, ShellEvent,
};

/// `PKEY_Device_FriendlyName`: `{a45c254e-df1c-4efd-8020-67d146a850e0}`, pid `14`.
const PKEY_DEVICE_FRIENDLY_NAME: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0),
    pid: 14,
};

const CLSID_POLICY_CONFIG_CLIENT: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);

#[windows::core::interface("f8679f50-850a-41cf-9c72-430f290290c8")]
unsafe trait IPolicyConfig: IUnknown {
    unsafe fn get_mix_format(&self, _id: PCWSTR, _fmt: *mut *mut c_void) -> HRESULT;
    unsafe fn get_device_format(&self, _id: PCWSTR, _def: i32, _fmt: *mut *mut c_void) -> HRESULT;
    unsafe fn reset_device_format(&self, _id: PCWSTR) -> HRESULT;
    unsafe fn set_device_format(
        &self,
        _id: PCWSTR,
        _ep_fmt: *mut c_void,
        _mix_fmt: *mut c_void,
    ) -> HRESULT;
    unsafe fn get_processing_period(
        &self,
        _id: PCWSTR,
        _def: i32,
        _default_period: *mut i64,
        _min_period: *mut i64,
    ) -> HRESULT;
    unsafe fn set_processing_period(&self, _id: PCWSTR, _period: *mut i64) -> HRESULT;
    unsafe fn get_share_mode(&self, _id: PCWSTR, _mode: *mut c_void) -> HRESULT;
    unsafe fn set_share_mode(&self, _id: PCWSTR, _mode: *mut c_void) -> HRESULT;
    unsafe fn get_property_value(
        &self,
        _id: PCWSTR,
        _b_fx: i32,
        _key: *const PROPERTYKEY,
        _val: *mut c_void,
    ) -> HRESULT;
    unsafe fn set_property_value(
        &self,
        _id: PCWSTR,
        _b_fx: i32,
        _key: *const PROPERTYKEY,
        _val: *mut c_void,
    ) -> HRESULT;
    unsafe fn set_default_endpoint(&self, wsz_device_id: PCWSTR, role: ERole) -> HRESULT;
}

#[implement(IAudioEndpointVolumeCallback)]
struct VolumeCallback {
    bus: EventBus,
}

impl IAudioEndpointVolumeCallback_Impl for VolumeCallback_Impl {
    fn OnNotify(&self, pnotify: *mut AUDIO_VOLUME_NOTIFICATION_DATA) -> Result<()> {
        if pnotify.is_null() {
            return Ok(());
        }
        let data = unsafe { &*pnotify };
        self.bus.emit(ShellEvent::Media(MediaEvent::VolumeChanged {
            level: data.fMasterVolume.clamp(0.0, 1.0),
            muted: data.bMuted.as_bool(),
            show_hud: true,
        }));
        Ok(())
    }
}

#[implement(IMMNotificationClient)]
struct DeviceChangeClient {
    rebind_tx: Sender<()>,
}

impl IMMNotificationClient_Impl for DeviceChangeClient_Impl {
    fn OnDeviceStateChanged(&self, _pwstrdeviceid: &PCWSTR, _dwnewstate: DEVICE_STATE) -> Result<()> {
        Ok(())
    }

    fn OnDeviceAdded(&self, _pwstrdeviceid: &PCWSTR) -> Result<()> {
        Ok(())
    }

    fn OnDeviceRemoved(&self, _pwstrdeviceid: &PCWSTR) -> Result<()> {
        Ok(())
    }

    fn OnDefaultDeviceChanged(
        &self,
        flow: EDataFlow,
        role: ERole,
        _pwstrdefaultdeviceid: &PCWSTR,
    ) -> Result<()> {
        if (flow == eRender || flow == eCapture) && (role == eMultimedia || role == eCommunications) {
            debug!("default audio device changed; scheduling rebind");
            let _ = self.rebind_tx.try_send(());
        }
        Ok(())
    }

    fn OnPropertyValueChanged(&self, _pwstrdeviceid: &PCWSTR, _key: &PROPERTYKEY) -> Result<()> {
        Ok(())
    }
}

pub struct AudioEndpointController {
    enumerator: IMMDeviceEnumerator,
    device_client: IMMNotificationClient,
    endpoint: Option<IAudioEndpointVolume>,
    volume_cb: IAudioEndpointVolumeCallback,
}

impl AudioEndpointController {
    pub fn new(bus: EventBus, rebind_tx: Sender<()>) -> Result<Self> {
        let enumerator: IMMDeviceEnumerator =
            unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)? };

        let device_client: IMMNotificationClient = DeviceChangeClient { rebind_tx }.into();
        unsafe {
            enumerator.RegisterEndpointNotificationCallback(&device_client)?;
        }

        let volume_cb: IAudioEndpointVolumeCallback = VolumeCallback { bus }.into();

        let mut controller = Self {
            enumerator,
            device_client,
            endpoint: None,
            volume_cb,
        };
        controller.rebind_default_device()?;
        Ok(controller)
    }

    pub fn rebind_default_device(&mut self) -> Result<()> {
        if let Some(old) = self.endpoint.take() {
            unsafe {
                let _ = old.UnregisterControlChangeNotify(&self.volume_cb);
            }
        }

        let device: IMMDevice =
            unsafe { self.enumerator.GetDefaultAudioEndpoint(eRender, eMultimedia)? };
        let endpoint: IAudioEndpointVolume = unsafe { device.Activate(CLSCTX_ALL, None)? };
        unsafe {
            endpoint.RegisterControlChangeNotify(&self.volume_cb)?;
        }
        self.endpoint = Some(endpoint);
        info!("bound CoreAudio default render endpoint");
        Ok(())
    }

    pub fn current_state(&self) -> Option<(f32, bool)> {
        let ep = self.endpoint.as_ref()?;
        unsafe {
            let level = ep.GetMasterVolumeLevelScalar().ok()?;
            let muted = ep.GetMute().ok()?.as_bool();
            Some((level.clamp(0.0, 1.0), muted))
        }
    }

    pub fn set_volume(&self, scalar: f32) -> Result<()> {
        if let Some(ep) = self.endpoint.as_ref() {
            unsafe {
                ep.SetMasterVolumeLevelScalar(scalar.clamp(0.0, 1.0), &GUID::zeroed())?;
            }
        }
        Ok(())
    }

    pub fn toggle_mute(&self) -> Result<()> {
        if let Some(ep) = self.endpoint.as_ref() {
            unsafe {
                let muted = ep.GetMute()?.as_bool();
                ep.SetMute(!muted, &GUID::zeroed())?;
            }
        }
        Ok(())
    }

    pub fn query_mixer_snapshot(&self) -> AudioMixerSnapshot {
        let outputs = self.list_devices(eRender, eMultimedia, "Audio Output");
        let inputs = self.list_devices(eCapture, eCommunications, "Microphone");
        let sessions = self.list_app_sessions();
        let mic_muted = self.mic_muted();
        let mic_active_apps = self.active_mic_apps();
        let mic_in_use = !mic_active_apps.is_empty();
        AudioMixerSnapshot {
            outputs,
            inputs,
            sessions,
            mic_muted,
            mic_in_use,
            mic_active_apps,
        }
    }

    pub fn query_mic_privacy_state(&self) -> (bool, bool, Vec<String>) {
        let mic_muted = self.mic_muted();
        let apps = self.active_mic_apps();
        let in_use = !apps.is_empty();
        (in_use, mic_muted, apps)
    }

    pub fn set_default_output(&self, device_id: &str) -> Result<()> {
        self.set_default_device(device_id, "output")
    }

    pub fn set_default_input(&self, device_id: &str) -> Result<()> {
        self.set_default_device(device_id, "input")
    }

    fn set_default_device(&self, device_id: &str, kind: &str) -> Result<()> {
        let wide: Vec<u16> = device_id.encode_utf16().chain(std::iter::once(0)).collect();
        let policy: IPolicyConfig =
            unsafe { CoCreateInstance(&CLSID_POLICY_CONFIG_CLIENT, None, CLSCTX_ALL)? };
        unsafe {
            let hr1 = policy.set_default_endpoint(PCWSTR(wide.as_ptr()), eConsole);
            let hr2 = policy.set_default_endpoint(PCWSTR(wide.as_ptr()), eMultimedia);
            let hr3 = policy.set_default_endpoint(PCWSTR(wide.as_ptr()), eCommunications);
            if hr1.is_err() && hr2.is_err() && hr3.is_err() {
                warn!(?hr1, ?hr2, ?hr3, kind, "IPolicyConfig::SetDefaultEndpoint failed");
            } else {
                info!(device_id = %device_id, kind, "switched default audio device");
            }
        }
        Ok(())
    }

    pub fn mic_muted(&self) -> bool {
        let dev = unsafe {
            self.enumerator
                .GetDefaultAudioEndpoint(eCapture, eCommunications)
                .or_else(|_| self.enumerator.GetDefaultAudioEndpoint(eCapture, eConsole))
        };
        let Ok(dev) = dev else {
            return false;
        };
        let Ok(ep): Result<IAudioEndpointVolume> = (unsafe { dev.Activate(CLSCTX_ALL, None) })
        else {
            return false;
        };
        unsafe { ep.GetMute().map(|b| b.as_bool()).unwrap_or(false) }
    }

    pub fn toggle_mic_mute(&self) -> Result<()> {
        let dev = unsafe {
            self.enumerator
                .GetDefaultAudioEndpoint(eCapture, eCommunications)
                .or_else(|_| self.enumerator.GetDefaultAudioEndpoint(eCapture, eConsole))?
        };
        let ep: IAudioEndpointVolume = unsafe { dev.Activate(CLSCTX_ALL, None)? };
        unsafe {
            let muted = ep.GetMute()?.as_bool();
            ep.SetMute(!muted, &GUID::zeroed())?;
        }
        Ok(())
    }

    fn active_mic_apps(&self) -> Vec<String> {
        let Ok(collection) =
            (unsafe { self.enumerator.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE) })
        else {
            return Vec::new();
        };
        let dev_count = unsafe { collection.GetCount().unwrap_or(0) };
        let mut apps = Vec::new();
        for d in 0..dev_count {
            let Ok(dev) = (unsafe { collection.Item(d) }) else {
                continue;
            };
            let Ok(mgr): Result<IAudioSessionManager2> =
                (unsafe { dev.Activate(CLSCTX_ALL, None) })
            else {
                continue;
            };
            let Ok(enumerator) = (unsafe { mgr.GetSessionEnumerator() }) else {
                continue;
            };
            let count = unsafe { enumerator.GetCount().unwrap_or(0) };
            for i in 0..count {
                let Ok(ctrl) = (unsafe { enumerator.GetSession(i) }) else {
                    continue;
                };
                if unsafe { ctrl.GetState().ok() } != Some(AudioSessionStateActive) {
                    continue;
                }
                let Ok(ctrl2) = ctrl.cast::<IAudioSessionControl2>() else {
                    continue;
                };
                let pid = unsafe { ctrl2.GetProcessId().unwrap_or(0) };
                let name = process_friendly_name(pid).unwrap_or_else(|| "Microphone".to_string());
                if !apps.iter().any(|a: &String| a.eq_ignore_ascii_case(&name)) {
                    apps.push(name);
                }
            }
        }
        apps.sort();
        apps
    }

    pub fn set_app_volume(&self, session_id: &str, level: f32) -> Result<()> {
        let device: IMMDevice =
            unsafe { self.enumerator.GetDefaultAudioEndpoint(eRender, eMultimedia)? };
        let mgr: IAudioSessionManager2 = unsafe { device.Activate(CLSCTX_ALL, None)? };
        let enumerator = unsafe { mgr.GetSessionEnumerator()? };
        let count = unsafe { enumerator.GetCount()? };
        for i in 0..count {
            let Ok(ctrl) = (unsafe { enumerator.GetSession(i) }) else {
                continue;
            };
            let Ok(ctrl2) = ctrl.cast::<IAudioSessionControl2>() else {
                continue;
            };
            let id = unsafe {
                ctrl2
                    .GetSessionInstanceIdentifier()
                    .ok()
                    .map(pwstr_to_string_and_free)
                    .unwrap_or_default()
            };
            if id == session_id {
                if let Ok(vol) = ctrl.cast::<ISimpleAudioVolume>() {
                    unsafe {
                        let _ = vol.SetMasterVolume(level.clamp(0.0, 1.0), &GUID::zeroed());
                    }
                }
                break;
            }
        }
        Ok(())
    }

    pub fn toggle_app_mute(&self, session_id: &str) -> Result<()> {
        let device: IMMDevice =
            unsafe { self.enumerator.GetDefaultAudioEndpoint(eRender, eMultimedia)? };
        let mgr: IAudioSessionManager2 = unsafe { device.Activate(CLSCTX_ALL, None)? };
        let enumerator = unsafe { mgr.GetSessionEnumerator()? };
        let count = unsafe { enumerator.GetCount()? };
        for i in 0..count {
            let Ok(ctrl) = (unsafe { enumerator.GetSession(i) }) else {
                continue;
            };
            let Ok(ctrl2) = ctrl.cast::<IAudioSessionControl2>() else {
                continue;
            };
            let id = unsafe {
                ctrl2
                    .GetSessionInstanceIdentifier()
                    .ok()
                    .map(pwstr_to_string_and_free)
                    .unwrap_or_default()
            };
            if id == session_id {
                if let Ok(vol) = ctrl.cast::<ISimpleAudioVolume>() {
                    unsafe {
                        if let Ok(m) = vol.GetMute() {
                            let _ = vol.SetMute(!m.as_bool(), &GUID::zeroed());
                        }
                    }
                }
                break;
            }
        }
        Ok(())
    }

    fn list_devices(
        &self,
        flow: EDataFlow,
        default_role: ERole,
        fallback_name: &str,
    ) -> Vec<AudioOutputDevice> {
        let default_id = unsafe {
            self.enumerator
                .GetDefaultAudioEndpoint(flow, default_role)
                .or_else(|_| self.enumerator.GetDefaultAudioEndpoint(flow, eConsole))
                .ok()
                .and_then(|d| d.GetId().ok())
                .map(pwstr_to_string_and_free)
                .unwrap_or_default()
        };

        let Ok(collection) =
            (unsafe { self.enumerator.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE) })
        else {
            return Vec::new();
        };
        let count = unsafe { collection.GetCount().unwrap_or(0) };
        let mut out = Vec::with_capacity(count as usize);

        for i in 0..count {
            let Ok(dev) = (unsafe { collection.Item(i) }) else {
                continue;
            };
            let id = unsafe {
                dev.GetId()
                    .ok()
                    .map(pwstr_to_string_and_free)
                    .unwrap_or_default()
            };
            if id.is_empty() {
                continue;
            }
            let name = unsafe {
                dev.OpenPropertyStore(STGM_READ)
                    .ok()
                    .and_then(|store| store.GetValue(&PKEY_DEVICE_FRIENDLY_NAME).ok())
                    .map(|pv| pv.to_string())
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| fallback_name.to_string())
            };
            out.push(AudioOutputDevice {
                is_default: id == default_id,
                id,
                name,
            });
        }
        // Keep devices in stable alphabetical order so clicking a device never makes the list jump.
        out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
        out
    }

    fn list_app_sessions(&self) -> Vec<AppAudioSession> {
        let Ok(device) = (unsafe { self.enumerator.GetDefaultAudioEndpoint(eRender, eMultimedia) })
        else {
            return Vec::new();
        };
        let Ok(mgr): Result<IAudioSessionManager2> = (unsafe { device.Activate(CLSCTX_ALL, None) })
        else {
            return Vec::new();
        };
        let Ok(enumerator) = (unsafe { mgr.GetSessionEnumerator() }) else {
            return Vec::new();
        };
        let count = unsafe { enumerator.GetCount().unwrap_or(0) };
        let mut sessions = Vec::new();

        for i in 0..count {
            let Ok(ctrl) = (unsafe { enumerator.GetSession(i) }) else {
                continue;
            };
            if let Ok(state) = unsafe { ctrl.GetState() } {
                if state == AudioSessionStateExpired {
                    continue;
                }
            }
            let Ok(ctrl2) = ctrl.cast::<IAudioSessionControl2>() else {
                continue;
            };
            let Ok(vol) = ctrl.cast::<ISimpleAudioVolume>() else {
                continue;
            };
            let is_sys = unsafe { ctrl2.IsSystemSoundsSession() == S_OK };
            let session_id = unsafe {
                ctrl2
                    .GetSessionInstanceIdentifier()
                    .ok()
                    .map(pwstr_to_string_and_free)
                    .unwrap_or_default()
            };
            if session_id.is_empty() {
                continue;
            }

            let app_name = if is_sys {
                "System Sounds".to_string()
            } else {
                let raw_name = unsafe {
                    ctrl2
                        .GetDisplayName()
                        .ok()
                        .map(pwstr_to_string_and_free)
                        .unwrap_or_default()
                };
                if !raw_name.trim().is_empty() && !raw_name.trim_start().starts_with('@') {
                    raw_name.trim().to_string()
                } else {
                    let pid = unsafe { ctrl2.GetProcessId().unwrap_or(0) };
                    process_friendly_name(pid).unwrap_or_else(|| "Application".to_string())
                }
            };

            let volume = unsafe { vol.GetMasterVolume().unwrap_or(1.0).clamp(0.0, 1.0) };
            let muted = unsafe { vol.GetMute().map(|b| b.as_bool()).unwrap_or(false) };

            sessions.push(AppAudioSession {
                session_id,
                app_name,
                volume,
                muted,
                is_system_sounds: is_sys,
            });
        }

        // Keep System Sounds at the top, then alphabetical by app name.
        sessions.sort_by(|a, b| {
            b.is_system_sounds
                .cmp(&a.is_system_sounds)
                .then_with(|| a.app_name.to_lowercase().cmp(&b.app_name.to_lowercase()))
        });
        sessions
    }
}

fn pwstr_to_string_and_free(pw: PWSTR) -> String {
    if pw.0.is_null() {
        return String::new();
    }
    let s = unsafe { pw.to_string().unwrap_or_default() };
    unsafe {
        CoTaskMemFree(Some(pw.0 as *const c_void));
    }
    s
}

fn process_friendly_name(pid: u32) -> Option<String> {
    if pid == 0 {
        return None;
    }
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()? };
    let mut buf = [0u16; 512];
    let mut len = buf.len() as u32;
    let ok = unsafe {
        QueryFullProcessImageNameW(handle, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len)
            .is_ok()
    };
    unsafe {
        let _ = CloseHandle(handle);
    }
    if !ok || len == 0 {
        return None;
    }
    let full = String::from_utf16_lossy(&buf[..len as usize]);
    let leaf = full.rsplit(['\\', '/']).next().unwrap_or(&full);
    let stem = leaf
        .strip_suffix(".exe")
        .or_else(|| leaf.strip_suffix(".EXE"))
        .unwrap_or(leaf);
    let mut chars = stem.chars();
    match chars.next() {
        Some(first) => Some(first.to_uppercase().collect::<String>() + chars.as_str()),
        None => None,
    }
}

impl Drop for AudioEndpointController {
    fn drop(&mut self) {
        if let Some(ep) = self.endpoint.take() {
            unsafe {
                let _ = ep.UnregisterControlChangeNotify(&self.volume_cb);
            }
        }
        unsafe {
            let _ = self
                .enumerator
                .UnregisterEndpointNotificationCallback(&self.device_client);
        }
    }
}

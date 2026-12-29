pub mod audio;
pub mod brightness;
pub mod ddc;

use std::collections::HashMap;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender, after, bounded, never, select};
use tracing::{debug, info, warn};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};

use crate::config::Config;
use crate::ipc::{BrightnessSource, EventBus, HwCommand, MediaEvent, ShellEvent};
use crate::platform::monitors::MonitorInfo;

use self::audio::AudioEndpointController;
use self::brightness::BrightnessRouter;

/// Background MTA COM service for CoreAudio volume events and guarded brightness/DDC-CI.
pub struct MediaHwService {
    cmd_tx: Option<Sender<HwCommand>>,
    thread: Option<JoinHandle<()>>,
}

impl MediaHwService {
    pub fn start(
        bus: EventBus,
        initial_monitors: Vec<MonitorInfo>,
        initial_config: Config,
    ) -> Self {
        let (cmd_tx, cmd_rx) = bounded::<HwCommand>(128);
        let handle = thread::Builder::new()
            .name("hazeldeck-media-hw".to_string())
            .spawn(move || {
                media_hw_thread(bus, cmd_rx, initial_monitors, initial_config);
            })
            .expect("failed to spawn media_hw thread");

        Self {
            cmd_tx: Some(cmd_tx),
            thread: Some(handle),
        }
    }

    pub fn send(&self, cmd: HwCommand) {
        if let Some(tx) = &self.cmd_tx {
            let _ = tx.try_send(cmd);
        }
    }
}

impl Drop for MediaHwService {
    fn drop(&mut self) {
        if let Some(tx) = self.cmd_tx.take() {
            let _ = tx.try_send(HwCommand::Shutdown);
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn media_hw_thread(
    bus: EventBus,
    cmd_rx: Receiver<HwCommand>,
    mut monitors: Vec<MonitorInfo>,
    mut config: Config,
) {
    let com_ok = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).is_ok() };
    if !com_ok {
        warn!("CoInitializeEx(COINIT_MULTITHREADED) failed on media_hw thread");
    }

    let (rebind_tx, rebind_rx) = bounded::<()>(8);
    let mut audio = match AudioEndpointController::new(bus.clone(), rebind_tx) {
        Ok(ctrl) => {
            if let Some((level, muted)) = ctrl.current_state() {
                bus.emit(ShellEvent::Media(MediaEvent::VolumeChanged {
                    level,
                    muted,
                    show_hud: false,
                }));
            }
            Some(ctrl)
        }
        Err(err) => {
            warn!(error = %err, "CoreAudio endpoint initialization failed; volume HUD disabled");
            None
        }
    };

    let mut brightness = BrightnessRouter::new(&config);
    let mut last_ddc_write: HashMap<String, Instant> = HashMap::new();
    // Trailing-edge coalesced brightness updates waiting for cooldown expiry: monitor_id -> (val, is_delta).
    let mut deferred_brightness: HashMap<String, (i16, bool)> = HashMap::new();
    let mut last_mic_state: (bool, bool, Vec<String>) = (false, false, Vec::new());

    info!("media_hw service running");

    loop {
        let cooldown = Duration::from_millis(config.media_hw.ddc_cooldown_ms as u64);
        let mic_tick = after(Duration::from_millis(2500));
        let flush_timer = if deferred_brightness.is_empty() {
            never()
        } else {
            let min_wait = deferred_brightness
                .keys()
                .map(|id| {
                    last_ddc_write
                        .get(id)
                        .and_then(|t| cooldown.checked_sub(t.elapsed()))
                        .unwrap_or(Duration::ZERO)
                })
                .min()
                .unwrap_or(Duration::ZERO);
            after(min_wait)
        };

        select! {
            recv(mic_tick) -> _ => {
                if let Some(ctrl) = audio.as_ref() {
                    let cur = ctrl.query_mic_privacy_state();
                    if cur != last_mic_state {
                        last_mic_state = cur;
                        bus.emit(ShellEvent::AudioMixerChanged(ctrl.query_mixer_snapshot()));
                    }
                }
            }
            recv(flush_timer) -> _ => {
                let ready_ids: Vec<String> = deferred_brightness
                    .keys()
                    .filter(|id| {
                        last_ddc_write
                            .get(*id)
                            .map(|t| t.elapsed() >= cooldown)
                            .unwrap_or(true)
                    })
                    .cloned()
                    .collect();

                for monitor_id in ready_ids {
                    if let Some((val, is_delta)) = deferred_brightness.remove(&monitor_id) {
                        apply_brightness_update(
                            &monitor_id,
                            val,
                            is_delta,
                            &monitors,
                            &config,
                            &mut brightness,
                            &mut last_ddc_write,
                            &bus,
                        );
                    }
                }
            }
            recv(rebind_rx) -> msg => {
                if msg.is_err() {
                    break;
                }
                if let Some(ctrl) = audio.as_mut() {
                    if let Err(err) = ctrl.rebind_default_device() {
                        warn!(error = %err, "failed to rebind default audio device");
                    } else {
                        if let Some((level, muted)) = ctrl.current_state() {
                            bus.emit(ShellEvent::Media(MediaEvent::VolumeChanged {
                                level,
                                muted,
                                show_hud: false,
                            }));
                        }
                        bus.emit(ShellEvent::AudioMixerChanged(ctrl.query_mixer_snapshot()));
                    }
                }
            }
            recv(cmd_rx) -> msg => {
                let Ok(first_cmd) = msg else { break; };
                // Drain and coalesce rapid bursts (latest-wins for volume/brightness).
                let mut batch = vec![first_cmd];
                while let Ok(next) = cmd_rx.try_recv() {
                    batch.push(next);
                }

                let mut should_exit = false;
                let mut pending_brightness: HashMap<String, i16> = HashMap::new();
                let mut brightness_is_delta: HashMap<String, bool> = HashMap::new();

                for cmd in batch {
                    match cmd {
                        HwCommand::Shutdown => {
                            should_exit = true;
                            break;
                        }
                        HwCommand::SetVolume(v) => {
                            if let Some(ctrl) = audio.as_ref() {
                                let _ = ctrl.set_volume(v.clamp(0.0, 1.0));
                            }
                        }
                        HwCommand::AdjustVolume(delta) => {
                            if let Some(ctrl) = audio.as_ref() {
                                if let Some((cur, _)) = ctrl.current_state() {
                                    let _ = ctrl.set_volume((cur + delta).clamp(0.0, 1.0));
                                }
                            }
                        }
                        HwCommand::ToggleMute => {
                            if let Some(ctrl) = audio.as_ref() {
                                let _ = ctrl.toggle_mute();
                            }
                        }
                        HwCommand::RefreshAudioMixer => {
                            if let Some(ctrl) = audio.as_ref() {
                                bus.emit(ShellEvent::AudioMixerChanged(
                                    ctrl.query_mixer_snapshot(),
                                ));
                            }
                        }
                        HwCommand::SetDefaultAudioOutput(device_id) => {
                            if let Some(ctrl) = audio.as_mut() {
                                let _ = ctrl.set_default_output(&device_id);
                                let _ = ctrl.rebind_default_device();
                                if let Some((level, muted)) = ctrl.current_state() {
                                    bus.emit(ShellEvent::Media(MediaEvent::VolumeChanged {
                                        level,
                                        muted,
                                        show_hud: false,
                                    }));
                                }
                                bus.emit(ShellEvent::AudioMixerChanged(
                                    ctrl.query_mixer_snapshot(),
                                ));
                            }
                        }
                        HwCommand::SetDefaultAudioInput(device_id) => {
                            if let Some(ctrl) = audio.as_ref() {
                                let _ = ctrl.set_default_input(&device_id);
                                last_mic_state = ctrl.query_mic_privacy_state();
                                bus.emit(ShellEvent::AudioMixerChanged(
                                    ctrl.query_mixer_snapshot(),
                                ));
                            }
                        }
                        HwCommand::ToggleMicMute => {
                            if let Some(ctrl) = audio.as_ref() {
                                let _ = ctrl.toggle_mic_mute();
                                last_mic_state = ctrl.query_mic_privacy_state();
                                bus.emit(ShellEvent::AudioMixerChanged(
                                    ctrl.query_mixer_snapshot(),
                                ));
                            }
                        }
                        HwCommand::SetAppVolume { session_id, level } => {
                            if let Some(ctrl) = audio.as_ref() {
                                let _ = ctrl.set_app_volume(&session_id, level);
                                bus.emit(ShellEvent::AudioMixerChanged(
                                    ctrl.query_mixer_snapshot(),
                                ));
                            }
                        }
                        HwCommand::ToggleAppMute { session_id } => {
                            if let Some(ctrl) = audio.as_ref() {
                                let _ = ctrl.toggle_app_mute(&session_id);
                                bus.emit(ShellEvent::AudioMixerChanged(
                                    ctrl.query_mixer_snapshot(),
                                ));
                            }
                        }
                        HwCommand::SetBrightness { monitor_id, level } => {
                            pending_brightness.insert(monitor_id.clone(), level as i16);
                            brightness_is_delta.insert(monitor_id, false);
                        }
                        HwCommand::AdjustBrightness { monitor_id, delta } => {
                            let is_delta = brightness_is_delta.entry(monitor_id.clone()).or_insert(true);
                            if *is_delta {
                                *pending_brightness.entry(monitor_id).or_insert(0) += delta as i16;
                            } else if let Some(abs) = pending_brightness.get_mut(&monitor_id) {
                                *abs = (*abs + delta as i16).clamp(0, 100);
                            }
                        }
                        HwCommand::SyncMonitors { monitors: new_mons, config: new_cfg } => {
                            monitors = new_mons;
                            config = *new_cfg;
                            deferred_brightness.clear();
                            brightness.reset_on_topology_change(&config);
                        }
                    }
                }

                if should_exit {
                    break;
                }

                let cooldown = Duration::from_millis(config.media_hw.ddc_cooldown_ms as u64);
                for (monitor_id, val) in pending_brightness {
                    let is_delta = *brightness_is_delta.get(&monitor_id).unwrap_or(&false);
                    if let Some(prev) = last_ddc_write.get(&monitor_id) {
                        if prev.elapsed() < cooldown {
                            // Coalesce into trailing-edge deferred slot so final value is never lost.
                            let entry = deferred_brightness
                                .entry(monitor_id.clone())
                                .or_insert((0, is_delta));
                            if is_delta && entry.1 {
                                entry.0 = (entry.0 + val).clamp(-100, 100);
                            } else if is_delta && !entry.1 {
                                entry.0 = (entry.0 + val).clamp(0, 100);
                            } else {
                                *entry = (val, false);
                            }
                            debug!(monitor = %monitor_id, "deferred brightness update for trailing-edge cooldown flush");
                            continue;
                        }
                    }

                    deferred_brightness.remove(&monitor_id);
                    apply_brightness_update(
                        &monitor_id,
                        val,
                        is_delta,
                        &monitors,
                        &config,
                        &mut brightness,
                        &mut last_ddc_write,
                        &bus,
                    );
                }
            }
        }
    }

    drop(audio);
    if com_ok {
        unsafe { CoUninitialize() };
    }
    info!("media_hw service stopped");
}

#[allow(clippy::too_many_arguments)]
fn apply_brightness_update(
    monitor_id: &str,
    val: i16,
    is_delta: bool,
    monitors: &[MonitorInfo],
    config: &Config,
    brightness: &mut BrightnessRouter,
    last_ddc_write: &mut HashMap<String, Instant>,
    bus: &EventBus,
) {
    let Some(mon) = monitors.iter().find(|m| m.id == monitor_id) else {
        return;
    };

    let res = if is_delta {
        brightness.adjust_brightness(mon, val.clamp(-100, 100) as i8, config)
    } else {
        brightness.set_brightness(mon, val.clamp(0, 100) as u8, config)
    };

    last_ddc_write.insert(monitor_id.to_string(), Instant::now());
    match res {
        Ok((new_level, source)) => {
            bus.emit(ShellEvent::Media(MediaEvent::BrightnessChanged {
                monitor_id: monitor_id.to_string(),
                level: new_level,
                source,
                show_hud: true,
            }));
        }
        Err(err) => {
            debug!(monitor = %monitor_id, error = %err, "brightness update skipped/failed");
            if matches!(err.source_kind(), BrightnessSource::DdcCi) {
                bus.emit(ShellEvent::Media(MediaEvent::DdcError {
                    monitor_id: monitor_id.to_string(),
                    reason: err.to_string(),
                }));
            }
        }
    }
}

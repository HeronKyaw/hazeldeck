use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::Duration;

use crossbeam_channel::bounded;
use thiserror::Error;
use tracing::{debug, warn};
use windows::Win32::Devices::Display::{
    DestroyPhysicalMonitors, GetNumberOfPhysicalMonitorsFromHMONITOR,
    GetPhysicalMonitorsFromHMONITOR, GetVCPFeatureAndVCPFeatureReply, PHYSICAL_MONITOR,
    SetVCPFeature,
};
use windows::Win32::Graphics::Gdi::HMONITOR;
use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_REMOTESESSION};

const VCP_LUMINANCE: u8 = 0x10;
const MAX_IN_FLIGHT_DDC_THREADS: usize = 4;

static IN_FLIGHT_DDC_THREADS: AtomicUsize = AtomicUsize::new(0);

#[derive(Debug, Error)]
pub enum DdcError {
    #[error("DDC-CI opted out for monitor {0}")]
    OptedOut(String),
    #[error("DDC-CI disabled in RDP/remote session")]
    RemoteSession,
    #[error("DDC-CI circuit breaker open for monitor {0}")]
    CircuitOpen(String),
    #[error("DDC-CI worker saturated ({0} hung calls in flight)")]
    TooManyInFlight(usize),
    #[error("DDC-CI call timed out after {0} ms")]
    Timeout(u32),
    #[error("DDC-CI Win32 error: {0}")]
    Win32(String),
}

#[inline]
pub fn is_remote_session() -> bool {
    unsafe { GetSystemMetrics(SM_REMOTESESSION) != 0 }
}

struct InFlightGuard;

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        IN_FLIGHT_DDC_THREADS.fetch_sub(1, Ordering::AcqRel);
    }
}

pub trait DdcBackend: Send + Sync {
    fn get_brightness(&self, hmonitor: isize) -> Result<u8, DdcError>;
    fn set_brightness(&self, hmonitor: isize, level: u8) -> Result<(), DdcError>;
}

/// Real Win32 DXVA2 DDC-CI backend.
#[derive(Default, Clone, Copy)]
pub struct Win32DdcBackend;

impl DdcBackend for Win32DdcBackend {
    fn get_brightness(&self, hmonitor: isize) -> Result<u8, DdcError> {
        let hmon = HMONITOR(hmonitor as *mut _);
        with_first_physical_monitor(hmon, |phys| unsafe {
            let mut current: u32 = 0;
            let mut max: u32 = 100;
            let ok = GetVCPFeatureAndVCPFeatureReply(
                phys,
                VCP_LUMINANCE,
                None,
                &mut current,
                Some(&mut max),
            );
            if ok == 0 {
                return Err(DdcError::Win32(
                    "GetVCPFeatureAndVCPFeatureReply returned 0".into(),
                ));
            }
            let normalized = if max > 0 {
                ((current as f32 / max as f32) * 100.0).round() as u8
            } else {
                current.min(100) as u8
            };
            Ok(normalized.min(100))
        })
    }

    fn set_brightness(&self, hmonitor: isize, level: u8) -> Result<(), DdcError> {
        let hmon = HMONITOR(hmonitor as *mut _);
        with_first_physical_monitor(hmon, |phys| unsafe {
            let ok = SetVCPFeature(phys, VCP_LUMINANCE, level.min(100) as u32);
            if ok == 0 {
                return Err(DdcError::Win32("SetVCPFeature returned 0".into()));
            }
            Ok(())
        })
    }
}

fn with_first_physical_monitor<T>(
    hmonitor: HMONITOR,
    f: impl FnOnce(windows::Win32::Foundation::HANDLE) -> Result<T, DdcError>,
) -> Result<T, DdcError> {
    unsafe {
        let mut count: u32 = 0;
        GetNumberOfPhysicalMonitorsFromHMONITOR(hmonitor, &mut count)
            .map_err(|e| DdcError::Win32(e.to_string()))?;
        if count == 0 {
            return Err(DdcError::Win32("no physical monitors found".into()));
        }

        let mut monitors = vec![PHYSICAL_MONITOR::default(); count as usize];
        GetPhysicalMonitorsFromHMONITOR(hmonitor, &mut monitors)
            .map_err(|e| DdcError::Win32(e.to_string()))?;

        let result = f(monitors[0].hPhysicalMonitor);
        let _ = DestroyPhysicalMonitors(&monitors);
        result
    }
}

/// Timeout-bounded, circuit-breaker-guarded DDC-CI coordinator.
pub struct GuardedDdcController<B: DdcBackend + 'static = Win32DdcBackend> {
    backend: std::sync::Arc<B>,
    timeout_ms: u32,
    max_failures: u32,
    failures: HashMap<String, u32>,
}

impl<B: DdcBackend + 'static> GuardedDdcController<B> {
    pub fn new(backend: B, timeout_ms: u32, max_failures: u32) -> Self {
        Self {
            backend: std::sync::Arc::new(backend),
            timeout_ms,
            max_failures: max_failures.max(1),
            failures: HashMap::new(),
        }
    }

    pub fn update_limits(&mut self, timeout_ms: u32, max_failures: u32) {
        self.timeout_ms = timeout_ms;
        self.max_failures = max_failures.max(1);
    }

    pub fn reset_circuit_breakers(&mut self) {
        self.failures.clear();
    }

    pub fn is_circuit_open(&self, monitor_id: &str) -> bool {
        self.failures.get(monitor_id).copied().unwrap_or(0) >= self.max_failures
    }

    pub fn get_brightness(
        &mut self,
        monitor_id: &str,
        hmonitor: isize,
        opted_out: bool,
    ) -> Result<u8, DdcError> {
        if opted_out {
            return Err(DdcError::OptedOut(monitor_id.to_string()));
        }
        if is_remote_session() {
            return Err(DdcError::RemoteSession);
        }
        if self.is_circuit_open(monitor_id) {
            return Err(DdcError::CircuitOpen(monitor_id.to_string()));
        }

        let backend = std::sync::Arc::clone(&self.backend);
        let res = run_with_timeout(self.timeout_ms, move || backend.get_brightness(hmonitor));
        self.record_outcome(monitor_id, &res);
        res
    }

    pub fn set_brightness(
        &mut self,
        monitor_id: &str,
        hmonitor: isize,
        level: u8,
        opted_out: bool,
    ) -> Result<(), DdcError> {
        if opted_out {
            return Err(DdcError::OptedOut(monitor_id.to_string()));
        }
        if is_remote_session() {
            return Err(DdcError::RemoteSession);
        }
        if self.is_circuit_open(monitor_id) {
            return Err(DdcError::CircuitOpen(monitor_id.to_string()));
        }

        let backend = std::sync::Arc::clone(&self.backend);
        let res = run_with_timeout(self.timeout_ms, move || {
            backend.set_brightness(hmonitor, level)
        });
        self.record_outcome(monitor_id, &res);
        res
    }

    fn record_outcome<T>(&mut self, monitor_id: &str, res: &Result<T, DdcError>) {
        match res {
            Ok(_) => {
                self.failures.remove(monitor_id);
            }
            Err(err) => {
                let count = self.failures.entry(monitor_id.to_string()).or_insert(0);
                *count += 1;
                if *count >= self.max_failures {
                    warn!(
                        monitor = monitor_id,
                        failures = *count,
                        error = %err,
                        "DDC-CI circuit breaker tripped; skipping monitor until display topology changes"
                    );
                } else {
                    debug!(monitor = monitor_id, failures = *count, error = %err, "DDC-CI call failed");
                }
            }
        }
    }
}

fn run_with_timeout<T: Send + 'static>(
    timeout_ms: u32,
    f: impl FnOnce() -> Result<T, DdcError> + Send + 'static,
) -> Result<T, DdcError> {
    let prev = IN_FLIGHT_DDC_THREADS.fetch_add(1, Ordering::AcqRel);
    if prev >= MAX_IN_FLIGHT_DDC_THREADS {
        IN_FLIGHT_DDC_THREADS.fetch_sub(1, Ordering::AcqRel);
        return Err(DdcError::TooManyInFlight(prev));
    }

    let (tx, rx) = bounded(1);
    let spawned = thread::Builder::new()
        .name("hazeldeck-ddc-call".to_string())
        .spawn(move || {
            let _guard = InFlightGuard;
            let _ = tx.send(f());
        });

    if let Err(e) = spawned {
        IN_FLIGHT_DDC_THREADS.fetch_sub(1, Ordering::AcqRel);
        return Err(DdcError::Win32(e.to_string()));
    }

    match rx.recv_timeout(Duration::from_millis(timeout_ms as u64)) {
        Ok(result) => result,
        Err(_) => Err(DdcError::Timeout(timeout_ms)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    struct SlowFailingBackend {
        calls: AtomicU32,
        sleep_ms: u64,
    }

    impl DdcBackend for SlowFailingBackend {
        fn get_brightness(&self, _hmonitor: isize) -> Result<u8, DdcError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            thread::sleep(Duration::from_millis(self.sleep_ms));
            Ok(50)
        }

        fn set_brightness(&self, _hmonitor: isize, _level: u8) -> Result<(), DdcError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            thread::sleep(Duration::from_millis(self.sleep_ms));
            Ok(())
        }
    }

    #[test]
    fn circuit_breaker_trips_after_consecutive_timeouts() {
        let backend = SlowFailingBackend {
            calls: AtomicU32::new(0),
            sleep_ms: 150,
        };
        let mut ctrl = GuardedDdcController::new(backend, 30, 3);

        for _ in 0..3 {
            let err = ctrl.set_brightness("MON1", 1, 50, false).unwrap_err();
            assert!(matches!(err, DdcError::Timeout(30)));
        }
        assert!(ctrl.is_circuit_open("MON1"));

        // 4th call must short-circuit immediately without hitting backend.
        let err = ctrl.set_brightness("MON1", 1, 60, false).unwrap_err();
        assert!(matches!(err, DdcError::CircuitOpen(_)));
        assert_eq!(ctrl.backend.calls.load(Ordering::SeqCst), 3);

        // Topology reset clears breaker.
        ctrl.reset_circuit_breakers();
        assert!(!ctrl.is_circuit_open("MON1"));
    }

    #[test]
    fn opted_out_monitor_never_calls_backend() {
        let backend = SlowFailingBackend {
            calls: AtomicU32::new(0),
            sleep_ms: 0,
        };
        let mut ctrl = GuardedDdcController::new(backend, 100, 3);
        let err = ctrl.set_brightness("MON2", 2, 50, true).unwrap_err();
        assert!(matches!(err, DdcError::OptedOut(_)));
        assert_eq!(ctrl.backend.calls.load(Ordering::SeqCst), 0);
    }
}

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};

use crossbeam_channel::{Receiver, Sender, TrySendError, bounded};
use tracing::warn;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

use super::events::ShellEvent;

/// Custom Win32 message posted to the coordinator HWND when events are queued.
pub const WM_APP_BUS_WAKE: u32 = WM_APP + 1;

const BUS_CAPACITY: usize = 512;

struct BusShared {
    coordinator_hwnd: AtomicIsize,
    wake_pending: AtomicBool,
}

/// Cloneable producer handle for emitting typed `ShellEvent`s from any thread.
#[derive(Clone)]
pub struct EventBus {
    tx: Sender<ShellEvent>,
    shared: Arc<BusShared>,
}

/// Main-thread consumer handle drained when `WM_APP_BUS_WAKE` fires.
pub struct EventBusReceiver {
    rx: Receiver<ShellEvent>,
    shared: Arc<BusShared>,
}

impl EventBus {
    pub fn new() -> (Self, EventBusReceiver) {
        let (tx, rx) = bounded(BUS_CAPACITY);
        let shared = Arc::new(BusShared {
            coordinator_hwnd: AtomicIsize::new(0),
            wake_pending: AtomicBool::new(false),
        });
        (
            Self {
                tx,
                shared: Arc::clone(&shared),
            },
            EventBusReceiver { rx, shared },
        )
    }

    /// Binds the Win32 coordinator window that receives `WM_APP_BUS_WAKE`.
    pub fn attach_hwnd(&self, hwnd: HWND) {
        self.shared
            .coordinator_hwnd
            .store(hwnd.0 as isize, Ordering::Release);
    }

    /// Non-blocking emit. Coalesces Win32 wakeups so bursts never flood the UI message queue.
    pub fn emit(&self, event: ShellEvent) {
        match self.tx.try_send(event) {
            Ok(()) => self.notify_ui(),
            Err(TrySendError::Full(_)) => {
                warn!("EventBus full (capacity {BUS_CAPACITY}); dropping event to avoid stalling producer");
                self.notify_ui();
            }
            Err(TrySendError::Disconnected(_)) => {}
        }
    }

    fn notify_ui(&self) {
        if !self.shared.wake_pending.swap(true, Ordering::AcqRel) {
            let raw = self.shared.coordinator_hwnd.load(Ordering::Acquire);
            if raw != 0 {
                let hwnd = HWND(raw as *mut _);
                unsafe {
                    let _ = PostMessageW(hwnd, WM_APP_BUS_WAKE, WPARAM(0), LPARAM(0));
                }
            }
        }
    }
}

impl EventBusReceiver {
    /// Drains all currently queued events and resets the wake flag.
    pub fn drain(&self) -> Vec<ShellEvent> {
        self.shared.wake_pending.store(false, Ordering::Release);
        let mut out = Vec::new();
        while let Ok(ev) = self.rx.try_recv() {
            out.push(ev);
        }
        out
    }

    pub fn is_empty(&self) -> bool {
        self.rx.is_empty()
    }

    #[cfg(test)]
    pub fn is_wake_pending(&self) -> bool {
        self.shared.wake_pending.load(Ordering::Acquire)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn burst_coalesces_wake_flag_and_drains_all() {
        let (bus, rx) = EventBus::new();
        for _ in 0..100 {
            bus.emit(ShellEvent::RecoveryRequested);
        }
        assert!(rx.is_wake_pending());

        let events = rx.drain();
        assert_eq!(events.len(), 100);
        assert!(!rx.is_wake_pending());
    }

    #[test]
    fn full_bus_never_blocks_or_panics() {
        let (bus, rx) = EventBus::new();
        for _ in 0..(BUS_CAPACITY + 64) {
            bus.emit(ShellEvent::RecoveryRequested);
        }
        let events = rx.drain();
        assert_eq!(events.len(), BUS_CAPACITY);
    }
}

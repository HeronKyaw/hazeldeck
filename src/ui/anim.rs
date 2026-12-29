#![allow(dead_code)]

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use windows::Win32::Foundation::BOOL;
use windows::Win32::UI::WindowsAndMessaging::{
    SPI_GETCLIENTAREAANIMATION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
};

use crate::config::ReducedMotionMode;

static REDUCED_MOTION: AtomicBool = AtomicBool::new(false);

/// Queries Windows "Show animations" (`SPI_GETCLIENTAREAANIMATION`) and applies the user's
/// `ReducedMotionMode` override. Call on startup, `WM_SETTINGCHANGE`, and config reload.
pub fn refresh_reduced_motion(mode: ReducedMotionMode) {
    let reduced = match mode {
        ReducedMotionMode::Always => true,
        ReducedMotionMode::Never => false,
        ReducedMotionMode::System => !query_windows_animations_enabled(),
    };
    REDUCED_MOTION.store(reduced, Ordering::Relaxed);
}

#[inline]
pub fn is_reduced_motion() -> bool {
    REDUCED_MOTION.load(Ordering::Relaxed)
}

fn query_windows_animations_enabled() -> bool {
    let mut enabled = BOOL(1);
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some((&mut enabled as *mut BOOL).cast::<c_void>()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
        .is_ok()
    };
    if ok { enabled.as_bool() } else { true }
}

/// Critically-damped / under-damped spring for smooth UI motion (magnification, sliders, bounce).
#[derive(Debug, Clone, Copy)]
pub struct Spring {
    pub value: f32,
    pub velocity: f32,
    pub target: f32,
    pub stiffness: f32,
    pub damping: f32,
}

impl Spring {
    pub const fn new(initial: f32, stiffness: f32, damping: f32) -> Self {
        Self {
            value: initial,
            velocity: 0.0,
            target: initial,
            stiffness,
            damping,
        }
    }

    /// Snappy spring suitable for hover magnification, selection rings, and HUD sliders.
    pub const fn snappy(initial: f32) -> Self {
        Self::new(initial, 380.0, 34.0)
    }

    /// Smooth spring suitable for overlays, dock auto-hide slide, and layout transitions.
    pub const fn smooth(initial: f32) -> Self {
        Self::new(initial, 260.0, 28.0)
    }

    /// Bouncy spring suitable for app launch bounce feedback.
    pub const fn bouncy(initial: f32) -> Self {
        Self::new(initial, 320.0, 14.0)
    }

    pub fn set_target(&mut self, target: f32) {
        self.target = target;
    }

    pub fn snap(&mut self, value: f32) {
        self.value = value;
        self.target = value;
        self.velocity = 0.0;
    }

    pub fn impulse(&mut self, dv: f32) {
        self.velocity += dv;
    }

    /// Advances the spring by `dt` seconds. Returns `true` if still moving.
    pub fn step(&mut self, dt: f32) -> bool {
        if is_reduced_motion() {
            self.value = self.target;
            self.velocity = 0.0;
            return false;
        }
        let dt = dt.clamp(0.001, 0.033);
        let force = -self.stiffness * (self.value - self.target);
        let damper = -self.damping * self.velocity;
        let accel = force + damper;
        self.velocity += accel * dt;
        self.value += self.velocity * dt;

        if self.is_settled() {
            self.value = self.target;
            self.velocity = 0.0;
            false
        } else {
            true
        }
    }

    #[inline]
    pub fn is_settled(&self) -> bool {
        (self.value - self.target).abs() < 0.002 && self.velocity.abs() < 0.01
    }
}

/// Time-based cubic-out tween for crisp fade/scale/slide entrances and exits.
#[derive(Debug, Clone, Copy)]
pub struct Tween {
    pub from: f32,
    pub to: f32,
    pub elapsed: f32,
    pub duration: f32,
}

impl Tween {
    pub const fn settled(value: f32) -> Self {
        Self {
            from: value,
            to: value,
            elapsed: 1.0,
            duration: 1.0,
        }
    }

    pub fn start(&mut self, from: f32, to: f32, duration_secs: f32) {
        self.from = from;
        self.to = to;
        self.duration = duration_secs.max(0.01);
        self.elapsed = if is_reduced_motion() { self.duration } else { 0.0 };
    }

    /// Advances tween by `dt` seconds. Returns `true` while still animating.
    pub fn step(&mut self, dt: f32) -> bool {
        if is_reduced_motion() {
            self.elapsed = self.duration;
            return false;
        }
        if self.elapsed >= self.duration {
            return false;
        }
        self.elapsed = (self.elapsed + dt.clamp(0.001, 0.05)).min(self.duration);
        self.elapsed < self.duration
    }

    #[inline]
    pub fn value(&self) -> f32 {
        let t = (self.elapsed / self.duration).clamp(0.0, 1.0);
        let eased = ease_out_cubic(t);
        self.from + (self.to - self.from) * eased
    }

    #[inline]
    pub fn is_active(&self) -> bool {
        self.elapsed < self.duration
    }
}

#[inline]
pub fn ease_out_cubic(t: f32) -> f32 {
    let inv = 1.0 - t.clamp(0.0, 1.0);
    1.0 - inv * inv * inv
}

/// Delta-time tracker clamped to 33ms so sleep/resume never causes physics jumps.
pub struct AnimClock {
    last: Instant,
}

impl AnimClock {
    pub fn new() -> Self {
        Self {
            last: Instant::now(),
        }
    }

    pub fn reset(&mut self) {
        self.last = Instant::now();
    }

    pub fn tick_dt(&mut self) -> f32 {
        let now = Instant::now();
        let dt = now.duration_since(self.last).as_secs_f32();
        self.last = now;
        dt.clamp(0.001, 0.033)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spring_converges_cleanly_and_settles() {
        let mut s = Spring::snappy(0.0);
        s.set_target(1.0);
        let mut steps = 0;
        while s.step(1.0 / 60.0) && steps < 200 {
            steps += 1;
        }
        assert!(steps < 100, "spring should settle well under 1.5s");
        assert!(s.is_settled());
        assert!((s.value - 1.0).abs() < 1e-4);
    }

    #[test]
    fn tween_eases_from_start_to_end() {
        let mut tw = Tween::settled(0.0);
        tw.start(0.0, 1.0, 0.16);
        assert!(tw.is_active());
        assert_eq!(tw.value(), 0.0);
        tw.step(0.04);
        tw.step(0.04);
        assert!(tw.value() > 0.7); // cubic-out is fast at start
        tw.step(0.04);
        tw.step(0.05);
        assert!(!tw.is_active());
        assert_eq!(tw.value(), 1.0);
    }

    #[test]
    fn reduced_motion_snaps_springs_and_tweens_immediately() {
        refresh_reduced_motion(ReducedMotionMode::Always);
        assert!(is_reduced_motion());
        let mut s = Spring::snappy(0.0);
        s.set_target(1.0);
        assert!(!s.step(1.0 / 60.0));
        assert_eq!(s.value, 1.0);

        let mut tw = Tween::settled(0.0);
        tw.start(0.0, 1.0, 0.25);
        assert!(!tw.is_active());
        assert_eq!(tw.value(), 1.0);

        refresh_reduced_motion(ReducedMotionMode::Never);
        assert!(!is_reduced_motion());
    }
}

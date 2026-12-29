//! Display-aware frame pacing for 60Hz / 120Hz (ProMotion) / high-refresh monitors.

use std::time::{Duration, Instant};

/// Fallback refresh rate when the windowing system does not report one (60 Hz).
pub const DEFAULT_REFRESH_MHZ: u32 = 60_000;
const MIN_REFRESH_MHZ: u32 = 30_000;
const MAX_REFRESH_MHZ: u32 = 240_000;
/// Displays above 65 Hz (90 Hz, 120 Hz ProMotion, 144 Hz, ...) benefit from triple-buffered drawables.
const HIGH_REFRESH_THRESHOLD_MHZ: u32 = 65_000;

/// Exact frame period for a monitor refresh rate reported in millihertz (e.g. `120_000` for 120 Hz).
pub fn frame_interval_for_refresh_mhz(refresh_mhz: Option<u32>) -> Duration {
    let mhz = match refresh_mhz {
        Some(v) if v > 0 => v.clamp(MIN_REFRESH_MHZ, MAX_REFRESH_MHZ),
        _ => DEFAULT_REFRESH_MHZ,
    };
    Duration::from_nanos(1_000_000_000_000 / mhz as u64)
}

/// Returns true when the display runs above standard 60 Hz (e.g. macOS 120 Hz ProMotion).
pub fn is_high_refresh_mhz(refresh_mhz: Option<u32>) -> bool {
    matches!(refresh_mhz, Some(v) if v > HIGH_REFRESH_THRESHOLD_MHZ)
}

/// Drift-free animation and redraw pacer locked to the active display's refresh cadence.
#[derive(Debug, Clone)]
pub struct FramePacer {
    last_frame: Instant,
    frame_interval: Duration,
    high_refresh: bool,
    /// When the frame now on its way to the screen was started.
    last_presented: Option<Instant>,
}

/// Timers and the display drift apart a little; a frame this early still finds a free buffer.
const PRESENT_TOLERANCE: Duration = Duration::from_millis(2);

impl FramePacer {
    pub fn new(now: Instant, refresh_mhz: Option<u32>) -> Self {
        Self {
            last_frame: now,
            frame_interval: frame_interval_for_refresh_mhz(refresh_mhz),
            high_refresh: is_high_refresh_mhz(refresh_mhz),
            last_presented: None,
        }
    }

    pub fn mark_presented(&mut self, now: Instant) {
        self.last_presented = Some(now);
    }

    /// Lets the next frame through at once (resize, window shown again).
    pub fn present_next_at_once(&mut self) {
        self.last_presented = None;
    }

    /// When to retry a frame the display could not show yet. Drawing it now would only block
    /// the main thread until the previous one reaches the screen.
    pub fn too_early(&self, now: Instant) -> Option<Instant> {
        let ready = self.last_presented? + self.frame_interval - PRESENT_TOLERANCE;
        (now < ready).then_some(ready)
    }

    /// Updates pacing for the window's current monitor. Returns `true` when the high-refresh
    /// tier changed (e.g. moving between a 60 Hz external monitor and a 120 Hz ProMotion display).
    pub fn update_refresh_mhz(&mut self, refresh_mhz: Option<u32>) -> bool {
        self.frame_interval = frame_interval_for_refresh_mhz(refresh_mhz);
        let high = is_high_refresh_mhz(refresh_mhz);
        let tier_changed = high != self.high_refresh;
        self.high_refresh = high;
        tier_changed
    }

    pub fn is_high_refresh(&self) -> bool {
        self.high_refresh
    }

    #[cfg(test)]
    pub fn frame_interval(&self) -> Duration {
        self.frame_interval
    }

    pub fn mark_rendered(&mut self, now: Instant) {
        self.last_frame = now;
    }

    /// Clamped elapsed seconds since the previous rendered frame for smooth frame-rate-independent
    /// easing from 20 Hz up to 240+ Hz.
    #[allow(dead_code)]
    pub fn dt_secs(&self, now: Instant) -> f32 {
        now.saturating_duration_since(self.last_frame)
            .as_secs_f32()
            .clamp(0.001, 0.05)
    }

    /// Computes whether a redraw is due now and the next wakeup deadline.
    ///
    /// Pass `requested_step = None` for smooth native-rate animations (120 Hz on ProMotion),
    /// or `Some(step)` for lower-frequency periodic animations (clamped to never exceed display Hz).
    pub fn pace(&self, now: Instant, requested_step: Option<Duration>) -> (bool, Instant) {
        let step = requested_step.map_or(self.frame_interval, |s| s.max(self.frame_interval));
        let next_frame = self.last_frame + step;
        if now >= next_frame {
            // Stay phase-locked when firing right on schedule; reset phase after long idle/hitch.
            let next_wake = if now < next_frame + step {
                next_frame + step
            } else {
                now + step
            };
            (true, next_wake)
        } else {
            (false, next_frame)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refresh_mhz_maps_to_exact_frame_period_and_clamps_bounds() {
        assert_eq!(
            frame_interval_for_refresh_mhz(Some(120_000)),
            Duration::from_nanos(8_333_333)
        );
        assert_eq!(
            frame_interval_for_refresh_mhz(Some(60_000)),
            Duration::from_nanos(16_666_666)
        );
        assert_eq!(
            frame_interval_for_refresh_mhz(None),
            Duration::from_nanos(16_666_666)
        );
        assert_eq!(
            frame_interval_for_refresh_mhz(Some(0)),
            Duration::from_nanos(16_666_666)
        );
        // Clamp out-of-range refresh reports safely to 30..=240 Hz.
        assert_eq!(
            frame_interval_for_refresh_mhz(Some(5_000)),
            Duration::from_nanos(1_000_000_000_000 / 30_000)
        );
        assert_eq!(
            frame_interval_for_refresh_mhz(Some(1_000_000)),
            Duration::from_nanos(1_000_000_000_000 / 240_000)
        );
    }

    #[test]
    fn high_refresh_detection_distinguishes_60hz_from_promotion() {
        assert!(!is_high_refresh_mhz(None));
        assert!(!is_high_refresh_mhz(Some(60_000)));
        assert!(is_high_refresh_mhz(Some(90_000)));
        assert!(is_high_refresh_mhz(Some(120_000)));
        assert!(is_high_refresh_mhz(Some(144_000)));
    }

    #[test]
    fn pacer_drives_120hz_without_drift_and_respects_slower_steps() {
        let t0 = Instant::now();
        let mut pacer = FramePacer::new(t0, Some(120_000));
        let period = pacer.frame_interval();
        assert!(pacer.is_high_refresh());

        // Before 8.33ms has elapsed: wait until exact deadline.
        let (due, wake) = pacer.pace(t0 + Duration::from_millis(4), None);
        assert!(!due);
        assert_eq!(wake, t0 + period);

        // Just past the deadline: redraw now and keep phase lock at t0 + 2*period.
        let (due, wake) = pacer.pace(t0 + period + Duration::from_micros(200), None);
        assert!(due);
        assert_eq!(wake, t0 + period * 2);

        // After a long idle gap: redraw now and anchor next wake from `now`, not the stale past.
        let late = t0 + Duration::from_millis(120);
        let (due, wake) = pacer.pace(late, None);
        assert!(due);
        assert_eq!(wake, late + period);

        // Slower periodic step (e.g. 85ms spinner) is honored as-is.
        let slow = Duration::from_millis(85);
        let (due, wake) = pacer.pace(t0 + Duration::from_millis(20), Some(slow));
        assert!(!due);
        assert_eq!(wake, t0 + slow);

        // Moving to a 60Hz display reports a tier change.
        assert!(pacer.update_refresh_mhz(Some(60_000)));
        assert!(!pacer.is_high_refresh());
        assert!(!pacer.update_refresh_mhz(Some(60_000)));
    }

    #[test]
    fn a_second_frame_waits_for_the_display_instead_of_blocking() {
        let t0 = Instant::now();
        let mut pacer = FramePacer::new(t0, Some(60_000));
        let ms = Duration::from_millis;
        assert_eq!(pacer.too_early(t0), None, "nothing on its way yet");

        pacer.mark_presented(t0);
        let retry = pacer.too_early(t0 + ms(5)).expect("the display is busy");
        assert!(retry > t0 + ms(5) && retry <= t0 + pacer.frame_interval());
        assert_eq!(pacer.too_early(retry), None);
        assert_eq!(pacer.too_early(t0 + pacer.frame_interval()), None);

        pacer.present_next_at_once();
        assert_eq!(pacer.too_early(t0 + ms(5)), None);
    }
}

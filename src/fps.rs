//! Zero-allocation rolling-window FPS tracker with idle-residency awareness.

use std::time::{Duration, Instant};

const RING_CAP: usize = 512;
const WINDOW: Duration = Duration::from_millis(500);
const DISPLAY_REFRESH: Duration = Duration::from_millis(200);
const IDLE_GAP: Duration = Duration::from_millis(350);

/// Tracks real presented frame rate without heap allocations.
pub struct FpsCounter {
    stamps: [Option<Instant>; RING_CAP],
    head: usize,
    len: usize,
    last_stamp: Option<Instant>,
    last_refresh: Instant,
    displayed_fps: f32,
    idle: bool,
}

impl Default for FpsCounter {
    fn default() -> Self {
        Self::new()
    }
}

impl FpsCounter {
    pub fn new() -> Self {
        Self {
            stamps: [None; RING_CAP],
            head: 0,
            len: 0,
            last_stamp: None,
            last_refresh: Instant::now() - DISPLAY_REFRESH,
            displayed_fps: 0.0,
            idle: true,
        }
    }

    /// Records a newly presented frame at `now`.
    pub fn record_frame_at(&mut self, now: Instant) {
        // If the app woke up from low-power idle sleep, restart the rolling window cleanly
        // so the previous sleeping gap does not drag the reported FPS down.
        let woke_from_idle = self
            .last_stamp
            .is_some_and(|prev| now.saturating_duration_since(prev) > IDLE_GAP);
        if woke_from_idle {
            self.len = 0;
            self.head = 0;
        }

        self.stamps[self.head] = Some(now);
        self.head = (self.head + 1) % RING_CAP;
        if self.len < RING_CAP {
            self.len += 1;
        }
        self.last_stamp = Some(now);

        if woke_from_idle || now.saturating_duration_since(self.last_refresh) >= DISPLAY_REFRESH {
            self.recompute(now);
        }
    }

    /// Records a presented frame at `Instant::now()`.
    pub fn record_frame(&mut self) {
        self.record_frame_at(Instant::now());
    }

    /// Marks the app as settled/idle when entering low-power sleep.
    pub fn mark_settled(&mut self, settled: bool) {
        if settled && self.len <= 1 {
            self.idle = true;
        }
    }

    fn recompute(&mut self, now: Instant) {
        self.last_refresh = now;
        let cutoff = now.checked_sub(WINDOW);
        let mut count = 0usize;
        let mut oldest: Option<Instant> = None;

        for i in 0..self.len {
            let idx = (self.head + RING_CAP - 1 - i) % RING_CAP;
            let Some(ts) = self.stamps[idx] else { continue };
            if cutoff.is_some_and(|c| ts < c) {
                break;
            }
            count += 1;
            oldest = Some(ts);
        }

        if count >= 2 {
            let span = oldest
                .map(|o| now.saturating_duration_since(o).as_secs_f32())
                .unwrap_or(0.0);
            if span > 1e-4 {
                self.displayed_fps = ((count - 1) as f32 / span).clamp(0.0, 9999.0);
                self.idle = false;
                return;
            }
        }
        self.idle = count <= 1;
        if self.idle {
            self.displayed_fps = 0.0;
        }
    }

    /// Current displayed FPS (smoothed over the rolling window).
    #[inline]
    pub fn fps(&self) -> f32 {
        self.displayed_fps
    }

    /// Returns true when the viewer is resting in low-power idle mode.
    #[inline]
    pub fn is_idle(&self) -> bool {
        self.idle
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn computes_accurate_rolling_fps_at_60hz() {
        let mut counter = FpsCounter::new();
        let t0 = Instant::now();
        for i in 0..30u64 {
            let ts = t0 + Duration::from_micros(i * 16_667);
            counter.record_frame_at(ts);
        }
        assert!(!counter.is_idle());
        assert!(
            (counter.fps() - 60.0).abs() < 2.0,
            "expected ~60 FPS, got {}",
            counter.fps()
        );
    }

    #[test]
    fn resets_cleanly_after_idle_sleep_gap() {
        let mut counter = FpsCounter::new();
        let t0 = Instant::now();
        counter.record_frame_at(t0);
        // Simulate a 2-second low-power sleep followed by 120 FPS bursts.
        let wake = t0 + Duration::from_secs(2);
        for i in 0..40u64 {
            let ts = wake + Duration::from_micros(i * 8_333);
            counter.record_frame_at(ts);
        }
        assert!(!counter.is_idle());
        assert!(
            (counter.fps() - 120.0).abs() < 3.0,
            "expected ~120 FPS after wake, got {}",
            counter.fps()
        );
    }
}

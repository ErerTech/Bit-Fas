//! Progress accounting shared by the upload and download paths.
//!
//! The desktop UI receives these snapshots at most every
//! [`PROGRESS_INTERVAL_MS`](crate::PROGRESS_INTERVAL_MS) milliseconds. They are
//! small and deliberately contain no file paths or tokens.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use serde::Serialize;

/// Which way the bytes are moving, from the host's point of view.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Direction {
    /// Host -> phone.
    Download,
    /// Phone -> host.
    Upload,
}

/// Lifecycle of a single transfer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TransferStatus {
    Active,
    Completed,
    Failed,
    Cancelled,
}

/// A throttled progress sample.
#[derive(Debug, Clone, Serialize)]
pub struct ProgressSnapshot {
    /// Transfer identifier: a shared-file id for downloads, an upload id for uploads.
    pub transfer_id: String,
    pub direction: Direction,
    pub status: TransferStatus,
    /// Display name only; never a filesystem path.
    pub name: String,
    pub transferred_bytes: u64,
    pub total_bytes: u64,
    /// Measured, never assumed. `0.0` while the first samples are too short.
    pub bytes_per_sec: f64,
    /// `None` when the speed is still unknown or the transfer is finished.
    pub eta_seconds: Option<f64>,
}

impl ProgressSnapshot {
    /// One flat constructor for the progress event so every field is named at
    /// the call site; folding it into a builder would only add indirection.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        transfer_id: impl Into<String>,
        direction: Direction,
        status: TransferStatus,
        name: impl Into<String>,
        transferred_bytes: u64,
        total_bytes: u64,
        bytes_per_sec: f64,
        eta_seconds: Option<f64>,
    ) -> Self {
        Self {
            transfer_id: transfer_id.into(),
            direction,
            status,
            name: name.into(),
            transferred_bytes,
            total_bytes,
            bytes_per_sec,
            eta_seconds,
        }
    }
}

/// Sliding-window throughput meter.
///
/// A short window reacts quickly to Wi-Fi hiccups while still being steady
/// enough to display. Tests drive it with explicit instants.
#[derive(Debug)]
pub struct SpeedMeter {
    window: Duration,
    samples: VecDeque<(Instant, u64)>,
}

impl Default for SpeedMeter {
    fn default() -> Self {
        Self::new(Duration::from_secs(3))
    }
}

impl SpeedMeter {
    pub fn new(window: Duration) -> Self {
        Self {
            window,
            samples: VecDeque::new(),
        }
    }

    pub fn record(&mut self, total_bytes: u64) {
        self.record_at(Instant::now(), total_bytes);
    }

    /// Record a cumulative byte count at an explicit instant.
    pub fn record_at(&mut self, now: Instant, total_bytes: u64) {
        if let Some((_, previous)) = self.samples.back() {
            if total_bytes < *previous {
                // Counter went backwards: a new transfer reused this meter.
                self.samples.clear();
            }
        }
        self.samples.push_back((now, total_bytes));

        let cutoff = now.checked_sub(self.window).unwrap_or(now);
        while self.samples.len() > 2 {
            let expired = self
                .samples
                .front()
                .map(|(at, _)| *at < cutoff)
                .unwrap_or(false);
            if !expired {
                break;
            }
            self.samples.pop_front();
        }
        // Keep the sample buffer tiny; 150 ms ticks over a 3 s window is ~20.
        while self.samples.len() > 128 {
            self.samples.pop_front();
        }
    }

    /// Measured bytes per second over the window (0.0 until it can be measured).
    pub fn bytes_per_sec(&self) -> f64 {
        let (Some(first), Some(last)) = (self.samples.front(), self.samples.back()) else {
            return 0.0;
        };
        let elapsed = last.0.saturating_duration_since(first.0).as_secs_f64();
        if elapsed <= 0.0 || last.1 <= first.1 {
            return 0.0;
        }
        (last.1 - first.1) as f64 / elapsed
    }

    /// Seconds remaining at the current measured speed, if it is known.
    pub fn eta_seconds(&self, transferred_bytes: u64, total_bytes: u64) -> Option<f64> {
        let speed = self.bytes_per_sec();
        if speed <= 0.0 || transferred_bytes >= total_bytes {
            return None;
        }
        Some((total_bytes - transferred_bytes) as f64 / speed)
    }
}

/// Emit-at-most-every-`interval` gate for progress events.
#[derive(Debug)]
pub struct ProgressThrottle {
    interval: Duration,
    last_emit: Option<Instant>,
}

impl ProgressThrottle {
    pub fn new(interval: Duration) -> Self {
        Self {
            interval,
            last_emit: None,
        }
    }

    /// True when an event should be emitted now.
    pub fn should_emit(&mut self) -> bool {
        self.should_emit_at(Instant::now())
    }

    pub fn should_emit_at(&mut self, now: Instant) -> bool {
        match self.last_emit {
            Some(last) if now.saturating_duration_since(last) < self.interval => false,
            _ => {
                self.last_emit = Some(now);
                true
            }
        }
    }

    /// Allow the next call to emit immediately (used for terminal states).
    pub fn reset(&mut self) {
        self.last_emit = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speed_needs_two_samples() {
        let mut meter = SpeedMeter::new(Duration::from_secs(3));
        assert_eq!(meter.bytes_per_sec(), 0.0);
        let start = Instant::now();
        meter.record_at(start, 0);
        assert_eq!(meter.bytes_per_sec(), 0.0);
    }

    #[test]
    fn speed_is_measured_over_the_window() {
        let mut meter = SpeedMeter::new(Duration::from_secs(3));
        let start = Instant::now();
        meter.record_at(start, 0);
        meter.record_at(start + Duration::from_millis(1000), 10_000_000);
        // 10 MB in 1 s = 10 MB/s.
        assert!((meter.bytes_per_sec() - 10_000_000.0).abs() < 1.0);
    }

    #[test]
    fn old_samples_leave_the_window() {
        let mut meter = SpeedMeter::new(Duration::from_secs(2));
        let start = Instant::now();
        meter.record_at(start, 0);
        meter.record_at(start + Duration::from_millis(500), 1_000_000);
        // Slow first half, then fast: the slow samples must age out.
        meter.record_at(start + Duration::from_millis(4000), 21_000_000);
        let speed = meter.bytes_per_sec();
        assert!(speed > 5_000_000.0, "unexpected speed {speed}");
        assert!(speed < 20_000_001.0);
    }

    #[test]
    fn eta_uses_the_measured_speed() {
        let mut meter = SpeedMeter::new(Duration::from_secs(3));
        let start = Instant::now();
        meter.record_at(start, 0);
        meter.record_at(start + Duration::from_secs(1), 1_000_000);
        let eta = meter.eta_seconds(1_000_000, 4_000_000).unwrap();
        assert!((eta - 3.0).abs() < 0.01);
        assert_eq!(meter.eta_seconds(4_000_000, 4_000_000), None);
    }

    #[test]
    fn counter_reset_is_handled() {
        let mut meter = SpeedMeter::new(Duration::from_secs(3));
        let start = Instant::now();
        meter.record_at(start, 5_000_000);
        meter.record_at(start + Duration::from_millis(100), 0);
        assert_eq!(meter.bytes_per_sec(), 0.0);
    }

    #[test]
    fn throttle_respects_the_interval() {
        let mut throttle = ProgressThrottle::new(Duration::from_millis(150));
        let start = Instant::now();
        assert!(throttle.should_emit_at(start));
        assert!(!throttle.should_emit_at(start + Duration::from_millis(10)));
        assert!(!throttle.should_emit_at(start + Duration::from_millis(149)));
        assert!(throttle.should_emit_at(start + Duration::from_millis(150)));
        assert!(!throttle.should_emit_at(start + Duration::from_millis(200)));
        throttle.reset();
        assert!(throttle.should_emit_at(start + Duration::from_millis(200)));
    }
}

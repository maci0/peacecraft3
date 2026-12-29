//! Bounded age bands: recent frames remain individual; older pairs fold into peaks.
use std::collections::VecDeque;

pub(super) const BANDS: usize = 6;
pub(super) const COLUMNS: usize = 32;
pub(super) const SAMPLES: usize = BANDS * COLUMNS;

#[derive(Default, Clone, Copy)]
struct Sample {
    peak: f64,
    frames: usize,
}

/// Frames the summary covers: enough for its slowest 1% to be ten frames.
const RECENT: usize = 1000;

pub(super) struct History {
    bands: [VecDeque<Sample>; BANDS],
    /// The latest frame times, unfolded.
    recent: VecDeque<f64>,
}

impl Default for History {
    fn default() -> Self {
        Self {
            bands: std::array::from_fn(|_| VecDeque::with_capacity(COLUMNS + 1)),
            recent: VecDeque::with_capacity(RECENT),
        }
    }
}

/// Frame-time budget thresholds (milliseconds).
pub(super) const TARGET_120_MS: f64 = 1000.0 / 120.0;
pub(super) const TARGET_60_MS: f64 = 1000.0 / 60.0;
pub(super) const TARGET_30_MS: f64 = 1000.0 / 30.0;

/// Frames synchronized to a display land slightly either side of its interval,
/// so a tier admits this much over its budget.
const PACING_SLACK: f64 = 1.05;

/// The fastest target rate a frame time keeps up with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PacingTier {
    Fps120,
    Fps60,
    Fps30,
    Below30,
}

impl PacingTier {
    pub(super) fn from_ms(ms: f64) -> Self {
        if ms <= TARGET_120_MS * PACING_SLACK {
            Self::Fps120
        } else if ms <= TARGET_60_MS * PACING_SLACK {
            Self::Fps60
        } else if ms <= TARGET_30_MS * PACING_SLACK {
            Self::Fps30
        } else {
            Self::Below30
        }
    }

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Fps120 => "120 FPS",
            Self::Fps60 => "60 FPS",
            Self::Fps30 => "30 FPS",
            Self::Below30 => "UNDER 30",
        }
    }
}

/// Frame pacing over the latest [`RECENT`] frames.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Summary {
    pub(super) p95_ms: f64,
    /// Mean rate of the slowest 1% of frames; none before there are 100.
    pub(super) one_percent_low_fps: Option<f64>,
    /// Mean change from one frame to the next.
    pub(super) jitter_ms: f64,
    pub(super) peak_ms: f64,
}

impl History {
    pub(super) fn clear(&mut self) {
        for band in &mut self.bands {
            band.clear();
        }
        self.recent.clear();
    }

    /// Stores a finite, non-negative sample only; a non-finite or negative
    /// reading is dropped, never stored as a zero reading.
    pub(super) fn push(&mut self, milliseconds: f64) -> bool {
        if !milliseconds.is_finite() || milliseconds < 0.0 {
            return false;
        }
        if self.recent.len() == RECENT {
            self.recent.pop_front();
        }
        self.recent.push_back(milliseconds);
        let mut sample = Sample {
            peak: milliseconds,
            frames: 1,
        };
        for band in &mut self.bands {
            band.push_back(sample);
            if band.len() <= COLUMNS {
                break;
            }
            let first = band.pop_front().unwrap();
            let second = band.pop_front().unwrap();
            sample = Sample {
                peak: first.peak.max(second.peak),
                frames: first.frames + second.frames,
            };
            // Overflow from the oldest band expires; memory never grows with uptime.
        }
        true
    }

    /// Returns normalized bar heights (`0..=100`), raw milliseconds per column,
    /// the graph ceiling in ms, and total represented frame count.
    pub(super) fn graph_with_ms(&self) -> ([f32; SAMPLES], [f64; SAMPLES], f64, usize) {
        let mut values = [0.0_f64; SAMPLES];
        let mut frames = 0;
        for (value, sample) in values
            .iter_mut()
            .rev()
            .zip(self.bands.iter().flat_map(|band| band.iter().rev()))
        {
            *value = sample.peak;
            frames += sample.frames;
        }
        let ceiling = values.iter().copied().fold(1.0_f64, f64::max).ceil();
        (
            values.map(|value| (value / ceiling * 100.0) as f32),
            values,
            ceiling,
            frames,
        )
    }

    #[cfg(test)]
    pub(super) fn graph(&self) -> ([f32; SAMPLES], f64, usize) {
        let (heights, _, ceiling, frames) = self.graph_with_ms();
        (heights, ceiling, frames)
    }

    /// Summarizes the latest [`RECENT`] frames without heap allocation.
    pub(super) fn summary(&self) -> Option<Summary> {
        let count = self.recent.len();
        if count == 0 {
            return None;
        }
        let mut sorted = [0.0_f64; RECENT];
        let sorted = &mut sorted[..count];
        for (slot, ms) in sorted.iter_mut().zip(&self.recent) {
            *slot = *ms;
        }
        let steps = sorted.windows(2).map(|pair| (pair[1] - pair[0]).abs());
        let jitter_ms = steps.sum::<f64>() / (count - 1).max(1) as f64;
        sorted.sort_unstable_by(f64::total_cmp);
        let slowest = &sorted[count - count / 100..];
        let slowest_ms = slowest.iter().sum::<f64>() / slowest.len() as f64;
        Some(Summary {
            p95_ms: sorted[(count * 95).div_ceil(100) - 1],
            one_percent_low_fps: (slowest_ms > 0.0).then_some(1000.0 / slowest_ms),
            jitter_ms,
            peak_ms: sorted[count - 1],
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folds_only_oldest_pairs_preserving_peaks_and_live_resolution() {
        let mut history = History::default();
        history.push(100.0);
        for value in 1..=32 {
            history.push(f64::from(value));
        }
        assert_eq!(history.bands[0].len(), 31);
        assert_eq!(history.bands[1].len(), 1);
        assert_eq!(history.bands[1][0].peak, 100.0);
        assert_eq!(history.bands[1][0].frames, 2);
        let (heights, ceiling, frames) = history.graph();
        assert_eq!((ceiling, frames), (100.0, 33));
        assert_eq!(heights[SAMPLES - history.bands[0].len() - 1], 100.0);
        assert_eq!(heights[SAMPLES - 1], 32.0);
    }

    #[test]
    fn long_stream_stays_bounded_and_newest_sample_is_never_aggregated() {
        let mut history = History::default();
        let capacities = history.bands.each_ref().map(VecDeque::capacity);
        for frame in 0..100_000 {
            history.push(f64::from(frame % 40));
        }
        for (index, band) in history.bands.iter().enumerate() {
            assert!(band.len() <= COLUMNS);
            assert_eq!(band.capacity(), capacities[index]);
            assert!(band.iter().all(|sample| sample.frames == 1 << index));
        }
        assert_eq!(history.bands[0].back().unwrap().peak, 39.0);
        let (_, _, frames) = history.graph();
        assert!(frames <= COLUMNS * ((1 << BANDS) - 1));
        assert!(frames > COLUMNS * ((1 << (BANDS - 1)) - 1));
        history.clear();
        assert!(!history.push(f64::NAN));
        assert!(!history.push(f64::INFINITY));
        assert!(!history.push(-1.0));
        assert_eq!(history.graph(), ([0.0; SAMPLES], 1.0, 0));
        assert!(history.push(0.0));
        assert_eq!(history.graph(), ([0.0; SAMPLES], 1.0, 1));
    }

    #[test]
    fn summary_reports_percentiles_jitter_and_pacing_tiers() {
        let mut history = History::default();
        assert_eq!(history.summary(), None);
        for _ in 0..10 {
            history.push(8.0);
        }
        let steady = history.summary().expect("steady summary");
        assert_eq!(steady.p95_ms, 8.0);
        assert_eq!(steady.peak_ms, 8.0);
        assert_eq!(steady.jitter_ms, 0.0);
        assert_eq!(steady.one_percent_low_fps, None);

        history.clear();
        for ms in [10.0, 12.0, 10.0, 14.0, 40.0] {
            history.push(ms);
        }
        let spiky = history.summary().expect("spiky summary");
        assert_eq!(spiky.peak_ms, 40.0);
        assert_eq!(spiky.p95_ms, 40.0);
        assert!((spiky.jitter_ms - (2.0 + 2.0 + 4.0 + 26.0) / 4.0).abs() < 1e-9);
        assert_eq!(PacingTier::from_ms(6.0), PacingTier::Fps120);
        assert_eq!(PacingTier::from_ms(16.0), PacingTier::Fps60);
        assert_eq!(PacingTier::from_ms(25.0), PacingTier::Fps30);
        assert_eq!(PacingTier::from_ms(50.0), PacingTier::Below30);
    }

    #[test]
    fn a_stutter_lowers_the_one_percent_low() {
        let mut history = History::default();
        for frame in 0..100 {
            history.push(if frame == 90 { 40.0 } else { 10.0 });
        }
        assert_eq!(history.summary().unwrap().one_percent_low_fps, Some(25.0));
        // It leaves the summary with the frame that caused it.
        for _ in 0..RECENT {
            history.push(10.0);
        }
        let steady = history.summary().unwrap();
        assert_eq!(steady.one_percent_low_fps, Some(100.0));
        assert_eq!(steady.peak_ms, 10.0);
        assert_eq!(history.recent.len(), RECENT);
    }

    #[test]
    fn a_steady_display_rate_keeps_one_tier() {
        for ms in [16.6, 16.7, 16.9] {
            assert_eq!(PacingTier::from_ms(ms), PacingTier::Fps60, "{ms}");
        }
    }
}

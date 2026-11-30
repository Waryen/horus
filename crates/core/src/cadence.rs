//! Recovers the game frame rate hidden inside a fixed-rate capture signal.

use std::collections::VecDeque;

use serde::{Deserialize, Serialize};

/// Mean absolute luma difference (0..=1) at or below which a frame repeats the previous one.
// ponytail: guessed noise floor; calibrate on the 4K S, then tune via `Cadence::new`.
pub const DEFAULT_REPEAT_THRESHOLD: f32 = 0.002;

/// Estimates within `SNAP` of one of these count as it, so a dropped frame does not show as 29 fps.
const COMMON_RATES: [u32; 7] = [24, 25, 30, 40, 50, 60, 120];
const SNAP: f64 = 1.5;

/// The user's game frame rate setting.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum GameFps {
    #[default]
    #[serde(rename = "auto")]
    Auto,
    #[serde(rename = "30")]
    Fps30,
    #[serde(rename = "40")]
    Fps40,
    #[serde(rename = "60")]
    Fps60,
}

impl GameFps {
    /// The frame rate to use: the override if set, otherwise the detected one.
    pub fn resolve(self, detected: Option<u32>) -> Option<u32> {
        match self {
            GameFps::Auto => detected,
            GameFps::Fps30 => Some(30),
            GameFps::Fps40 => Some(40),
            GameFps::Fps60 => Some(60),
        }
    }
}

pub struct Cadence {
    signal_fps: f64,
    threshold: f32,
    /// The last second of frames, `true` for new ones.
    window: VecDeque<bool>,
    repeat_run: usize,
    /// A rate that differs from `detected`, and how many new frames in a row agreed on it.
    candidate: (u32, usize),
    detected: Option<u32>,
}

impl Cadence {
    pub fn new(signal_fps: f64, threshold: f32) -> Self {
        Self {
            signal_fps,
            threshold,
            window: VecDeque::new(),
            repeat_run: 0,
            candidate: (0, 0),
            detected: None,
        }
    }

    pub fn detected(&self) -> Option<u32> {
        self.detected
    }

    /// Feeds one frame's difference from the previous frame. Returns `true` if the frame is new.
    pub fn push(&mut self, difference: f32) -> bool {
        let len = (self.signal_fps.round() as usize).max(1);
        let is_new = difference > self.threshold;
        if !is_new {
            self.repeat_run += 1;
            // Still for over 100 ms: a paused image, not a frame rate. Keep the last estimate.
            if self.repeat_run > len / 10 {
                self.window.clear();
                self.candidate = (0, 0);
                return false;
            }
        } else {
            self.repeat_run = 0;
        }

        if self.window.len() == len {
            self.window.pop_front();
        }
        self.window.push_back(is_new);

        // Only measure on new frames, so the start of a pause cannot drag the estimate down.
        if is_new && self.window.len() == len {
            let new = self.window.iter().filter(|&&n| n).count();
            self.settle(snap(new as f64 * self.signal_fps / len as f64), len / 2);
        }
        is_new
    }

    /// Takes the first estimate at once, and a change only after it holds, so a transition from
    /// 30 to 60 fps does not report every rate in between.
    fn settle(&mut self, rate: u32, hold: usize) {
        if self.detected.is_none_or(|d| d == rate) {
            self.detected = Some(rate);
            self.candidate = (0, 0);
            return;
        }
        if self.candidate.0 != rate {
            self.candidate = (rate, 0);
        }
        self.candidate.1 += 1;
        if self.candidate.1 >= hold {
            self.detected = Some(rate);
        }
    }
}

fn snap(raw: f64) -> u32 {
    COMMON_RATES
        .into_iter()
        .find(|&r| (raw - f64::from(r)).abs() <= SNAP)
        .unwrap_or(raw.round() as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NEW: f32 = 0.05;
    const SAME: f32 = 0.0;

    fn feed(c: &mut Cadence, pattern: &[f32], frames: usize) {
        for &d in pattern.iter().cycle().take(frames) {
            c.push(d);
        }
    }

    fn detect(signal: f64, pattern: &[f32]) -> Option<u32> {
        let mut c = Cadence::new(signal, DEFAULT_REPEAT_THRESHOLD);
        feed(&mut c, pattern, 300);
        c.detected()
    }

    #[test]
    fn classifies_new_and_repeated() {
        let mut c = Cadence::new(60.0, DEFAULT_REPEAT_THRESHOLD);
        assert!(c.push(NEW));
        assert!(!c.push(SAME));
        assert!(!c.push(DEFAULT_REPEAT_THRESHOLD));
    }

    #[test]
    fn thirty_in_sixty() {
        assert_eq!(detect(60.0, &[NEW, SAME]), Some(30));
        assert_eq!(detect(59.94, &[NEW, SAME]), Some(30));
    }

    #[test]
    fn sixty_in_sixty() {
        assert_eq!(detect(60.0, &[NEW]), Some(60));
    }

    #[test]
    fn forty_in_sixty() {
        assert_eq!(detect(60.0, &[NEW, NEW, SAME]), Some(40));
    }

    #[test]
    fn needs_a_full_second() {
        let mut c = Cadence::new(60.0, DEFAULT_REPEAT_THRESHOLD);
        feed(&mut c, &[NEW, SAME], 58);
        assert_eq!(c.detected(), None);
    }

    #[test]
    fn static_image_from_the_start_detects_nothing() {
        assert_eq!(detect(60.0, &[SAME]), None);
    }

    #[test]
    fn static_image_keeps_the_last_value() {
        let mut c = Cadence::new(60.0, DEFAULT_REPEAT_THRESHOLD);
        feed(&mut c, &[NEW, SAME], 300);
        for _ in 0..300 {
            c.push(SAME);
            assert_eq!(c.detected(), Some(30));
        }
        for &d in [NEW, SAME].iter().cycle().take(300) {
            c.push(d);
            assert_eq!(c.detected(), Some(30));
        }
    }

    #[test]
    fn capture_noise_on_repeats_is_ignored() {
        assert_eq!(detect(60.0, &[NEW, 0.0011, 0.09, 0.0019]), Some(30));
    }

    #[test]
    fn a_stray_noise_spike_does_not_move_the_estimate() {
        let mut pattern = [NEW, SAME].repeat(60);
        pattern[61] = NEW;
        assert_eq!(detect(60.0, &pattern), Some(30));
    }

    #[test]
    fn rate_change_skips_the_values_in_between() {
        let mut c = Cadence::new(60.0, DEFAULT_REPEAT_THRESHOLD);
        feed(&mut c, &[NEW, SAME], 300);
        let mut seen = vec![30];
        for _ in 0..300 {
            c.push(NEW);
            let rate = c.detected().unwrap();
            if seen.last() != Some(&rate) {
                seen.push(rate);
            }
        }
        assert_eq!(seen, [30, 60]);
    }

    #[test]
    fn override_replaces_detection_and_auto_restores_it() {
        assert_eq!(GameFps::Auto.resolve(Some(60)), Some(60));
        assert_eq!(GameFps::Fps30.resolve(Some(60)), Some(30));
        assert_eq!(GameFps::Fps40.resolve(None), Some(40));
        assert_eq!(GameFps::Fps60.resolve(Some(30)), Some(60));
        assert_eq!(GameFps::default().resolve(None), None);
    }
}

//! When to present real and generated frames.

use std::time::Duration;

use crate::multiplier::Multiplier;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Slot {
    /// Present time, counted from the presentation of the earlier source frame.
    pub offset: Duration,
    /// Position between the two source frames: 0 is the real earlier frame, else k/m.
    pub timestamp: f64,
}

/// The frames to present for one pair of source frames, evenly spaced.
/// The later source frame is the first slot of the next pair. `game_fps` must be above zero.
pub fn schedule(game_fps: u32, multiplier: Multiplier) -> Vec<Slot> {
    let m = multiplier.factor();
    let interval = Duration::from_secs(1) / (game_fps * m);
    (0..m)
        .map(|k| Slot {
            offset: interval * k,
            timestamp: f64::from(k) / f64::from(m),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(multiplier: Multiplier, timestamps: &[f64]) {
        let slots = schedule(30, multiplier);
        assert_eq!(
            slots.iter().map(|s| s.timestamp).collect::<Vec<_>>(),
            timestamps
        );
        let interval = Duration::from_secs(1) / (30 * multiplier.factor());
        for (k, slot) in slots.iter().enumerate() {
            assert_eq!(slot.offset, interval * k as u32);
        }
    }

    #[test]
    fn x2() {
        check(Multiplier::X2, &[0.0, 0.5]);
        assert_eq!(schedule(30, Multiplier::X2)[1].offset.as_micros(), 16_666);
    }

    #[test]
    fn x3() {
        check(Multiplier::X3, &[0.0, 1.0 / 3.0, 2.0 / 3.0]);
    }

    #[test]
    fn x4() {
        check(Multiplier::X4, &[0.0, 0.25, 0.5, 0.75]);
    }

    #[test]
    fn off_presents_only_the_real_frame() {
        check(Multiplier::Off, &[0.0]);
    }
}

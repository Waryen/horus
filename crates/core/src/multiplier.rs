//! Which frame generation multipliers fit a display.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Multiplier {
    #[default]
    Off,
    X2,
    X3,
    X4,
}

impl Multiplier {
    /// Output frames per game frame.
    pub fn factor(self) -> u32 {
        self as u32 + 1
    }

    /// `self` if offered, otherwise the highest offered multiplier, otherwise off.
    pub fn fit(self, offered: &[Multiplier]) -> Multiplier {
        if self == Multiplier::Off || offered.contains(&self) {
            self
        } else {
            offered.iter().copied().max().unwrap_or_default()
        }
    }
}

/// Monitors report rates like 59.94 or 143.86 for their nominal 60 and 144.
const REFRESH_TOLERANCE: f64 = 1.005;

/// The multipliers whose output rate is no higher than the refresh rate, lowest first.
pub fn offered(game_fps: u32, refresh_hz: f64) -> Vec<Multiplier> {
    [Multiplier::X2, Multiplier::X3, Multiplier::X4]
        .into_iter()
        .filter(|m| f64::from(game_fps * m.factor()) <= refresh_hz * REFRESH_TOLERANCE)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::Multiplier::{Off, X2, X3, X4};
    use super::*;

    #[test]
    fn offered_per_display_and_game_rate() {
        let cases: [(f64, u32, &[Multiplier]); 12] = [
            (60.0, 30, &[X2]),
            (60.0, 40, &[]),
            (60.0, 60, &[]),
            (120.0, 30, &[X2, X3, X4]),
            (120.0, 40, &[X2, X3]),
            (120.0, 60, &[X2]),
            (144.0, 30, &[X2, X3, X4]),
            (144.0, 40, &[X2, X3]),
            (144.0, 60, &[X2]),
            (165.0, 30, &[X2, X3, X4]),
            (165.0, 40, &[X2, X3, X4]),
            (165.0, 60, &[X2]),
        ];
        for (refresh, game, expected) in cases {
            assert_eq!(
                offered(game, refresh),
                expected,
                "{game} fps on {refresh} Hz"
            );
        }
    }

    #[test]
    fn fractional_refresh_counts_as_nominal() {
        assert_eq!(offered(30, 59.94), [X2]);
        assert_eq!(offered(30, 119.88), [X2, X3, X4]);
    }

    #[test]
    fn fit_falls_back_to_the_highest_offered() {
        assert_eq!(X4.fit(&[X2, X3]), X3);
        assert_eq!(X2.fit(&[X2, X3]), X2);
        assert_eq!(X2.fit(&[]), Off);
        assert_eq!(Off.fit(&[X2]), Off);
    }

    #[test]
    fn factors() {
        assert_eq!([Off, X2, X3, X4].map(Multiplier::factor), [1, 2, 3, 4]);
    }
}

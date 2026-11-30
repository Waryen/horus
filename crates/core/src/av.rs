//! Keeps audio in step with the delayed video.

use std::time::Duration;

use crate::multiplier::Multiplier;

/// The video pipeline's delay from capture to screen.
///
/// `processing` is the measured time to generate the frames, `present_queue` the time a frame
/// waits to reach the screen. With frame generation on, a frame is held until the next game frame
/// arrives. `game_fps` must be above zero.
pub fn video_delay(
    game_fps: u32,
    multiplier: Multiplier,
    processing: Duration,
    present_queue: Duration,
) -> Duration {
    if multiplier == Multiplier::Off {
        present_queue
    } else {
        Duration::from_secs(1) / game_fps + processing + present_queue
    }
}

/// How long to hold audio so it matches the video, given the delay the audio output already adds.
pub fn audio_delay(video: Duration, audio_output: Duration) -> Duration {
    video.saturating_sub(audio_output)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);

    #[test]
    fn audio_tracks_video_for_each_multiplier() {
        let frame = Duration::from_secs(1) / 30;
        for (m, processing, video) in [
            (Multiplier::Off, Duration::ZERO, 8 * MS),
            (Multiplier::X2, 3 * MS, frame + 11 * MS),
            (Multiplier::X3, 6 * MS, frame + 14 * MS),
            (Multiplier::X4, 9 * MS, frame + 17 * MS),
        ] {
            let delay = video_delay(30, m, processing, 8 * MS);
            assert_eq!(delay, video, "{m:?}");
            assert_eq!(audio_delay(delay, 5 * MS) + 5 * MS, delay, "{m:?}");
        }
    }

    #[test]
    fn audio_delay_is_never_negative() {
        assert_eq!(audio_delay(5 * MS, 10 * MS), Duration::ZERO);
    }
}

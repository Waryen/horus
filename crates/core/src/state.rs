//! The settings and pipeline state machine behind the control window.

use serde::{Deserialize, Serialize};

use crate::cadence::GameFps;
use crate::multiplier::{self, Multiplier};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Mode {
    pub width: u32,
    pub height: u32,
    /// Frame rate as a fraction, as devices report it (60000/1001).
    pub fps_num: u32,
    pub fps_den: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Device {
    pub id: String,
    pub name: String,
    pub modes: Vec<Mode>,
}

/// What is saved between runs.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Settings {
    pub device: Option<String>,
    pub mode: Option<Mode>,
    pub game_fps: GameFps,
    pub hdr_source: bool,
    /// The user's choice. See [`State::multiplier`] for what is in effect.
    pub multiplier: Multiplier,
}

#[derive(Clone, Debug)]
pub enum Event {
    /// The connected devices, on start and on every hotplug.
    Devices(Vec<Device>),
    SelectDevice(String),
    /// Selects a mode of the selected device and starts streaming it.
    SelectMode(Mode),
    Start,
    Stop,
    SetGameFps(GameFps),
    SetHdrSource(bool),
    SetMultiplier(Multiplier),
    SetFullscreen(bool),
    /// Size of the video window's drawing area.
    VideoSize(u32, u32),
    Detected(u32),
    /// Refresh rate of the monitor showing the video window.
    Refresh(f64),
    CaptureLost(String),
    FrameGenUnavailable(String),
    FrameGenFailed(String),
    /// Why the stream plays without sound (no audio on the device, no output device), or
    /// `None` when it has sound.
    Audio(Option<String>),
}

/// A request that is not among the offered choices.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rejected {
    UnknownDevice,
    UnknownMode,
    NoSource,
    MultiplierNotOffered,
}

/// Live numbers for the control window, sent at least once a second while streaming.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Stats {
    pub capture_fps: f64,
    pub game_fps: u32,
    pub output_fps: f64,
    pub latency_ms: f64,
    pub repeated_frames: u64,
}

/// The app's two windows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Window {
    Control,
    Video,
}

const DISCONNECTED: &str = "The capture device was disconnected.";

#[derive(Debug, Default)]
pub struct State {
    settings: Settings,
    devices: Vec<Device>,
    streaming: bool,
    fullscreen: bool,
    video_size: Option<(u32, u32)>,
    detected_fps: Option<u32>,
    refresh_hz: f64,
    capture_error: Option<String>,
    frame_gen_error: Option<String>,
    frame_gen_unavailable: Option<String>,
    no_audio: Option<String>,
}

impl State {
    /// `saved` is restored as is; the first [`Event::Devices`] drops what is no longer there.
    pub fn new(saved: Settings) -> Self {
        Self {
            settings: saved,
            ..Self::default()
        }
    }

    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    pub fn devices(&self) -> &[Device] {
        &self.devices
    }

    pub fn streaming(&self) -> bool {
        self.streaming
    }

    pub fn fullscreen(&self) -> bool {
        self.fullscreen
    }

    pub fn video_size(&self) -> Option<(u32, u32)> {
        self.video_size
    }

    /// Frames per second shown in the video window.
    pub fn output_fps(&self) -> Option<u32> {
        let fps = self.game_fps().filter(|_| self.streaming)?;
        Some(fps * self.multiplier().factor())
    }

    pub fn capture_error(&self) -> Option<&str> {
        self.capture_error.as_deref()
    }

    pub fn frame_gen_error(&self) -> Option<&str> {
        self.frame_gen_error.as_deref()
    }

    /// Why the stream has no sound, while streaming.
    pub fn no_audio(&self) -> Option<&str> {
        self.no_audio.as_deref()
    }

    pub fn frame_gen_unavailable(&self) -> Option<&str> {
        self.frame_gen_unavailable.as_deref()
    }

    /// The game frame rate in use.
    pub fn game_fps(&self) -> Option<u32> {
        self.settings.game_fps.resolve(self.detected_fps)
    }

    /// The multipliers the user may choose besides off.
    pub fn offered(&self) -> Vec<Multiplier> {
        match self.game_fps() {
            Some(fps) if self.frame_gen_unavailable.is_none() => {
                multiplier::offered(fps, self.refresh_hz)
            }
            _ => Vec::new(),
        }
    }

    /// The multiplier in effect. It falls back while the user's choice does not fit, and returns
    /// to the choice when it fits again (a 60 fps menu must not undo x2 for a 30 fps game).
    pub fn multiplier(&self) -> Multiplier {
        self.settings.multiplier.fit(&self.offered())
    }

    /// Closing either window stops the stream. Returns whether the app exits: only for the
    /// control window, so a closed video window comes back on the next start.
    pub fn close(&mut self, window: Window) -> bool {
        self.stop();
        window == Window::Control
    }

    pub fn apply(&mut self, event: Event) -> Result<(), Rejected> {
        match event {
            Event::Devices(devices) => self.set_devices(devices),
            Event::SelectDevice(id) => {
                if !self.devices.iter().any(|d| d.id == id) {
                    return Err(Rejected::UnknownDevice);
                }
                if self.settings.device.as_ref() != Some(&id) {
                    self.settings.device = Some(id);
                    self.settings.mode = None;
                    self.stop();
                }
            }
            Event::SelectMode(mode) => {
                if !self.reports(mode) {
                    return Err(Rejected::UnknownMode);
                }
                self.settings.mode = Some(mode);
                self.start();
            }
            Event::Start => {
                if !self.settings.mode.is_some_and(|m| self.reports(m)) {
                    return Err(Rejected::NoSource);
                }
                self.start();
            }
            Event::Stop => self.stop(),
            Event::SetGameFps(fps) => self.settings.game_fps = fps,
            Event::SetHdrSource(hdr) => self.settings.hdr_source = hdr,
            Event::SetMultiplier(m) => {
                if m != Multiplier::Off && !self.offered().contains(&m) {
                    return Err(Rejected::MultiplierNotOffered);
                }
                self.settings.multiplier = m;
                self.frame_gen_error = None;
            }
            Event::SetFullscreen(on) => {
                if on && !self.streaming {
                    return Err(Rejected::NoSource);
                }
                self.fullscreen = on;
            }
            Event::VideoSize(width, height) => self.video_size = Some((width, height)),
            Event::Detected(fps) => {
                if self.streaming {
                    self.detected_fps = Some(fps);
                }
            }
            Event::Refresh(hz) => self.refresh_hz = hz,
            Event::CaptureLost(reason) => {
                if self.streaming {
                    self.stop();
                    self.capture_error = Some(reason);
                }
            }
            Event::FrameGenUnavailable(reason) => self.frame_gen_unavailable = Some(reason),
            Event::Audio(reason) => {
                if self.streaming {
                    self.no_audio = reason;
                }
            }
            Event::FrameGenFailed(reason) => {
                self.settings.multiplier = Multiplier::Off;
                self.frame_gen_error = Some(reason);
            }
        }
        Ok(())
    }

    fn set_devices(&mut self, devices: Vec<Device>) {
        self.devices = devices;
        let Some(id) = &self.settings.device else {
            return;
        };
        let present = self.devices.iter().any(|d| &d.id == id);
        if self.streaming && !present {
            self.stop();
            self.capture_error = Some(DISCONNECTED.into());
        }
        // A saved mode the device no longer reports is forgotten. An absent device keeps its
        // mode, so it can be picked up again when it comes back.
        if present && self.settings.mode.is_some_and(|m| !self.reports(m)) {
            self.settings.mode = None;
            self.stop();
        }
    }

    /// Whether the selected device is connected and reports `mode`.
    fn reports(&self, mode: Mode) -> bool {
        self.devices
            .iter()
            .any(|d| Some(&d.id) == self.settings.device.as_ref() && d.modes.contains(&mode))
    }

    fn start(&mut self) {
        self.streaming = true;
        self.detected_fps = None;
        self.capture_error = None;
        self.frame_gen_error = None;
    }

    fn stop(&mut self) {
        self.streaming = false;
        self.fullscreen = false;
        self.detected_fps = None;
        self.no_audio = None;
    }
}

#[cfg(test)]
mod tests {
    use super::Multiplier::{Off, X2, X4};
    use super::*;

    const HD: Mode = Mode {
        width: 1920,
        height: 1080,
        fps_num: 60,
        fps_den: 1,
    };
    const UHD: Mode = Mode {
        width: 3840,
        height: 2160,
        ..HD
    };

    fn card(modes: &[Mode]) -> Device {
        Device {
            id: "4ks".into(),
            name: "Game Capture 4K S".into(),
            modes: modes.to_vec(),
        }
    }

    fn apply(state: &mut State, events: impl IntoIterator<Item = Event>) {
        for event in events {
            state.apply(event).unwrap();
        }
    }

    /// Streaming a 30 fps game on a 120 Hz monitor.
    fn streaming() -> State {
        let mut s = State::default();
        apply(
            &mut s,
            [
                Event::Refresh(120.0),
                Event::Devices(vec![card(&[HD, UHD])]),
                Event::SelectDevice("4ks".into()),
                Event::SelectMode(HD),
                Event::Detected(30),
            ],
        );
        s
    }

    #[test]
    fn selecting_a_mode_starts_the_stream() {
        let s = streaming();
        assert!(s.streaming());
        assert_eq!(s.settings().mode, Some(HD));
        assert_eq!(s.devices().len(), 1);
    }

    #[test]
    fn only_reported_choices_are_accepted() {
        let mut s = State::default();
        assert_eq!(s.apply(Event::Start), Err(Rejected::NoSource));
        let unknown = Event::SelectDevice("x".into());
        assert_eq!(s.apply(unknown), Err(Rejected::UnknownDevice));
        assert_eq!(s.apply(Event::SelectMode(HD)), Err(Rejected::UnknownMode));
        let mut s = streaming();
        let odd = Mode { width: 1000, ..HD };
        assert_eq!(s.apply(Event::SelectMode(odd)), Err(Rejected::UnknownMode));
        apply(&mut s, [Event::Refresh(60.0)]);
        assert_eq!(
            s.apply(Event::SetMultiplier(X4)),
            Err(Rejected::MultiplierNotOffered)
        );
    }

    #[test]
    fn stop_and_start() {
        let mut s = streaming();
        apply(&mut s, [Event::Stop]);
        assert!(!s.streaming());
        assert_eq!(s.game_fps(), None);
        apply(&mut s, [Event::Detected(30)]);
        assert_eq!(s.game_fps(), None, "ignored while stopped");
        apply(&mut s, [Event::Start]);
        assert!(s.streaming());
    }

    #[test]
    fn mode_change_restarts_detection() {
        let mut s = streaming();
        apply(&mut s, [Event::SelectMode(UHD)]);
        assert!(s.streaming());
        assert_eq!(s.game_fps(), None);
    }

    #[test]
    fn changing_device_clears_the_mode_and_stops() {
        let mut s = streaming();
        let other = Device {
            id: "cam".into(),
            ..card(&[HD])
        };
        apply(&mut s, [Event::Devices(vec![card(&[HD]), other])]);
        apply(&mut s, [Event::SelectDevice("4ks".into())]);
        assert!(s.streaming(), "same device again changes nothing");
        apply(&mut s, [Event::SelectDevice("cam".into())]);
        assert!(!s.streaming());
        assert_eq!(s.settings().mode, None);
    }

    #[test]
    fn frame_generation_on_and_off() {
        let mut s = streaming();
        apply(&mut s, [Event::SetMultiplier(X2)]);
        assert_eq!(s.multiplier(), X2);
        apply(&mut s, [Event::SetMultiplier(Off)]);
        assert_eq!(s.multiplier(), Off);
    }

    #[test]
    fn game_fps_override_and_hdr_toggle() {
        let mut s = streaming();
        apply(&mut s, [Event::SetGameFps(GameFps::Fps60)]);
        assert_eq!(s.game_fps(), Some(60));
        apply(&mut s, [Event::SetGameFps(GameFps::Auto)]);
        assert_eq!(s.game_fps(), Some(30));
        apply(&mut s, [Event::SetHdrSource(true)]);
        assert!(s.settings().hdr_source);
    }

    #[test]
    fn multiplier_falls_back_and_returns() {
        let mut s = streaming();
        apply(&mut s, [Event::SetMultiplier(X4), Event::Refresh(60.0)]);
        assert_eq!(s.multiplier(), X2);
        apply(&mut s, [Event::Detected(60)]);
        assert_eq!(s.multiplier(), Off);
        apply(&mut s, [Event::Detected(30), Event::Refresh(120.0)]);
        assert_eq!(s.multiplier(), X4);
    }

    #[test]
    fn unplug_stops_with_an_error_that_clears_on_reselect() {
        let mut s = streaming();
        apply(&mut s, [Event::Devices(vec![])]);
        assert!(!s.streaming());
        assert_eq!(s.capture_error(), Some(DISCONNECTED));
        apply(&mut s, [Event::Devices(vec![card(&[HD, UHD])])]);
        assert_eq!(s.settings().mode, Some(HD));
        apply(&mut s, [Event::Start]);
        assert!(s.streaming());
        assert_eq!(s.capture_error(), None);
    }

    #[test]
    fn capture_loss_stops_with_the_reason() {
        let mut s = streaming();
        apply(&mut s, [Event::CaptureLost("no frames".into())]);
        assert!(!s.streaming());
        assert_eq!(s.capture_error(), Some("no frames"));
        apply(&mut s, [Event::CaptureLost("late".into())]);
        assert_eq!(s.capture_error(), Some("no frames"), "already stopped");
    }

    #[test]
    fn frame_generation_failure_keeps_the_stream() {
        let mut s = streaming();
        apply(
            &mut s,
            [
                Event::SetMultiplier(X2),
                Event::FrameGenFailed("boom".into()),
            ],
        );
        assert!(s.streaming());
        assert_eq!(s.multiplier(), Off);
        assert_eq!(s.frame_gen_error(), Some("boom"));
        apply(&mut s, [Event::SetMultiplier(X2)]);
        assert_eq!(s.frame_gen_error(), None);
    }

    #[test]
    fn unavailable_frame_generation_offers_nothing() {
        let mut s = streaming();
        apply(&mut s, [Event::FrameGenUnavailable("no GPU".into())]);
        assert!(s.offered().is_empty());
        assert_eq!(s.frame_gen_unavailable(), Some("no GPU"));
        assert!(s.streaming());
    }

    #[test]
    fn fullscreen_needs_a_stream_and_ends_with_it() {
        let mut s = State::default();
        let on = Event::SetFullscreen(true);
        assert_eq!(s.apply(on), Err(Rejected::NoSource));
        let mut s = streaming();
        apply(&mut s, [Event::SetFullscreen(true)]);
        assert!(s.fullscreen());
        apply(&mut s, [Event::Stop]);
        assert!(!s.fullscreen());
    }

    #[test]
    fn closing_the_video_window_stops_and_closing_the_control_window_exits() {
        let mut s = streaming();
        apply(&mut s, [Event::SetFullscreen(true)]);
        assert!(!s.close(Window::Video));
        assert!(!s.streaming() && !s.fullscreen());
        assert_eq!(s.capture_error(), None);
        assert_eq!(s.settings().mode, Some(HD));
        // Start reopens the video window.
        apply(&mut s, [Event::Start]);
        assert!(s.streaming());
        assert!(s.close(Window::Control));
        assert!(!s.streaming());
    }

    #[test]
    fn missing_audio_shows_while_streaming() {
        let mut s = State::default();
        apply(&mut s, [Event::Audio(Some("none".into()))]);
        assert_eq!(s.no_audio(), None, "only a running stream has audio");
        let mut s = streaming();
        apply(
            &mut s,
            [Event::Audio(Some(
                "This capture device has no audio.".into(),
            ))],
        );
        assert_eq!(s.no_audio(), Some("This capture device has no audio."));
        apply(&mut s, [Event::Stop]);
        assert_eq!(s.no_audio(), None);
        apply(&mut s, [Event::Start, Event::Audio(None)]);
        assert_eq!(s.no_audio(), None);
    }

    #[test]
    fn output_rate_follows_game_rate_and_multiplier() {
        let mut s = streaming();
        assert_eq!(s.output_fps(), Some(30));
        apply(&mut s, [Event::SetMultiplier(X2)]);
        assert_eq!(s.output_fps(), Some(60));
        apply(&mut s, [Event::VideoSize(1280, 720)]);
        assert_eq!(s.video_size(), Some((1280, 720)));
        apply(&mut s, [Event::Stop]);
        assert_eq!(s.output_fps(), None);
    }

    #[test]
    fn saved_source_is_restored_without_starting() {
        let saved = Settings {
            device: Some("4ks".into()),
            mode: Some(UHD),
            multiplier: X2,
            ..Settings::default()
        };
        let mut s = State::new(saved.clone());
        apply(&mut s, [Event::Devices(vec![card(&[HD, UHD])])]);
        assert_eq!(s.settings(), &saved);
        assert!(!s.streaming());

        let mut s = State::new(saved);
        apply(&mut s, [Event::Devices(vec![card(&[HD])])]);
        assert_eq!(s.settings().mode, None);
    }
}

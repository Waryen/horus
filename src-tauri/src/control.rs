//! The control window's contract: commands in, `state`, `stats` and `error` events out.
//! `core` decides what is valid; this only passes requests on and reports the result.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use horus_core::cadence::GameFps;
use horus_core::multiplier::Multiplier;
use horus_core::state::{Device, Event, Mode, Rejected, Settings, State};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Runtime};

/// Everything the control window renders.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    devices: Vec<Device>,
    settings: Settings,
    streaming: bool,
    fullscreen: bool,
    /// The multipliers selectable besides off.
    offered: Vec<Multiplier>,
    /// The multiplier in effect.
    multiplier: Multiplier,
    game_fps: Option<u32>,
    output_fps: Option<u32>,
    output_size: Option<(u32, u32)>,
    frame_gen_unavailable: Option<String>,
    errors: Errors,
}

/// Payload of the `error` event. A field is `null` once its cause is resolved.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Errors {
    capture: Option<String>,
    frame_gen: Option<String>,
}

/// Payload of the `stats` event, `null` while not streaming.
#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)] // The pipeline emits it at least once a second (tasks 7.4, 10.3).
pub struct Stats {
    capture_fps: f64,
    game_fps: u32,
    output_fps: f64,
    latency_ms: f64,
    repeated_frames: u64,
}

fn snapshot(state: &State) -> Snapshot {
    Snapshot {
        devices: state.devices().to_vec(),
        settings: state.settings().clone(),
        streaming: state.streaming(),
        fullscreen: state.fullscreen(),
        offered: state.offered(),
        multiplier: state.multiplier(),
        game_fps: state.game_fps(),
        output_fps: state.output_fps(),
        output_size: state.video_size().filter(|_| state.streaming()),
        frame_gen_unavailable: state.frame_gen_unavailable().map(str::to_owned),
        errors: Errors {
            capture: state.capture_error().map(str::to_owned),
            frame_gen: state.frame_gen_error().map(str::to_owned),
        },
    }
}

fn message(rejected: Rejected) -> &'static str {
    match rejected {
        Rejected::UnknownDevice => "That capture device is not connected.",
        Rejected::UnknownMode => "The device does not report that capture mode.",
        Rejected::NoSource => "Select a capture device and mode first.",
        Rejected::MultiplierNotOffered => "That multiplier does not fit this display.",
    }
}

/// Applies one event and returns what the window should now show.
fn apply(state: &mut State, event: Event) -> Result<Snapshot, String> {
    state.apply(event).map_err(message)?;
    Ok(snapshot(state))
}

/// A missing or unreadable file gives the defaults. Fullscreen is not saved, so it starts off.
fn load(path: &Path) -> Settings {
    fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

/// Writes beside the file and renames, so a crash cannot leave half a file.
fn save(path: &Path, settings: &Settings) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let partial = path.with_extension("tmp");
    fs::write(&partial, serde_json::to_vec_pretty(settings)?)?;
    fs::rename(partial, path)
}

pub struct App {
    state: Mutex<State>,
    settings_file: PathBuf,
}

impl App {
    pub fn load(settings_file: PathBuf) -> Self {
        Self {
            state: Mutex::new(State::new(load(&settings_file))),
            settings_file,
        }
    }
}

/// Applies one event and tells the window. The pipeline reports through this too.
fn dispatch<R: Runtime>(handle: &AppHandle<R>, app: &App, event: Event) -> Result<(), String> {
    // Held while emitting, so events arrive in the order the changes happened.
    let mut state = app.state.lock().unwrap();
    let before = snapshot(&state);
    let now = apply(&mut state, event)?;
    let emitted = (|| {
        handle.emit("state", &now)?;
        if now.errors != before.errors {
            handle.emit("error", &now.errors)?;
        }
        if !now.streaming {
            handle.emit("stats", None::<Stats>)?;
        }
        tauri::Result::Ok(())
    })();
    emitted.map_err(|e| e.to_string())?;
    if now.settings != before.settings {
        save(&app.settings_file, &now.settings)
            .map_err(|e| format!("Could not save the settings: {e}"))?;
    }
    Ok(())
}

pub mod commands {
    use super::*;
    use tauri::State as Managed;

    /// The current state, for the window's first render. Later changes come as events.
    #[tauri::command]
    pub fn list_devices(app: Managed<App>) -> Snapshot {
        snapshot(&app.state.lock().unwrap())
    }

    macro_rules! command {
        ($name:ident() => $event:expr) => {
            #[tauri::command]
            pub fn $name<R: Runtime>(
                handle: AppHandle<R>,
                app: Managed<App>,
            ) -> Result<(), String> {
                dispatch(&handle, &app, $event)
            }
        };
        ($name:ident($arg:ident: $type:ty) => $event:expr) => {
            #[tauri::command]
            pub fn $name<R: Runtime>(
                handle: AppHandle<R>,
                app: Managed<App>,
                $arg: $type,
            ) -> Result<(), String> {
                dispatch(&handle, &app, $event($arg))
            }
        };
    }

    command!(set_source(id: String) => Event::SelectDevice);
    command!(set_capture_mode(mode: Mode) => Event::SelectMode);
    command!(set_game_fps(fps: GameFps) => Event::SetGameFps);
    command!(set_hdr_source(hdr: bool) => Event::SetHdrSource);
    command!(set_frame_gen(multiplier: Multiplier) => Event::SetMultiplier);
    command!(set_fullscreen(fullscreen: bool) => Event::SetFullscreen);
    command!(start() => Event::Start);
    command!(stop() => Event::Stop);
}

#[cfg(test)]
mod tests {
    use super::*;

    const HD: Mode = Mode {
        width: 1920,
        height: 1080,
        fps_num: 60,
        fps_den: 1,
    };

    fn connected() -> State {
        let mut state = State::default();
        let card = Device {
            id: "4ks".into(),
            name: "Game Capture 4K S".into(),
            modes: vec![HD],
        };
        apply(&mut state, Event::Devices(vec![card])).unwrap();
        apply(&mut state, Event::Refresh(60.0)).unwrap();
        state
    }

    #[test]
    fn commands_are_checked_against_core_rules() {
        let mut state = connected();
        let before = snapshot(&state);
        for event in [
            Event::Start,
            Event::SelectDevice("x".into()),
            Event::SelectMode(HD),
            Event::SetMultiplier(Multiplier::X2),
            Event::SetFullscreen(true),
        ] {
            assert!(apply(&mut state, event.clone()).is_err(), "{event:?}");
        }
        assert_eq!(
            snapshot(&state),
            before,
            "a rejected command changes nothing"
        );

        apply(&mut state, Event::SelectDevice("4ks".into())).unwrap();
        let odd = Mode { width: 1000, ..HD };
        assert!(apply(&mut state, Event::SelectMode(odd)).is_err());
        apply(&mut state, Event::SelectMode(HD)).unwrap();
        apply(&mut state, Event::SetGameFps(GameFps::Fps30)).unwrap();
        assert!(apply(&mut state, Event::SetMultiplier(Multiplier::X3)).is_err());
        let now = apply(&mut state, Event::SetMultiplier(Multiplier::X2)).unwrap();
        assert_eq!(now.offered, [Multiplier::X2]);
        assert_eq!(now.output_fps, Some(60));
    }

    #[test]
    fn settings_survive_a_restart() {
        let dir = std::env::temp_dir().join(format!("horus-settings-{}", std::process::id()));
        let file = dir.join("settings.json");
        assert_eq!(load(&file), Settings::default());

        let mut state = connected();
        for event in [
            Event::Refresh(120.0),
            Event::SelectDevice("4ks".into()),
            Event::SelectMode(HD),
            Event::SetGameFps(GameFps::Fps30),
            Event::SetHdrSource(true),
            Event::SetMultiplier(Multiplier::X4),
            Event::SetFullscreen(true),
        ] {
            apply(&mut state, event).unwrap();
        }
        save(&file, state.settings()).unwrap();
        save(&file, state.settings()).unwrap(); // Replaces an existing file.

        let mut restored = State::new(load(&file));
        assert_eq!(restored.settings(), state.settings());
        assert!(!restored.fullscreen());
        // On a 60 Hz display the saved x4 falls back to the highest that fits.
        let card = state.devices().to_vec();
        apply(&mut restored, Event::Devices(card)).unwrap();
        let now = apply(&mut restored, Event::Refresh(60.0)).unwrap();
        assert_eq!(now.multiplier, Multiplier::X2);
        assert_eq!(now.settings.mode, Some(HD));

        fs::write(&file, "not json").unwrap();
        assert_eq!(load(&file), Settings::default());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn arguments_outside_the_choices_do_not_parse() {
        assert!(serde_json::from_str::<GameFps>(r#""30""#).is_ok());
        assert!(serde_json::from_str::<GameFps>(r#""45""#).is_err());
        assert!(serde_json::from_str::<Multiplier>(r#""x2""#).is_ok());
        assert!(serde_json::from_str::<Multiplier>(r#""x5""#).is_err());
    }

    #[test]
    fn snapshot_uses_the_names_the_ui_reads() {
        let json = serde_json::to_value(snapshot(&connected())).unwrap();
        assert_eq!(json["devices"][0]["modes"][0]["fpsNum"], 60);
        assert_eq!(json["settings"]["gameFps"], "auto");
        assert_eq!(json["multiplier"], "off");
        assert!(json["errors"]["frameGen"].is_null());
    }
}

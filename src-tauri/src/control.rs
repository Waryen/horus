//! The control window's contract: commands in, `state`, `stats` and `error` events out.
//! `core` decides what is valid; this only passes requests on and reports the result.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use horus_core::cadence::GameFps;
use horus_core::multiplier::Multiplier;
use horus_core::state::{Device, Event, Mode, Rejected, Settings, State, Stats, Window};
use horus_core::window;
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, Runtime};
use win::capture::Watch;
use win::pipeline::{Control, Pipeline, Report, Source};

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
    no_audio: Option<String>,
    errors: Errors,
}

/// Payload of the `error` event. A field is `null` once its cause is resolved.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Errors {
    capture: Option<String>,
    frame_gen: Option<String>,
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
        no_audio: state.no_audio().map(str::to_owned),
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
#[cfg(test)]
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
    /// The running pipeline, its source and what was last sent to it.
    pipeline: Mutex<Option<(Source, Pipeline, Sent)>>,
    watch: Mutex<Option<Watch>>,
    /// Plays this clip instead of the selected device: for tests.
    file: Option<PathBuf>,
}

impl App {
    pub fn load(settings_file: PathBuf) -> Self {
        Self {
            state: Mutex::new(State::new(load(&settings_file))),
            settings_file,
            pipeline: Mutex::new(None),
            watch: Mutex::new(None),
            file: None,
        }
    }

    /// Lists capture devices now and on every plug or unplug.
    pub fn watch_devices<R: Runtime>(&self, handle: &AppHandle<R>) -> Result<(), String> {
        let handle = handle.clone();
        let watch = Watch::start(move |devices| {
            let app = handle.state::<App>();
            if let Err(e) = dispatch(&handle, &app, Event::Devices(devices)) {
                log::error!("device list: {e}");
            }
        })
        .map_err(|e| format!("Could not list capture devices: {e}"))?;
        *self.watch.lock().unwrap() = Some(watch);
        Ok(())
    }

    /// Whether frame generation can run on this PC's GPU; the multipliers stay hidden if not.
    pub fn check_frame_gen<R: Runtime>(&self, handle: &AppHandle<R>, warp: bool) {
        let reason = match win::d3d::device(warp) {
            Ok((device, _)) => win::fruc::unavailable(&device),
            Err(e) => Some(format!("No Direct3D 11 GPU: {}", e.message())),
        };
        if let Some(reason) = reason {
            log::info!("frame generation unavailable: {reason}");
            let _ = dispatch(handle, self, Event::FrameGenUnavailable(reason));
        }
    }

    /// The control window closed: stop capture before the app exits.
    pub fn shutdown(&self) {
        self.state.lock().unwrap().close(Window::Control);
        let pipeline = self.pipeline.lock().unwrap().take();
        drop(pipeline);
    }
}

/// Applies one event and tells the window, then starts, stops or updates the pipeline to
/// match.
fn dispatch<R: Runtime>(handle: &AppHandle<R>, app: &App, event: Event) -> Result<(), String> {
    change(handle, app, |state| state.apply(event).map_err(message))?;
    reconcile(handle, app, true);
    Ok(())
}

/// Applies `f` to the state and emits what changed. Saves the settings when they change.
fn change<R: Runtime>(
    handle: &AppHandle<R>,
    app: &App,
    f: impl FnOnce(&mut State) -> Result<(), &'static str>,
) -> Result<(), String> {
    // Held while emitting, so events arrive in the order the changes happened.
    let mut state = app.state.lock().unwrap();
    let before = snapshot(&state);
    f(&mut state)?;
    let now = snapshot(&state);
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

/// Makes the pipeline match the state: stopped when not streaming, restarted on a new source,
/// told about fullscreen. A pipeline's own reports pass `start: false`: they may stop it, but
/// a new one is only started from a command, after the old one has let go of the device.
fn reconcile<R: Runtime>(handle: &AppHandle<R>, app: &App, start: bool) {
    let (wanted, now) = {
        let state = app.state.lock().unwrap();
        let source = state.settings().device.clone().zip(state.settings().mode);
        let wanted = source
            .filter(|_| state.streaming())
            .map(|(link, mode)| match &app.file {
                Some(file) => Source::File(file.clone()),
                None => Source::Device { link, mode },
            });
        let now = Sent {
            fullscreen: state.fullscreen(),
            frame_gen: (state.multiplier(), state.game_fps()),
        };
        (wanted, now)
    };
    // Never wait for a pipeline while holding a lock its reports need.
    let old = {
        let mut pipeline = app.pipeline.lock().unwrap();
        match &mut *pipeline {
            Some((source, running, sent)) if Some(&*source) == wanted.as_ref() => {
                sent.update(running, now);
                return;
            }
            _ => pipeline.take(),
        }
    };
    drop(old);
    let Some(source) = wanted.filter(|_| start) else {
        return;
    };
    let mut pipeline = app.pipeline.lock().unwrap();
    if pipeline.is_none() {
        let reports = handle.clone();
        let running = Pipeline::start(source.clone(), move |r| report(&reports, r));
        let mut sent = Sent::default();
        sent.update(&running, now);
        *pipeline = Some((source, running, sent));
    }
}

/// The settings a pipeline has been told about.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Sent {
    fullscreen: bool,
    frame_gen: (Multiplier, Option<u32>),
}

impl Sent {
    fn update(&mut self, pipeline: &Pipeline, now: Sent) {
        if self.fullscreen != now.fullscreen {
            pipeline.send(Control::Fullscreen(now.fullscreen));
        }
        if self.frame_gen != now.frame_gen {
            pipeline.send(Control::FrameGen(now.frame_gen.0, now.frame_gen.1));
        }
        *self = now;
    }
}

/// What the pipeline thread tells the app.
fn report<R: Runtime>(handle: &AppHandle<R>, report: Report) {
    if let Report::Presented { .. } = report {
        return;
    }
    let app = handle.state::<App>();
    let result = match report {
        Report::Presented { .. } => Ok(()),
        Report::FrameGenFailed(reason) => {
            change(handle, &app, |s| ok(s.apply(Event::FrameGenFailed(reason))))
        }
        Report::VideoSize(w, h) => change(handle, &app, |s| ok(s.apply(Event::VideoSize(w, h)))),
        Report::Refresh(hz) => change(handle, &app, |s| ok(s.apply(Event::Refresh(hz)))),
        Report::Detected(fps) => change(handle, &app, |s| ok(s.apply(Event::Detected(fps)))),
        Report::Stats(stats) => {
            let streaming = app.state.lock().unwrap().streaming();
            match streaming {
                true => handle.emit("stats", Some(stats)).map_err(|e| e.to_string()),
                false => Ok(()),
            }
        }
        Report::Key(key) => {
            let fullscreen = app.state.lock().unwrap().fullscreen();
            match window::key(key, fullscreen) {
                Some(on) => change(handle, &app, |s| ok(s.apply(Event::SetFullscreen(on)))),
                None => Ok(()),
            }
        }
        Report::Closed => change(handle, &app, |s| {
            s.close(Window::Video);
            Ok(())
        }),
        Report::Lost(reason) => change(handle, &app, |s| ok(s.apply(Event::CaptureLost(reason)))),
        Report::Audio(reason) => change(handle, &app, |s| ok(s.apply(Event::Audio(reason)))),
    };
    if let Err(e) = result {
        log::error!("pipeline report: {e}");
    }
    reconcile(handle, &app, false);
}

/// Pipeline reports are facts, not requests: one the state ignores is not an error.
fn ok(_: Result<(), Rejected>) -> Result<(), &'static str> {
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
    fn commands_drive_a_file_source_and_events_come_back() {
        use std::sync::mpsc::channel;
        use std::time::Duration;
        use tauri::Listener;

        let dir = std::env::temp_dir().join(format!("horus-pipeline-{}", std::process::id()));
        let clip = Path::new(env!("CARGO_MANIFEST_DIR")).join("../fixtures/30in60_1080p.mp4");
        let mock = tauri::test::mock_app();
        mock.manage(App {
            file: Some(clip),
            ..App::load(dir.join("settings.json"))
        });
        let handle = mock.handle().clone();
        let (tx, rx) = channel();
        for name in ["state", "stats"] {
            let tx = tx.clone();
            handle.listen(name, move |e| {
                let payload: serde_json::Value = serde_json::from_str(e.payload()).unwrap();
                let _ = tx.send((name, payload));
            });
        }
        // Wait for the first event of `name` that `matches`.
        let wait = |name: &str, matches: &dyn Fn(&serde_json::Value) -> bool| loop {
            let (got, payload) = rx.recv_timeout(Duration::from_secs(30)).expect(name);
            if got == name && matches(&payload) {
                return payload;
            }
        };

        let card = Device {
            id: "4ks".into(),
            name: "Game Capture 4K S".into(),
            modes: vec![HD],
        };
        dispatch(&handle, &handle.state::<App>(), Event::Devices(vec![card])).unwrap();
        // No NVIDIA GPU on a runner: frame generation is unavailable, playback still works.
        handle.state::<App>().check_frame_gen(&handle, true);
        let state = wait("state", &|s| !s["frameGenUnavailable"].is_null());
        assert_eq!(state["offered"], serde_json::json!([]));
        commands::set_source(handle.clone(), handle.state(), "4ks".into()).unwrap();
        commands::set_capture_mode(handle.clone(), handle.state(), HD).unwrap();
        wait("state", &|s| s["streaming"] == true);
        // A video-only clip (or a runner without an output device): the state says so.
        wait("state", &|s| s["noAudio"].is_string());
        // Detection updates the state first; the next stats carry it.
        let state = wait("state", &|s| s["gameFps"] == 30);
        // The window's real client size: Windows narrows it on a small runner screen.
        assert!(state["outputSize"][1].as_u64().unwrap() > 0, "{state}");
        let stats = wait("stats", &|s| s["gameFps"] == 30);
        assert!(stats["captureFps"].as_f64().unwrap() > 0.0, "{stats}");

        commands::stop(handle.clone(), handle.state()).unwrap();
        wait("stats", &|s| s.is_null());
        assert!(handle.state::<App>().pipeline.lock().unwrap().is_none());
        // Start reopens it with the saved source.
        commands::start(handle.clone(), handle.state()).unwrap();
        assert!(handle.state::<App>().pipeline.lock().unwrap().is_some());
        handle.state::<App>().shutdown();
        assert!(handle.state::<App>().pipeline.lock().unwrap().is_none());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn moving_to_a_slower_monitor_lowers_the_multiplier() {
        let dir = std::env::temp_dir().join(format!("horus-refresh-{}", std::process::id()));
        let mock = tauri::test::mock_app();
        mock.manage(App::load(dir.join("settings.json")));
        let handle = mock.handle().clone();
        let app = handle.state::<App>();
        let card = Device {
            id: "4ks".into(),
            name: "Game Capture 4K S".into(),
            modes: vec![HD],
        };
        for event in [
            Event::Devices(vec![card]),
            Event::SelectDevice("4ks".into()),
            Event::SetGameFps(GameFps::Fps30),
        ] {
            dispatch(&handle, &app, event).unwrap();
        }
        // The pipeline reports the refresh rate of the monitor showing the video window.
        report(&handle, Report::Refresh(120.0));
        dispatch(&handle, &app, Event::SetMultiplier(Multiplier::X4)).unwrap();
        report(&handle, Report::Refresh(60.0));
        let now = snapshot(&app.state.lock().unwrap());
        assert_eq!(
            (now.multiplier, now.offered),
            (Multiplier::X2, vec![Multiplier::X2])
        );
        report(&handle, Report::Refresh(144.0));
        assert_eq!(app.state.lock().unwrap().multiplier(), Multiplier::X4);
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

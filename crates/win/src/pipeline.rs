//! The pipeline thread: source, cadence detection, video window. It owns every D3D and Media
//! Foundation object (they stay on one thread) and reports what happens through a callback.

use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use horus_core::av::video_delay;
use horus_core::cadence::{Cadence, DEFAULT_REPEAT_THRESHOLD};
use horus_core::multiplier::Multiplier;
use horus_core::state::{Mode, Stats};
use horus_core::window::Key;
use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11DeviceContext};
use windows::Win32::Media::MediaFoundation::{
    MF_E_HW_MFT_FAILED_START_STREAMING, MF_E_VIDEO_RECORDING_DEVICE_INVALIDATED,
};
use windows::core::Result;

use crate::audio::{OpenOutput, Player, Wasapi};
use crate::capture::{self, FrameSource, Reader};
use crate::d3d::{self, Planes};
use crate::fruc::Interpolator;
use crate::metric::Metric;
use crate::video::{Renderer, VideoWindow, WindowEvent};

#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    /// A capture device by symbolic link.
    Device { link: String, mode: Mode },
    /// A clip, played at its own pace: for tests and checks.
    File(PathBuf),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Report {
    VideoSize(u32, u32),
    Refresh(f64),
    Detected(u32),
    Stats(Stats),
    Key(Key),
    /// The user closed the video window.
    Closed,
    /// The source failed or ended; the pipeline has stopped.
    Lost(String),
    /// Frame generation failed and is off; the stream goes on.
    FrameGenFailed(String),
    /// A frame went to the screen, generated or real. For tests: the app ignores it.
    Presented {
        generated: bool,
        /// Media time the frame shows (between two source frames for a generated one).
        time: i64,
        /// When it is expected on screen: the present call plus one refresh.
        at: Instant,
    },
    /// Why the stream has no sound, or `None` when it plays sound.
    Audio(Option<String>),
}

pub enum Control {
    Fullscreen(bool),
    /// The multiplier in effect and the game frame rate it applies to.
    FrameGen(Multiplier, Option<u32>),
}

pub struct Pipeline {
    control: Sender<Option<Control>>,
    thread: Option<JoinHandle<()>>,
}

/// Opens the source on the pipeline's device: a [`Reader`], or a stand-in in tests.
pub type Open = Box<dyn FnOnce(&ID3D11Device) -> Result<Box<dyn FrameSource>> + Send>;
/// Creates the interpolator for frames of this format when frame generation is turned on.
pub type Generate = Box<
    dyn Fn(&ID3D11Device, &ID3D11DeviceContext, capture::Format) -> Result<Box<dyn Interpolator>>
        + Send,
>;

/// What a pipeline is made of. The app uses [`Pipeline::start`]; tests swap parts.
pub struct Parts {
    pub open: Open,
    pub generate: Generate,
    pub output: OpenOutput,
    /// Renders in software, for runners without a GPU.
    pub warp: bool,
}

pub const NO_DEVICE_AUDIO: &str = "This capture device has no audio.";
pub const NO_OUTPUT: &str = "No audio output device was found: the video plays without sound.";

impl Pipeline {
    pub fn start(source: Source, report: impl FnMut(Report) + Send + 'static) -> Self {
        let open: Open = Box::new(move |device| {
            Ok(match source {
                Source::Device { link, mode } => Box::new(Reader::device(device, &link, mode)?),
                Source::File(path) => Box::new(Paced::new(Reader::file(device, &path)?)),
            })
        });
        // FRUC bindings come with task 3.1; until then `fruc::unavailable` offers no multiplier.
        let generate: Generate =
            Box::new(|_, _, _| Err(windows::Win32::Foundation::E_NOTIMPL.into()));
        let output: OpenOutput = Box::new(Wasapi::open);
        Self::with(
            Parts {
                open,
                generate,
                output,
                warp: false,
            },
            report,
        )
    }

    pub fn with(parts: Parts, mut report: impl FnMut(Report) + Send + 'static) -> Self {
        let (control, controls) = channel();
        let thread = std::thread::spawn(move || {
            if let Err(e) = run(parts, &controls, &mut report) {
                report(Report::Lost(lost(&e)));
            }
        });
        Self {
            control,
            thread: Some(thread),
        }
    }

    pub fn send(&self, control: Control) {
        let _ = self.control.send(Some(control));
    }
}

impl Drop for Pipeline {
    /// Stops the thread and waits for it, unless called from it (a report that stops the
    /// stream drops the pipeline from inside), where it is about to end anyway.
    fn drop(&mut self) {
        let _ = self.control.send(None);
        if let Some(thread) = self.thread.take()
            && thread.thread().id() != std::thread::current().id()
        {
            let _ = thread.join();
        }
    }
}

/// What the control window shows for a source error.
fn lost(e: &windows::core::Error) -> String {
    let code = e.code();
    if code == MF_E_VIDEO_RECORDING_DEVICE_INVALIDATED {
        "The capture device was disconnected.".into()
    } else if code == MF_E_HW_MFT_FAILED_START_STREAMING {
        "The capture device stopped sending frames. Check the console and the HDMI cable.".into()
    } else {
        format!("Capture failed: {}", e.message())
    }
}

/// Presents one frame and reports it.
struct Screen<'a> {
    window: &'a VideoWindow,
    renderer: &'a Renderer,
    /// How long a presented frame takes to reach the screen: one refresh.
    queue: Duration,
    presented: u32,
    /// When the first frame for this source frame was presented.
    first: Option<Instant>,
}

impl Screen<'_> {
    fn show(
        &mut self,
        frame: &Planes,
        generated: bool,
        time: i64,
        report: &mut dyn FnMut(Report),
    ) -> Result<()> {
        self.window.present(self.renderer, frame)?;
        let now = Instant::now();
        self.first.get_or_insert(now);
        let at = now + self.queue;
        report(Report::Presented {
            generated,
            time,
            at,
        });
        self.presented += 1;
        Ok(())
    }
}

fn run(
    parts: Parts,
    controls: &Receiver<Option<Control>>,
    report: &mut dyn FnMut(Report),
) -> Result<()> {
    capture::init();
    let (device, context) = d3d::device(parts.warp)?;
    let mut source = (parts.open)(&device)?;
    let f = source.format();
    let player = match Player::start(parts.output) {
        Ok((player, (rate, channels))) => {
            if source.enable_audio(rate, channels) {
                report(Report::Audio(None));
                Some(player)
            } else {
                report(Report::Audio(Some(NO_DEVICE_AUDIO.into())));
                None
            }
        }
        Err(_) => {
            report(Report::Audio(Some(NO_OUTPUT.into())));
            None
        }
    };
    // Windowed at the source size, at most 1280 wide.
    let scale = (1280.0 / f64::from(f.width)).min(1.0);
    let (w, h) = (
        (f64::from(f.width) * scale) as u32,
        (f64::from(f.height) * scale) as u32,
    );
    let mut window = VideoWindow::new(&device, w, h)?;
    let renderer = Renderer::new(&device, &context)?;
    let metric = Metric::new(&device, &context)?;
    let planes = [
        Planes::new(&device, f.width, f.height, f.p010)?,
        Planes::new(&device, f.width, f.height, f.p010)?,
    ];
    let mut times = [0i64; 2];
    let generated = Planes::new(&device, f.width, f.height, f.p010)?;
    // The multiplier and game frame rate while frame generation is on, and its interpolator.
    let mut frame_gen: Option<(Multiplier, u32, Box<dyn Interpolator>)> = None;
    let (mut processing, mut repeated) = (Duration::ZERO, 0u64);
    let mut cadence = Cadence::new(f.fps, DEFAULT_REPEAT_THRESHOLD);
    let mut refresh = window.refresh_hz();
    report(Report::Refresh(refresh));
    report(Report::VideoSize(w, h));
    let (mut delay_sent, mut lag_ema) = (None, None);

    let mut n = 0usize;
    let mut second = (Instant::now(), 0u32, 0u32);
    loop {
        loop {
            match controls.try_recv() {
                Ok(Some(Control::Fullscreen(on))) => window.set_fullscreen(on)?,
                Ok(Some(Control::FrameGen(m, fps))) => {
                    frame_gen = match (m, fps, frame_gen.take()) {
                        (Multiplier::Off, ..) | (_, None, _) => None,
                        (m, Some(fps), Some((.., interpolator))) => Some((m, fps, interpolator)),
                        (m, Some(fps), None) => match (parts.generate)(&device, &context, f) {
                            Ok(interpolator) => Some((m, fps, interpolator)),
                            Err(e) => {
                                let reason =
                                    format!("Frame generation could not start: {}", e.message());
                                report(Report::FrameGenFailed(reason));
                                None
                            }
                        },
                    };
                }
                Ok(None) | Err(std::sync::mpsc::TryRecvError::Disconnected) => return Ok(()),
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
            }
        }
        for event in window.events()? {
            match event {
                WindowEvent::Key(key) => report(Report::Key(key)),
                WindowEvent::Closed => report(Report::Closed),
                WindowEvent::Resized(w, h) if w > 0 && h > 0 => report(Report::VideoSize(w, h)),
                WindowEvent::Resized(..) => {}
                WindowEvent::Moved => {
                    let now = window.refresh_hz();
                    if now != refresh {
                        refresh = now;
                        report(Report::Refresh(now));
                    }
                }
            }
        }

        let queue = Duration::from_secs_f64(1.0 / refresh.max(1.0));
        let Some(frame) = source.next()? else {
            report(Report::Lost("The source ended.".into()));
            return Ok(());
        };
        let arrived = Instant::now();
        if let Some(player) = &player {
            // Audio follows the video's own clock, so a slow or dropped frame cannot drift
            // them apart.
            player.clock(arrived, frame.time);
            for packet in source.audio() {
                player.play(packet);
            }
        }
        let (now, before) = (&planes[n % 2], &planes[(n + 1) % 2]);
        let (time, before_time) = (frame.time, times[(n + 1) % 2]);
        times[n % 2] = time;
        now.copy(&context, &frame.texture, frame.subresource);
        let mut new = true;
        if n > 0 {
            let detected = cadence.detected();
            new = cadence.push(metric.difference(now, before)?);
            if let Some(fps) = cadence.detected().filter(|&d| Some(d) != detected) {
                report(Report::Detected(fps));
            }
        }
        n += 1;
        second.1 += 1;

        let mut screen = Screen {
            window: &window,
            renderer: &renderer,
            queue,
            presented: 0,
            first: None,
        };
        match &mut frame_gen {
            // A repeat carries no motion: it is dropped, and the generated frames take its place.
            Some(_) if !new => {}
            // The frames between the previous source frame (a repeat has the same content) and
            // this one, evenly spaced, then this one.
            Some((m, fps, interpolator)) if n > 1 => {
                let interval = Duration::from_secs(1) / (*fps * m.factor());
                let start = Instant::now();
                let mut failed = None;
                for k in 1..m.factor() {
                    let t = f64::from(k) / f64::from(m.factor());
                    match interpolator.interpolate(before, now, t, &generated) {
                        Ok(r) => repeated += u64::from(r),
                        Err(e) => {
                            failed = Some(format!("Frame generation failed: {}", e.message()));
                            break;
                        }
                    }
                    if k == 1 {
                        processing = start.elapsed();
                    }
                    // ponytail: sleep pacing; a waitable swapchain would hold the cadence tighter.
                    std::thread::sleep(
                        (start + interval * (k - 1)).saturating_duration_since(Instant::now()),
                    );
                    let at = before_time + ((time - before_time) as f64 * t) as i64;
                    screen.show(&generated, true, at, report)?;
                }
                if let Some(reason) = failed {
                    frame_gen = None;
                    report(Report::FrameGenFailed(reason));
                } else {
                    std::thread::sleep(
                        (start + interval * (m.factor() - 1))
                            .saturating_duration_since(Instant::now()),
                    );
                }
                screen.show(now, false, time, report)?;
            }
            _ => screen.show(now, false, time, report)?,
        }
        second.2 += screen.presented;

        // Audio is held as long as the video: from a frame's arrival to its first present
        // (smoothed), plus the core delay of the schedule after it, recomputed whenever a
        // setting moves it. Generation that fits in an output interval adds nothing: the
        // schedule absorbs it.
        if let Some(first) = screen.first {
            let lag = first - arrived;
            let smooth = lag_ema.map_or(lag, |s: Duration| s.mul_f64(0.9) + lag.mul_f64(0.1));
            lag_ema = Some(smooth);
            let ahead = match &frame_gen {
                Some((m, fps, _)) => {
                    let interval = Duration::from_secs(1) / (*fps * m.factor());
                    video_delay(*fps, *m, processing.saturating_sub(interval), queue)
                }
                None => queue,
            };
            let delay = smooth + ahead;
            if let Some(player) = &player
                && delay_sent.is_none_or(|d: Duration| d.abs_diff(delay) > Duration::from_millis(2))
            {
                player.delay(delay);
                delay_sent = Some(delay);
            }
        }

        let elapsed = second.0.elapsed();
        if elapsed >= Duration::from_secs(1) {
            let per_second = |count: u32| f64::from(count) / elapsed.as_secs_f64();
            report(Report::Stats(Stats {
                capture_fps: per_second(second.1),
                game_fps: cadence.detected().unwrap_or(0),
                output_fps: per_second(second.2),
                latency_ms: frame_gen.as_ref().map_or(0.0, |(m, fps, _)| {
                    video_delay(*fps, *m, processing, Duration::ZERO).as_secs_f64() * 1000.0
                }),
                repeated_frames: repeated,
            }));
            second = (Instant::now(), 0, 0);
        }
    }
}

/// Plays a clip in real time by its sample times, as a device would deliver it.
pub struct Paced<S> {
    source: S,
    start: Option<(Instant, i64)>,
}

impl<S: FrameSource> Paced<S> {
    pub fn new(source: S) -> Self {
        Self {
            source,
            start: None,
        }
    }
}

impl<S: FrameSource> FrameSource for Paced<S> {
    fn format(&self) -> capture::Format {
        self.source.format()
    }

    fn enable_audio(&mut self, rate: u32, channels: u16) -> bool {
        self.source.enable_audio(rate, channels)
    }

    fn audio(&mut self) -> Vec<crate::audio::Packet> {
        self.source.audio()
    }

    fn next(&mut self) -> Result<Option<capture::Frame>> {
        let frame = self.source.next()?;
        if let Some(frame) = &frame {
            let (at, first) = *self.start.get_or_insert((Instant::now(), frame.time));
            let due = at + Duration::from_nanos(((frame.time - first) * 100) as u64);
            std::thread::sleep(due.saturating_duration_since(Instant::now()));
        }
        Ok(frame)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use std::sync::{Arc, Mutex};

    use windows::Win32::Foundation::{E_FAIL, E_NOTIMPL};

    use crate::audio::Output;

    use super::*;
    use crate::fixture;
    use crate::fruc::StandIn;

    fn clip(name: &'static str) -> Open {
        Box::new(move |device| Ok(Box::new(Reader::file(device, &fixture(name))?)))
    }

    /// Fails like FRUC at runtime after `left` frames.
    struct Failing {
        inner: StandIn,
        left: u32,
    }

    impl Interpolator for Failing {
        fn interpolate(&mut self, a: &Planes, b: &Planes, t: f64, out: &Planes) -> Result<bool> {
            if self.left == 0 {
                return Err(E_NOTIMPL.into());
            }
            self.left -= 1;
            self.inner
                .interpolate(a, b, t, out)
                .map(|_| self.left.is_multiple_of(2))
        }
    }

    fn presented(reports: &[Report]) -> Vec<bool> {
        reports
            .iter()
            .filter_map(|r| match r {
                Report::Presented { generated, .. } => Some(*generated),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn x2_on_30_in_60_alternates_real_and_generated_frames() {
        let generate: Generate = Box::new(|_, context, _| {
            Ok(Box::new(StandIn {
                context: context.clone(),
            }))
        });
        let reports = collect_with(
            clip("30in60_1080p.mp4"),
            generate,
            Some((Multiplier::X2, 30)),
        );
        let shown = presented(&reports);
        // The first frame shows alone; then each new game frame brings one generated frame.
        assert!(!shown[0]);
        for pair in shown[1..].chunks(2) {
            assert_eq!(pair, [true, false], "{shown:?}");
        }
        // 90 game frames in 3 seconds: 60 frames a second out.
        assert!((176..=180).contains(&shown.len()), "{}", shown.len());
        assert!(
            !reports
                .iter()
                .any(|r| matches!(r, Report::FrameGenFailed(_)))
        );
        // Stats carry the added latency: at least a game frame minus an output interval.
        let latency = reports.iter().find_map(|r| match r {
            Report::Stats(s) => Some(s.latency_ms),
            _ => None,
        });
        assert!(
            latency.is_some_and(|ms| ms >= 1000.0 / 30.0 - 1000.0 / 60.0),
            "{latency:?}"
        );
    }

    #[test]
    fn a_runtime_frame_generation_failure_turns_it_off_and_the_stream_goes_on() {
        let generate: Generate = Box::new(|_, context, _| {
            Ok(Box::new(Failing {
                inner: StandIn {
                    context: context.clone(),
                },
                left: 10,
            }))
        });
        let reports = collect_with(
            clip("30in60_1080p.mp4"),
            generate,
            Some((Multiplier::X2, 30)),
        );
        let failed = reports
            .iter()
            .position(|r| matches!(r, Report::FrameGenFailed(_)))
            .expect("no failure reported");
        let after = presented(&reports[failed..]);
        // Every frame shows again, unmodified, to the end of the clip.
        assert!(after.len() > 100 && after.iter().all(|g| !g), "{after:?}");
        assert_eq!(
            reports.last(),
            Some(&Report::Lost("The source ended.".into()))
        );
        let stats: Vec<_> = reports
            .iter()
            .filter_map(|r| match r {
                Report::Stats(s) => Some(*s),
                _ => None,
            })
            .collect();
        // Five of the ten generated frames were repeats.
        assert!(stats.iter().any(|s| s.repeated_frames == 5), "{stats:?}");
    }

    #[test]
    fn a_library_that_cannot_start_is_reported_and_playback_goes_on() {
        let reports = collect_with(
            clip("60_1080p.mp4"),
            Box::new(|_, _, _| Err(E_NOTIMPL.into())),
            Some((Multiplier::X2, 30)),
        );
        assert!(
            reports
                .iter()
                .any(|r| matches!(r, Report::FrameGenFailed(_)))
        );
        assert!(presented(&reports).len() >= 179);
    }

    /// A file that fails like an unplugged device after `frames` frames.
    struct Unplugged {
        reader: Reader,
        frames: u32,
    }

    impl FrameSource for Unplugged {
        fn format(&self) -> capture::Format {
            self.reader.format()
        }

        fn next(&mut self) -> Result<Option<capture::Frame>> {
            if self.frames == 0 {
                return Err(MF_E_VIDEO_RECORDING_DEVICE_INVALIDATED.into());
            }
            self.frames -= 1;
            self.reader.next()
        }
    }

    fn collect(open: Open) -> Vec<Report> {
        collect_with(open, Box::new(|_, _, _| Err(E_NOTIMPL.into())), None)
    }

    fn no_output() -> OpenOutput {
        Box::new(|| Err(E_FAIL.into()))
    }

    /// Runs to the end of the source, with frame generation set to `frame_gen` from the start.
    fn collect_with(
        open: Open,
        generate: Generate,
        frame_gen: Option<(Multiplier, u32)>,
    ) -> Vec<Report> {
        collect_parts(open, generate, no_output(), frame_gen)
    }

    fn collect_parts(
        open: Open,
        generate: Generate,
        output: OpenOutput,
        frame_gen: Option<(Multiplier, u32)>,
    ) -> Vec<Report> {
        let (tx, rx) = mpsc::channel();
        let parts = Parts {
            open,
            generate,
            output,
            warp: true,
        };
        let pipeline = Pipeline::with(parts, move |r| {
            let _ = tx.send(r);
        });
        if let Some((m, fps)) = frame_gen {
            pipeline.send(Control::FrameGen(m, Some(fps)));
        }
        let mut reports = Vec::new();
        while let Ok(r) = rx.recv_timeout(Duration::from_secs(30)) {
            let done = matches!(r, Report::Lost(_));
            reports.push(r);
            if done {
                break;
            }
        }
        drop(pipeline);
        reports
    }

    #[test]
    fn a_lost_device_stops_the_stream_with_an_error_and_the_process_carries_on() {
        let reports = collect(Box::new(|device| {
            Ok(Box::new(Unplugged {
                reader: Reader::file(device, &fixture("60_1080p.mp4"))?,
                frames: 10,
            }))
        }));
        assert_eq!(
            reports.last(),
            Some(&Report::Lost("The capture device was disconnected.".into()))
        );
        // Still running: a new pipeline starts and plays.
        let reports = collect(clip("60_1080p.mp4"));
        assert_eq!(
            reports.last(),
            Some(&Report::Lost("The source ended.".into()))
        );
    }

    #[test]
    fn a_paced_clip_reports_size_detection_and_stats() {
        let reports = collect(Box::new(|device| {
            Ok(Box::new(Paced::new(Reader::file(
                device,
                &fixture("30in60_1080p.mp4"),
            )?)))
        }));
        assert!(
            reports.contains(&Report::VideoSize(1280, 720)),
            "{reports:?}"
        );
        assert!(reports.contains(&Report::Detected(30)), "{reports:?}");
        let stats: Vec<_> = reports
            .iter()
            .filter_map(|r| match r {
                Report::Stats(s) => Some(*s),
                _ => None,
            })
            .collect();
        // WARP renders slower than real time, so only the values are checked, not the rate.
        assert!(stats.iter().all(|s| s.capture_fps > 0.0), "{stats:?}");
        assert_eq!(stats.last().map(|s| s.game_fps), Some(30), "{stats:?}");
    }

    /// When each packet was written, its media time and its samples.
    type Log = Arc<Mutex<Vec<(Instant, i64, Vec<f32>)>>>;

    /// An output that records what it is given.
    struct Recorder(Log);

    /// What a sample written now waits before it is heard.
    const RECORDER_QUEUE: Duration = Duration::from_millis(10);

    impl Output for Recorder {
        fn format(&self) -> (u32, u16) {
            (48000, 2)
        }

        fn queued(&self) -> Result<Duration> {
            Ok(RECORDER_QUEUE)
        }

        fn write(&mut self, samples: &[f32], time: i64) -> Result<usize> {
            let log = (Instant::now(), time, samples.to_vec());
            self.0.lock().unwrap().push(log);
            Ok(samples.len() / 2)
        }
    }

    fn recorder() -> (Log, OpenOutput) {
        let log = Arc::new(Mutex::new(Vec::new()));
        let output = log.clone();
        (log, Box::new(move || Ok(Box::new(Recorder(output)))))
    }

    #[test]
    fn no_output_device_is_reported_and_the_video_plays() {
        let reports = collect(clip("flash_beep_360p.mp4"));
        assert!(reports.contains(&Report::Audio(Some(NO_OUTPUT.into()))));
        assert!(presented(&reports).len() >= 177);
    }

    #[test]
    fn a_source_without_audio_is_reported_and_the_video_plays() {
        let (_, output) = recorder();
        let no_fruc: Generate = Box::new(|_, _, _| Err(E_NOTIMPL.into()));
        let reports = collect_parts(clip("30in60_1080p.mp4"), no_fruc, output, None);
        assert!(reports.contains(&Report::Audio(Some(NO_DEVICE_AUDIO.into()))));
        let shown = presented(&reports).len();
        assert!(shown >= 175, "{shown} frames, then {:?}", reports.last());
    }

    /// When the beep at 1 s is heard minus when the flash at 1 s is on screen.
    fn av_offset(frame_gen: Option<(Multiplier, u32)>) -> f64 {
        let (log, output) = recorder();
        let open: Open = Box::new(|device| {
            let clip = Reader::file(device, &fixture("flash_beep_360p.mp4"))?;
            Ok(Box::new(Paced::new(clip)))
        });
        let generate: Generate = Box::new(|_, context, _| {
            Ok(Box::new(StandIn {
                context: context.clone(),
            }))
        });
        let reports = collect_parts(open, generate, output, frame_gen);
        assert!(reports.contains(&Report::Audio(None)), "{reports:?}");

        let rate = 48000;
        let second = 10_000_000;
        let log = log.lock().unwrap();
        let refresh: Vec<_> = reports
            .iter()
            .filter(|r| matches!(r, Report::Refresh(_)))
            .collect();
        // When the sample at media time 1 s is heard, by the packet that holds it.
        let heard = log
            .iter()
            .find_map(|(written, time, samples)| {
                let len = (samples.len() / 2) as i64 * 10_000_000 / rate;
                ((*time..time + len).contains(&second)).then(|| {
                    *written + RECORDER_QUEUE + Duration::from_nanos((second - time) as u64 * 100)
                })
            })
            .unwrap_or_else(|| {
                let times: Vec<i64> = log.iter().map(|(_, t, _)| t / 10_000).collect();
                let video = presented(&reports).len();
                let stats: Vec<_> = reports.iter().filter(|r| matches!(r, Report::Stats(_))).collect();
                panic!(
                    "1 s never played: {video} frames, {refresh:?}, {stats:?}, audio at (ms) {times:?}"
                )
            });
        // The clip itself: the beep is heard with the flash. Media Foundation may keep the AAC
        // encoder delay (21 ms), so this only checks the fixture is roughly right.
        let onset = log
            .iter()
            .filter(|(_, time, _)| *time > 5_000_000)
            .find_map(|(_, time, samples)| {
                let i = samples.chunks(2).position(|f| f[0].abs() > 0.1)? as i64;
                Some(time + i * 10_000_000 / rate)
            });
        assert!(
            onset.is_some_and(|t| (t - second).abs() < 300_000),
            "beep at {onset:?}"
        );
        let flash = reports
            .iter()
            .find_map(|r| match r {
                Report::Presented {
                    generated: false,
                    time,
                    at,
                } if *time == second => Some(*at),
                _ => None,
            })
            .expect("the flash frame was never shown");
        let ms = |d: Duration| d.as_secs_f64() * 1000.0;
        ms(heard.saturating_duration_since(flash)) - ms(flash.saturating_duration_since(heard))
    }

    #[test]
    fn audio_stays_within_20_ms_of_the_video_with_frame_generation_off_and_at_x2() {
        let off = av_offset(None);
        assert!(
            off.abs() < 20.0,
            "frame generation off: audio {off:.1} ms after video"
        );
        let x2 = av_offset(Some((Multiplier::X2, 30)));
        assert!(x2.abs() < 20.0, "x2: audio {x2:.1} ms after video");
    }

    #[test]
    fn a_paced_clip_is_not_read_faster_than_real_time() {
        let (device, _) = d3d::device(true).unwrap();
        let mut paced = Paced::new(Reader::file(&device, &fixture("60_1080p.mp4")).unwrap());
        let start = Instant::now();
        for _ in 0..31 {
            paced.next().unwrap().unwrap();
        }
        // 30 intervals of 1/60 s.
        assert!(
            start.elapsed() >= Duration::from_millis(490),
            "{:?}",
            start.elapsed()
        );
    }
}

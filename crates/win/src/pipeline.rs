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
    },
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
        Self::with(open, generate, false, report)
    }

    /// `warp` renders in software, for runners without a GPU.
    pub fn with(
        open: Open,
        generate: Generate,
        warp: bool,
        mut report: impl FnMut(Report) + Send + 'static,
    ) -> Self {
        let (control, controls) = channel();
        let thread = std::thread::spawn(move || {
            if let Err(e) = run(open, generate, warp, &controls, &mut report) {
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

fn run(
    open: Open,
    generate: Generate,
    warp: bool,
    controls: &Receiver<Option<Control>>,
    report: &mut dyn FnMut(Report),
) -> Result<()> {
    capture::init();
    let (device, context) = d3d::device(warp)?;
    let mut source = open(&device)?;
    let f = source.format();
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
    let generated = Planes::new(&device, f.width, f.height, f.p010)?;
    // The multiplier and game frame rate while frame generation is on, and its interpolator.
    let mut frame_gen: Option<(Multiplier, u32, Box<dyn Interpolator>)> = None;
    let (mut processing, mut repeated) = (Duration::ZERO, 0u64);
    let mut cadence = Cadence::new(f.fps, DEFAULT_REPEAT_THRESHOLD);
    let mut refresh = window.refresh_hz();
    report(Report::Refresh(refresh));
    report(Report::VideoSize(w, h));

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
                        (m, Some(fps), None) => match generate(&device, &context, f) {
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

        let Some(frame) = source.next()? else {
            report(Report::Lost("The source ended.".into()));
            return Ok(());
        };
        let (now, before) = (&planes[n % 2], &planes[(n + 1) % 2]);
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
                    window.present(&renderer, &generated)?;
                    report(Report::Presented { generated: true });
                    second.2 += 1;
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
                window.present(&renderer, now)?;
                report(Report::Presented { generated: false });
                second.2 += 1;
            }
            _ => {
                window.present(&renderer, now)?;
                report(Report::Presented { generated: false });
                second.2 += 1;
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

    use windows::Win32::Foundation::E_NOTIMPL;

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
                Report::Presented { generated } => Some(*generated),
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

    /// Runs to the end of the source, with frame generation set to `frame_gen` from the start.
    fn collect_with(
        open: Open,
        generate: Generate,
        frame_gen: Option<(Multiplier, u32)>,
    ) -> Vec<Report> {
        let (tx, rx) = mpsc::channel();
        let pipeline = Pipeline::with(open, generate, true, move |r| {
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

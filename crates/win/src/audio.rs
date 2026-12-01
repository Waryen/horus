//! Audio passthrough: the source's audio, held to match the video delay and played on the
//! default output device through WASAPI shared mode.

use std::collections::VecDeque;
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use horus_core::av::audio_delay;

use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree};
use windows::core::Result;

/// Interleaved 32-bit float samples in the output's format, from media time `time` (100 ns).
pub struct Packet {
    pub time: i64,
    pub samples: Vec<f32>,
}

/// Where samples go: WASAPI, or a recorder in tests.
pub trait Output {
    /// Sample rate and channel count the output plays.
    fn format(&self) -> (u32, u16);
    /// How long a sample written now waits before it is heard.
    fn queued(&self) -> Result<Duration>;
    /// Writes as many frames as fit and returns how many. `time` is the media time of the first.
    fn write(&mut self, samples: &[f32], time: i64) -> Result<usize>;
}

pub type OpenOutput = Box<dyn FnOnce() -> Result<Box<dyn Output>> + Send>;

/// The default render device in shared mode, in its mix format.
pub struct Wasapi {
    client: IAudioClient,
    render: IAudioRenderClient,
    rate: u32,
    channels: u16,
    buffer: u32,
    latency: Duration,
}

impl Wasapi {
    /// Fails with `E_NOTFOUND` when there is no output device.
    pub fn open() -> Result<Box<dyn Output>> {
        crate::capture::init();
        unsafe {
            let devices: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let device = devices.GetDefaultAudioEndpoint(eRender, eConsole)?;
            let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
            let mix = client.GetMixFormat()?;
            let (rate, channels, bits) = (
                (*mix).nSamplesPerSec,
                (*mix).nChannels,
                (*mix).wBitsPerSample,
            );
            // ponytail: shared-mode mix formats are 32-bit float on Windows 10 and 11; others
            // would need a conversion step here.
            let result = if bits == 32 {
                // 100 ms of buffer; the player keeps it nearly empty.
                client.Initialize(AUDCLNT_SHAREMODE_SHARED, 0, 1_000_000, 0, mix, None)
            } else {
                Err(windows::Win32::Foundation::E_NOTIMPL.into())
            };
            CoTaskMemFree(Some(mix as _));
            result?;
            let buffer = client.GetBufferSize()?;
            let latency = Duration::from_nanos(client.GetStreamLatency()? as u64 * 100);
            let render = client.GetService()?;
            client.Start()?;
            Ok(Box::new(Self {
                client,
                render,
                rate,
                channels,
                buffer,
                latency,
            }))
        }
    }
}

impl Output for Wasapi {
    fn format(&self) -> (u32, u16) {
        (self.rate, self.channels)
    }

    fn queued(&self) -> Result<Duration> {
        let padding = unsafe { self.client.GetCurrentPadding()? };
        Ok(self.latency + Duration::from_secs(1) * padding / self.rate)
    }

    fn write(&mut self, samples: &[f32], _: i64) -> Result<usize> {
        unsafe {
            let free = self.buffer - self.client.GetCurrentPadding()?;
            let frames = (samples.len() / usize::from(self.channels)).min(free as usize);
            if frames == 0 {
                return Ok(0);
            }
            let data = self.render.GetBuffer(frames as u32)? as *mut f32;
            let n = frames * usize::from(self.channels);
            std::ptr::copy_nonoverlapping(samples.as_ptr(), data, n);
            self.render.ReleaseBuffer(frames as u32, 0)?;
            Ok(frames)
        }
    }
}

impl Drop for Wasapi {
    fn drop(&mut self) {
        unsafe {
            let _ = self.client.Stop();
        }
    }
}

enum Message {
    /// The video frame with media time `media` arrived at `wall`.
    Clock {
        wall: Instant,
        media: i64,
    },
    /// The video delay audio has to match.
    Delay(Duration),
    Packet(Packet),
}

/// Plays packets on its own thread, each when the video showing the same media time is on
/// screen: the media time's arrival (`wall + time - media`) plus the video delay.
pub struct Player {
    messages: Sender<Option<Message>>,
    thread: Option<JoinHandle<()>>,
}

/// Packets this late are dropped, so audio catches up after a delay change.
const LATE: Duration = Duration::from_millis(40);

impl Player {
    /// Opens the output on the player's thread. Returns the format to deliver samples in.
    pub fn start(open: OpenOutput) -> Result<(Self, (u32, u16))> {
        let (messages, inbox) = channel();
        let (opened, format) = channel();
        let thread = std::thread::spawn(move || match open() {
            Ok(mut output) => {
                let _ = opened.send(Ok(output.format()));
                run(&mut *output, &inbox);
            }
            Err(e) => {
                let _ = opened.send(Err(e));
            }
        });
        let format = format
            .recv()
            .unwrap_or(Err(windows::Win32::Foundation::E_FAIL.into()))?;
        Ok((
            Self {
                messages,
                thread: Some(thread),
            },
            format,
        ))
    }

    pub fn clock(&self, wall: Instant, media: i64) {
        let _ = self.messages.send(Some(Message::Clock { wall, media }));
    }

    pub fn delay(&self, delay: Duration) {
        let _ = self.messages.send(Some(Message::Delay(delay)));
    }

    pub fn play(&self, packet: Packet) {
        let _ = self.messages.send(Some(Message::Packet(packet)));
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        let _ = self.messages.send(None);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn run(output: &mut dyn Output, inbox: &Receiver<Option<Message>>) {
    let (rate, channels) = output.format();
    let channels = usize::from(channels);
    let mut queue: VecDeque<Packet> = VecDeque::new();
    let mut clock = None;
    let mut delay = Duration::ZERO;
    loop {
        loop {
            match inbox.try_recv() {
                Ok(Some(Message::Clock { wall, media })) => clock = Some((wall, media)),
                Ok(Some(Message::Delay(d))) => delay = d,
                Ok(Some(Message::Packet(p))) => queue.push_back(p),
                Ok(None) | Err(TryRecvError::Disconnected) => return,
                Err(TryRecvError::Empty) => break,
            }
        }
        if let Some((wall, media)) = clock {
            let Ok(queued) = output.queued() else { return };
            // The output adds its own latency: hold only the rest of the video delay.
            let hold = audio_delay(delay, queued);
            let now = Instant::now();
            while let Some(packet) = queue.front_mut() {
                // Before the clock's frame (negative offset) or after it.
                let offset = Duration::from_nanos(packet.time.abs_diff(media) * 100);
                let arrived = if packet.time >= media {
                    wall + offset
                } else {
                    wall.checked_sub(offset).unwrap_or(wall)
                };
                let due = arrived + hold;
                if due > now {
                    break;
                }
                if now - due > LATE {
                    queue.pop_front();
                    continue;
                }
                let Ok(frames) = output.write(&packet.samples, packet.time) else {
                    return;
                };
                if frames * channels == packet.samples.len() {
                    queue.pop_front();
                } else {
                    // The rest plays next round: the device buffer is full.
                    packet.samples.drain(..frames * channels);
                    packet.time += (frames as i64) * 10_000_000 / i64::from(rate);
                    break;
                }
            }
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

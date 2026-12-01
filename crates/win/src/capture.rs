//! Capture devices, their modes and hotplug, and the Media Foundation source reader that
//! delivers frames as D3D11 textures, from a device or from a file.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, Once};
use std::time::Duration;

use horus_core::state::{Device, Mode};
use windows::Win32::Devices::DeviceAndDriverInstallation::*;
use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11Texture2D};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoTaskMemFree};
use windows::core::{GUID, Interface, PCWSTR, PWSTR, Result};

/// One decoded frame. The texture belongs to the reader and is reused: copy what you keep.
pub struct Frame {
    pub texture: ID3D11Texture2D,
    /// Decoders hand out slices of a texture array.
    pub subresource: u32,
    /// Sample time in 100 ns units.
    pub time: i64,
}

/// What a source delivers. Textures may be larger (decoders pad to 16 lines): use this size.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Format {
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    /// 10-bit P010 frames, else 8-bit NV12.
    pub p010: bool,
}

/// A source of frames: a capture device or a file, through the same reader, or raw frames.
pub trait FrameSource {
    fn format(&self) -> Format;
    /// The next frame, or `None` at the end of a file. An error means the source is lost.
    fn next(&mut self) -> Result<Option<Frame>>;
}

/// COM on this thread and Media Foundation for the process. Safe to call again.
pub fn init() {
    static STARTUP: Once = Once::new();
    unsafe {
        // Already initialized (either way) is fine: only the reader's own calls matter.
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        STARTUP.call_once(|| {
            MFStartup(MF_VERSION, MFSTARTUP_FULL).expect("Media Foundation is not available");
        });
    }
}

/// The connected video capture devices with the modes each reports. A device whose modes
/// cannot be read (for example one in use elsewhere) has none.
pub fn list() -> Result<Vec<Device>> {
    init();
    unsafe {
        let mut attrs = None;
        MFCreateAttributes(&mut attrs, 1)?;
        let attrs = attrs.unwrap();
        attrs.SetGUID(
            &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE,
            &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID,
        )?;
        let mut array = std::ptr::null_mut();
        let mut count = 0;
        MFEnumDeviceSources(&attrs, &mut array, &mut count)?;
        // With no device the array is null, which `from_raw_parts` does not accept.
        let activates = if array.is_null() {
            Vec::new()
        } else {
            std::slice::from_raw_parts(array, count as usize).to_vec()
        };
        CoTaskMemFree(Some(array as _));

        let mut devices = Vec::new();
        for activate in activates.into_iter().flatten() {
            let modes = activate
                .ActivateObject::<IMFMediaSource>()
                .and_then(|source| {
                    let modes = modes(&source);
                    let _ = source.Shutdown();
                    modes
                })
                .unwrap_or_default();
            let _ = activate.ShutdownObject();
            devices.push(Device {
                id: string(
                    &activate,
                    &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_SYMBOLIC_LINK,
                )?,
                name: string(&activate, &MF_DEVSOURCE_ATTRIBUTE_FRIENDLY_NAME)?,
                modes,
            });
        }
        Ok(devices)
    }
}

/// The distinct sizes and frame rates of a source's native video types, largest first.
unsafe fn modes(source: &IMFMediaSource) -> Result<Vec<Mode>> {
    unsafe {
        let reader = MFCreateSourceReaderFromMediaSource(source, None)?;
        let mut modes = Vec::new();
        let mut index = 0;
        while let Ok(ty) = reader.GetNativeMediaType(VIDEO, index) {
            index += 1;
            let mode = mode(&ty);
            if mode.width > 0 && mode.fps_den > 0 && !modes.contains(&mode) {
                modes.push(mode);
            }
        }
        modes.sort_by_key(|m| {
            std::cmp::Reverse((
                m.width * m.height,
                u64::from(m.fps_num) * 1000 / u64::from(m.fps_den),
            ))
        });
        Ok(modes)
    }
}

const VIDEO: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;

fn mode(ty: &IMFMediaType) -> Mode {
    let (width, height) = split(unsafe { ty.GetUINT64(&MF_MT_FRAME_SIZE) }.unwrap_or(0));
    let (fps_num, fps_den) = split(unsafe { ty.GetUINT64(&MF_MT_FRAME_RATE) }.unwrap_or(0));
    Mode {
        width,
        height,
        fps_num,
        fps_den,
    }
}

/// Media Foundation packs two `u32`s (size, ratio) into one `u64`, high word first.
fn split(v: u64) -> (u32, u32) {
    ((v >> 32) as u32, v as u32)
}

unsafe fn string(activate: &IMFActivate, key: &GUID) -> Result<String> {
    unsafe {
        let mut value = PWSTR::null();
        let mut len = 0;
        activate.GetAllocatedString(key, &mut value, &mut len)?;
        let s = value.to_string().unwrap_or_default();
        CoTaskMemFree(Some(value.0 as _));
        Ok(s)
    }
}

/// `KSCATEGORY_VIDEO_CAMERA`: the interface class UVC devices register.
const VIDEO_CAMERA: GUID = GUID::from_u128(0xe5323777_f976_4f5b_9b55_b94699c46e44);

/// Calls back with the device list each time a camera-class device arrives or leaves.
pub struct Watch {
    inner: Box<Inner>,
    handle: HCMNOTIFICATION,
}

type List = Box<dyn Fn() -> Result<Vec<Device>> + Send + Sync>;
type OnChange = Box<dyn Fn(Vec<Device>) + Send + Sync>;

struct Inner {
    list: List,
    on_change: OnChange,
    last: Mutex<Vec<Device>>,
}

impl Inner {
    fn refresh(&self) {
        init();
        let Ok(mut devices) = (self.list)() else {
            return;
        };
        let mut last = self.last.lock().unwrap();
        // A device in use by our own stream cannot report its modes: keep the ones it had.
        for device in devices.iter_mut().filter(|d| d.modes.is_empty()) {
            if let Some(known) = last.iter().find(|d| d.id == device.id) {
                device.modes = known.modes.clone();
            }
        }
        *last = devices.clone();
        (self.on_change)(devices);
    }
}

unsafe extern "system" fn notified(
    _: HCMNOTIFICATION,
    context: *const core::ffi::c_void,
    action: CM_NOTIFY_ACTION,
    _: *const CM_NOTIFY_EVENT_DATA,
    _: u32,
) -> u32 {
    if action == CM_NOTIFY_ACTION_DEVICEINTERFACEARRIVAL
        || action == CM_NOTIFY_ACTION_DEVICEINTERFACEREMOVAL
    {
        unsafe { &*(context as *const Inner) }.refresh();
    }
    0
}

impl Watch {
    /// Sends the current list right away, then on every change.
    pub fn start(on_change: impl Fn(Vec<Device>) + Send + Sync + 'static) -> Result<Self> {
        Self::with(Box::new(list), Box::new(on_change))
    }

    fn with(list: List, on_change: OnChange) -> Result<Self> {
        let inner = Box::new(Inner {
            list,
            on_change,
            last: Mutex::new(Vec::new()),
        });
        let mut filter = CM_NOTIFY_FILTER {
            cbSize: size_of::<CM_NOTIFY_FILTER>() as u32,
            FilterType: CM_NOTIFY_FILTER_TYPE_DEVICEINTERFACE,
            ..Default::default()
        };
        filter.u.DeviceInterface.ClassGuid = VIDEO_CAMERA;
        let mut handle = HCMNOTIFICATION::default();
        let context = &*inner as *const Inner as *const core::ffi::c_void;
        let r = unsafe {
            CM_Register_Notification(&filter, Some(context), Some(notified), &mut handle)
        };
        if r != CR_SUCCESS {
            let message = format!("could not watch for capture devices: {r:?}");
            return Err(windows::core::Error::new(
                windows::Win32::Foundation::E_FAIL,
                message,
            ));
        }
        inner.refresh();
        Ok(Self { inner, handle })
    }

    pub fn devices(&self) -> Vec<Device> {
        self.inner.last.lock().unwrap().clone()
    }
}

// SAFETY: the notification handle is only passed back to `CM_Unregister_Notification`, which
// may be called from any thread; `inner` is `Send + Sync`.
unsafe impl Send for Watch {}
unsafe impl Sync for Watch {}

impl Drop for Watch {
    fn drop(&mut self) {
        // Waits for a running callback, so `inner` outlives it.
        unsafe {
            let _ = CM_Unregister_Notification(self.handle);
        }
    }
}

/// Calls `on_stall` once if [`Watchdog::feed`] is not called for `timeout`. Stops when dropped.
pub struct Watchdog {
    shared: Arc<(Mutex<bool>, Condvar)>,
    fired: Arc<AtomicBool>,
}

impl Watchdog {
    pub fn new(timeout: Duration, on_stall: impl FnOnce() + Send + 'static) -> Self {
        // `true` in the mutex: fed since the last check, or (on drop) stop.
        let shared = Arc::new((Mutex::new(false), Condvar::new()));
        let fired = Arc::new(AtomicBool::new(false));
        let (s, f) = (shared.clone(), fired.clone());
        std::thread::spawn(move || {
            let (fed, wake) = &*s;
            let mut fed = fed.lock().unwrap();
            loop {
                let (guard, waited) = wake.wait_timeout(fed, timeout).unwrap();
                fed = guard;
                if Arc::strong_count(&s) == 1 {
                    return;
                }
                if waited.timed_out() && !*fed {
                    f.store(true, Ordering::SeqCst);
                    drop(fed);
                    on_stall();
                    return;
                }
                *fed = false;
            }
        });
        Self { shared, fired }
    }

    pub fn feed(&self) {
        *self.shared.0.lock().unwrap() = true;
    }

    pub fn fired(&self) -> bool {
        self.fired.load(Ordering::SeqCst)
    }
}

impl Drop for Watchdog {
    fn drop(&mut self) {
        self.shared.1.notify_one();
    }
}

/// A device that sends nothing for this long counts as lost (the console turned off, the
/// cable pulled on the HDMI side). Long enough for a device to start streaming.
const STALL: Duration = Duration::from_secs(3);

/// A media source handed to the watchdog thread: Media Foundation sources are free-threaded.
struct Shutdown(IMFMediaSource);
unsafe impl Send for Shutdown {}

impl Shutdown {
    fn run(self) {
        let _ = unsafe { self.0.Shutdown() };
    }
}

/// The source reader on a D3D11 device: frames arrive as textures on that device.
pub struct Reader {
    reader: IMFSourceReader,
    source: Option<IMFMediaSource>,
    format: Format,
    watchdog: Option<Watchdog>,
}

impl Reader {
    /// Opens the device with this symbolic link in `mode`, preferring a 10-bit type.
    pub fn device(device: &ID3D11Device, link: &str, mode: Mode) -> Result<Self> {
        init();
        unsafe {
            let mut attrs = None;
            MFCreateAttributes(&mut attrs, 2)?;
            let attrs = attrs.unwrap();
            attrs.SetGUID(
                &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE,
                &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID,
            )?;
            let link = wide(link);
            attrs.SetString(
                &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_SYMBOLIC_LINK,
                PCWSTR(link.as_ptr()),
            )?;
            let source = MFCreateDeviceSource(&attrs)?;
            let reader = MFCreateSourceReaderFromMediaSource(&source, &reader_attributes(device)?)?;
            let mut chosen: Option<IMFMediaType> = None;
            let mut index = 0;
            while let Ok(ty) = reader.GetNativeMediaType(VIDEO, index) {
                index += 1;
                if super::capture::mode(&ty) == mode && (chosen.is_none() || is_p010(&ty)) {
                    chosen = Some(ty);
                }
            }
            let Some(native) = chosen else {
                let _ = source.Shutdown();
                return Err(MF_E_INVALIDMEDIATYPE.into());
            };
            reader.SetCurrentMediaType(VIDEO, None, &native)?;
            let mut this = Self::finish(reader, Some(source.clone()), is_p010(&native))?;
            // A blocked read only returns once the source shuts down.
            let shutdown = Shutdown(source);
            this.watchdog = Some(Watchdog::new(STALL, move || shutdown.run()));
            Ok(this)
        }
    }

    /// Opens a clip through the same reader code.
    pub fn file(device: &ID3D11Device, path: &Path) -> Result<Self> {
        init();
        unsafe {
            let url = wide(&path.to_string_lossy());
            let reader =
                MFCreateSourceReaderFromURL(PCWSTR(url.as_ptr()), &reader_attributes(device)?)?;
            // A file names its codec, not its bit depth: the decoder takes P010 only if 10-bit.
            Self::finish(reader, None, true)
        }
    }

    /// Asks for P010 output (when `try_p010`) or NV12, and reads back the format the reader
    /// settled on.
    unsafe fn finish(
        reader: IMFSourceReader,
        source: Option<IMFMediaSource>,
        try_p010: bool,
    ) -> Result<Self> {
        unsafe {
            reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
            reader.SetStreamSelection(VIDEO, true)?;
            let set = |subtype: &GUID| {
                let wanted = MFCreateMediaType()?;
                wanted.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
                wanted.SetGUID(&MF_MT_SUBTYPE, subtype)?;
                reader.SetCurrentMediaType(VIDEO, None, &wanted)
            };
            let p010 = try_p010 && set(&MFVideoFormat_P010).is_ok();
            if !p010 {
                set(&MFVideoFormat_NV12)?;
            }
            let current = reader.GetCurrentMediaType(VIDEO)?;
            let mode = mode(&current);
            Ok(Self {
                reader,
                source,
                watchdog: None,
                format: Format {
                    width: mode.width,
                    height: mode.height,
                    fps: f64::from(mode.fps_num) / f64::from(mode.fps_den.max(1)),
                    p010,
                },
            })
        }
    }
}

impl FrameSource for Reader {
    fn format(&self) -> Format {
        self.format
    }

    // ponytail: synchronous reads block while a connected device sends nothing, so only an
    // unplug or a reader error is noticed; an async reader with a timeout would catch a stall.
    fn next(&mut self) -> Result<Option<Frame>> {
        unsafe {
            loop {
                let (mut flags, mut time, mut sample) = (0, 0, None);
                let read = self.reader.ReadSample(
                    VIDEO,
                    0,
                    None,
                    Some(&mut flags),
                    Some(&mut time),
                    Some(&mut sample),
                );
                if self.watchdog.as_ref().is_some_and(Watchdog::fired) {
                    return Err(MF_E_HW_MFT_FAILED_START_STREAMING.into());
                }
                read?;
                if let Some(watchdog) = &self.watchdog {
                    watchdog.feed();
                }
                if flags & MF_SOURCE_READERF_ERROR.0 as u32 != 0 {
                    return Err(MF_E_VIDEO_RECORDING_DEVICE_INVALIDATED.into());
                }
                if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                    return Ok(None);
                }
                let Some(sample) = sample else { continue };
                let dxgi: IMFDXGIBuffer = sample.GetBufferByIndex(0)?.cast()?;
                let mut texture: Option<ID3D11Texture2D> = None;
                dxgi.GetResource(&ID3D11Texture2D::IID, &mut texture as *mut _ as *mut _)?;
                return Ok(Some(Frame {
                    texture: texture.unwrap(),
                    subresource: dxgi.GetSubresourceIndex()?,
                    time,
                }));
            }
        }
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        if let Some(source) = &self.source {
            unsafe {
                let _ = source.Shutdown();
            }
        }
    }
}

/// Reader attributes that make decoded frames arrive as textures on `device`.
unsafe fn reader_attributes(device: &ID3D11Device) -> Result<IMFAttributes> {
    unsafe {
        let mut token = 0;
        let mut manager = None;
        MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
        let manager = manager.unwrap();
        manager.ResetDevice(device, token)?;
        let mut attrs = None;
        MFCreateAttributes(&mut attrs, 3)?;
        let attrs = attrs.unwrap();
        attrs.SetUnknown(&MF_SOURCE_READER_D3D_MANAGER, &manager)?;
        attrs.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1)?;
        // Converts MJPG and YUY2 device types to NV12 on the GPU.
        attrs.SetUINT32(&MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, 1)?;
        Ok(attrs)
    }
}

unsafe fn is_p010(ty: &IMFMediaType) -> bool {
    unsafe { ty.GetGUID(&MF_MT_SUBTYPE) }.is_ok_and(|s| s == MFVideoFormat_P010)
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::{d3d, fixture};

    fn card(id: &str, modes: Vec<Mode>) -> Device {
        Device {
            id: id.into(),
            name: "Game Capture 4K S".into(),
            modes,
        }
    }

    const HD: Mode = Mode {
        width: 1920,
        height: 1080,
        fps_num: 60,
        fps_den: 1,
    };

    #[test]
    fn arrival_and_removal_notifications_update_the_list() {
        let connected = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::new(Mutex::new(Vec::new()));
        let watch = {
            let (connected, seen) = (connected.clone(), seen.clone());
            Watch::with(
                Box::new(move || Ok(connected.lock().unwrap().clone())),
                Box::new(move |list| seen.lock().unwrap().push(list)),
            )
            .unwrap()
        };
        let notify = |action| unsafe {
            let context = &*watch.inner as *const Inner as *const core::ffi::c_void;
            notified(
                HCMNOTIFICATION::default(),
                context,
                action,
                std::ptr::null(),
                0,
            )
        };

        connected.lock().unwrap().push(card("4ks", vec![HD]));
        notify(CM_NOTIFY_ACTION_DEVICEINTERFACEARRIVAL);
        assert_eq!(watch.devices(), [card("4ks", vec![HD])]);
        // While streaming the device cannot report its modes: the known ones are kept.
        *connected.lock().unwrap() = vec![card("4ks", vec![])];
        notify(CM_NOTIFY_ACTION_DEVICEINTERFACEARRIVAL);
        assert_eq!(watch.devices(), [card("4ks", vec![HD])]);
        connected.lock().unwrap().clear();
        notify(CM_NOTIFY_ACTION_DEVICEINTERFACEREMOVAL);
        assert_eq!(watch.devices(), []);

        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 4, "the start and each notification: {seen:?}");
        assert!(seen[0].is_empty() && seen[3].is_empty());
    }

    #[test]
    fn watchdog_fires_once_when_frames_stop() {
        let (tx, rx) = std::sync::mpsc::channel();
        let dog = Watchdog::new(Duration::from_millis(100), move || tx.send(()).unwrap());
        for _ in 0..10 {
            std::thread::sleep(Duration::from_millis(30));
            dog.feed();
        }
        assert!(!dog.fired(), "fed every 30 ms");
        rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(dog.fired());
        drop(Watchdog::new(Duration::from_millis(50), || {
            panic!("stopped watchdogs never fire")
        }));
        std::thread::sleep(Duration::from_millis(150));
    }

    #[test]
    fn real_registration_and_listing_work_without_a_device() {
        let watch = Watch::start(|_| {}).unwrap();
        // A hosted runner has no capture device.
        assert_eq!(watch.devices(), list().unwrap());
    }

    #[test]
    fn a_file_delivers_frames_through_the_reader() {
        let (device, _) = d3d::device(true).unwrap();
        let mut reader = Reader::file(&device, &fixture("60_1080p.mp4")).unwrap();
        let format = reader.format();
        assert_eq!(
            (format.width, format.height, format.p010),
            (1920, 1080, false)
        );
        assert!((format.fps - 60.0).abs() < 0.01, "{format:?}");
        let mut times = Vec::new();
        while let Some(frame) = reader.next().unwrap() {
            assert_eq!(unsafe { frame.texture.GetDevice() }.unwrap(), device);
            times.push(frame.time);
        }
        // Three seconds at 60 fps; the encoder may end a frame early.
        assert!((179..=180).contains(&times.len()), "{}", times.len());
        assert!(times.is_sorted());
    }
}

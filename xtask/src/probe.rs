//! `xtask probe [--file <clip>]`: the capture devices Media Foundation sees, the media types
//! each reports, and whether frames arrive as D3D11 textures at the mode rate (spike 1). With
//! `--file` it reads a clip through the same reader code instead. Writes `probe.txt` next to the
//! executable for the maintainer to send back.

use std::fmt::Write as _;
use std::path::Path;
use std::time::Instant;

use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE, D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP,
};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::core::{GUID, Interface, PCWSTR, PWSTR, Result};

use crate::runner_probe::fourcc;

/// Frames read per mode: two seconds at 60 fps.
const FRAMES: u32 = 120;

pub fn run(file: Option<&Path>, report: &Path) -> std::result::Result<(), String> {
    let mut out = String::new();
    let result = unsafe {
        match file {
            Some(file) => read_file(file, &mut out),
            None => list(&mut out),
        }
    };
    if let Err(e) = result {
        let _ = writeln!(out, "FAIL {e}");
    }
    print!("{out}");
    std::fs::write(report, out).map_err(|e| format!("{}: {e}", report.display()))
}

unsafe fn list(out: &mut String) -> Result<()> {
    unsafe {
        MFStartup(MF_VERSION, MFSTARTUP_FULL)?;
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
        let devices = if array.is_null() {
            Vec::new()
        } else {
            std::slice::from_raw_parts(array, count as usize).to_vec()
        };
        CoTaskMemFree(Some(array as _));

        if devices.is_empty() {
            let _ = writeln!(out, "no capture device found");
        }
        for device in devices.into_iter().flatten() {
            let name = string(&device, &MF_DEVSOURCE_ATTRIBUTE_FRIENDLY_NAME)?;
            let link = string(
                &device,
                &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_SYMBOLIC_LINK,
            )?;
            let _ = writeln!(out, "device: {name}\n  link: {link}");
            if let Err(e) = media_types(&device, out) {
                let _ = writeln!(out, "  FAIL {e}");
            }
        }
        Ok(())
    }
}

/// One line per native video type: format, size, frame rate and transfer function. Then reads
/// frames once per distinct size and rate.
unsafe fn media_types(device: &IMFActivate, out: &mut String) -> Result<()> {
    unsafe {
        let d3d = d3d_device(out)?;
        let source: IMFMediaSource = device.ActivateObject()?;
        let reader = MFCreateSourceReaderFromMediaSource(&source, &reader_attributes(&d3d)?)?;
        let stream = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
        let mut types = Vec::new();
        while let Ok(ty) = reader.GetNativeMediaType(stream, types.len() as u32) {
            let _ = writeln!(out, "  {}", describe(&ty));
            types.push(ty);
        }
        if types.is_empty() {
            let _ = writeln!(out, "  no video media type");
        }
        // One read per size and rate, preferring a 10-bit type, so HDR shows if it exists.
        let mut read: Vec<(u64, u64)> = Vec::new();
        types.sort_by_key(|ty| !is_p010(ty));
        for ty in &types {
            let key = (
                ty.GetUINT64(&MF_MT_FRAME_SIZE).unwrap_or(0),
                ty.GetUINT64(&MF_MT_FRAME_RATE).unwrap_or(0),
            );
            if read.contains(&key) {
                continue;
            }
            read.push(key);
            let line = reader
                .SetCurrentMediaType(stream, None, ty)
                .and_then(|()| read_frames(&reader, &d3d))
                .unwrap_or_else(|e| format!("FAIL {e}"));
            let _ = writeln!(out, "  read {}: {line}", describe(ty));
        }
        source.Shutdown()?;
        device.ShutdownObject()?;
        Ok(())
    }
}

/// The same reader code on a clip: the CI check of spike 1, since runners have no device.
unsafe fn read_file(file: &Path, out: &mut String) -> Result<()> {
    unsafe {
        MFStartup(MF_VERSION, MFSTARTUP_FULL)?;
        let d3d = d3d_device(out)?;
        let url: Vec<u16> = file.to_string_lossy().encode_utf16().chain([0]).collect();
        let reader = MFCreateSourceReaderFromURL(PCWSTR(url.as_ptr()), &reader_attributes(&d3d)?)?;
        let stream = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
        let native = reader.GetNativeMediaType(stream, 0)?;
        let _ = writeln!(out, "file: {}", file.display());
        let _ = writeln!(
            out,
            "  read {}: {}",
            describe(&native),
            read_frames(&reader, &d3d)?
        );
        Ok(())
    }
}

/// The GPU the app would use; WARP on a runner without one.
unsafe fn d3d_device(out: &mut String) -> Result<ID3D11Device> {
    let mut last = None;
    for driver in [D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP] {
        match unsafe { create_device(driver) } {
            Ok(device) => {
                let name = if driver == D3D_DRIVER_TYPE_HARDWARE {
                    "hardware"
                } else {
                    "WARP"
                };
                let _ = writeln!(out, "d3d11 device: {name}");
                return Ok(device);
            }
            Err(e) => last = Some(e),
        }
    }
    Err(last.unwrap())
}

unsafe fn create_device(driver: D3D_DRIVER_TYPE) -> Result<ID3D11Device> {
    unsafe {
        let mut device = None;
        D3D11CreateDevice(
            None,
            driver,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            None,
        )?;
        let device = device.unwrap();
        // Media Foundation uses the device from its own threads.
        let _ = device
            .cast::<ID3D11Multithread>()?
            .SetMultithreadProtected(true);
        Ok(device)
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

/// Asks for NV12, or P010 when the source type is 10-bit, reads [`FRAMES`] frames and reports
/// how many came as textures and the frame rate, from sample times and from the wall clock.
unsafe fn read_frames(reader: &IMFSourceReader, device: &ID3D11Device) -> Result<String> {
    unsafe {
        let stream = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
        let native = reader.GetCurrentMediaType(stream)?;
        let subtype = if is_p010(&native) {
            MFVideoFormat_P010
        } else {
            MFVideoFormat_NV12
        };
        let wanted = MFCreateMediaType()?;
        wanted.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        wanted.SetGUID(&MF_MT_SUBTYPE, &subtype)?;
        reader.SetCurrentMediaType(stream, None, &wanted)?;
        reader.SetStreamSelection(stream, true)?;

        let (mut frames, mut textures, mut foreign) = (0u32, 0u32, 0u32);
        let mut format = String::from("none");
        let (mut first, mut last) = (None, 0i64);
        let mut started = None;
        while frames < FRAMES {
            let mut flags = 0;
            let mut time = 0;
            let mut sample = None;
            reader.ReadSample(
                stream,
                0,
                None,
                Some(&mut flags),
                Some(&mut time),
                Some(&mut sample),
            )?;
            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                break;
            }
            let Some(sample) = sample else { continue };
            // The clock starts at the first frame: a device takes a while to start streaming.
            started.get_or_insert_with(Instant::now);
            first.get_or_insert(time);
            last = time;
            frames += 1;
            let buffer = sample.GetBufferByIndex(0)?;
            let Ok(dxgi) = buffer.cast::<IMFDXGIBuffer>() else {
                continue;
            };
            let mut texture: Option<ID3D11Texture2D> = None;
            dxgi.GetResource(&ID3D11Texture2D::IID, &mut texture as *mut _ as *mut _)?;
            let Some(texture) = texture else { continue };
            textures += 1;
            // A texture on another device would need a copy to reach the pipeline.
            if texture.GetDevice()? != *device {
                foreign += 1;
            }
            if textures == 1 {
                let mut desc = D3D11_TEXTURE2D_DESC::default();
                texture.GetDesc(&mut desc);
                format = format!("{:?} {}x{}", desc.Format, desc.Width, desc.Height);
            }
        }
        let wall = started.map_or(0.0, |s| s.elapsed().as_secs_f64());
        // Sample times are in 100 ns units; n frames span n - 1 intervals.
        let span = (last - first.unwrap_or(0)) as f64 / 1e7;
        let rate = |secs: f64| {
            if secs > 0.0 {
                (frames - 1) as f64 / secs
            } else {
                0.0
            }
        };
        Ok(format!(
            "{frames} frames, {textures} as D3D11 textures ({foreign} on another device), \
             {format}, {:.2} fps by sample time, {:.2} fps by wall clock",
            rate(span),
            rate(wall)
        ))
    }
}

unsafe fn is_p010(ty: &IMFMediaType) -> bool {
    unsafe { ty.GetGUID(&MF_MT_SUBTYPE) }.is_ok_and(|s| s == MFVideoFormat_P010)
}

/// Format, size, frame rate and transfer function of a media type.
fn describe(ty: &IMFMediaType) -> String {
    unsafe {
        let subtype = ty.GetGUID(&MF_MT_SUBTYPE).map(fourcc).unwrap_or_default();
        let (w, h) = split(ty.GetUINT64(&MF_MT_FRAME_SIZE).unwrap_or(0));
        let (num, den) = split(ty.GetUINT64(&MF_MT_FRAME_RATE).unwrap_or(0));
        let fps = if den == 0 {
            0.0
        } else {
            num as f64 / den as f64
        };
        // MFVideoTransFunc: 15 is PQ (SMPTE 2084); absent means the device does not say.
        let transfer = ty
            .GetUINT32(&MF_MT_TRANSFER_FUNCTION)
            .map_or("unspecified".into(), |t| t.to_string());
        format!("{subtype} {w}x{h} @ {fps:.2} fps, transfer {transfer}")
    }
}

/// Media Foundation packs two `u32`s (size, ratio) into one `u64`, high word first.
fn split(v: u64) -> (u32, u32) {
    ((v >> 32) as u32, v as u32)
}

unsafe fn string(device: &IMFActivate, key: &GUID) -> Result<String> {
    unsafe {
        let mut value = PWSTR::null();
        let mut len = 0;
        device.GetAllocatedString(key, &mut value, &mut len)?;
        let s = value.to_string().unwrap_or_default();
        CoTaskMemFree(Some(value.0 as _));
        Ok(s)
    }
}

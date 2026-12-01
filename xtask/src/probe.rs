//! `xtask probe`: the capture devices Media Foundation sees and the media types each reports
//! (spike 1). Writes `probe.txt` next to the executable for the maintainer to send back.

use std::fmt::Write as _;
use std::path::Path;

use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::core::{GUID, PWSTR, Result};

use crate::runner_probe::fourcc;

pub fn run(report: &Path) -> std::result::Result<(), String> {
    let mut out = String::new();
    let result = unsafe { list(&mut out) };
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

/// One line per native video type: format, size, frame rate and transfer function.
unsafe fn media_types(device: &IMFActivate, out: &mut String) -> Result<()> {
    unsafe {
        let source: IMFMediaSource = device.ActivateObject()?;
        let reader = MFCreateSourceReaderFromMediaSource(&source, None)?;
        let stream = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
        let mut index = 0;
        while let Ok(ty) = reader.GetNativeMediaType(stream, index) {
            index += 1;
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
            let _ = writeln!(
                out,
                "  {subtype} {w}x{h} @ {fps:.2} fps, transfer {transfer}"
            );
        }
        if index == 0 {
            let _ = writeln!(out, "  no video media type");
        }
        source.Shutdown()?;
        device.ShutdownObject()?;
        Ok(())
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

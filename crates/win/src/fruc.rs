//! Frame generation: whether NVIDIA FRUC can run here, loading `NvFRUC.dll`, and the
//! interpolator interface the pipeline uses, with a stand-in for tests.

use windows::Win32::Foundation::{FreeLibrary, HMODULE};
use windows::Win32::Graphics::Direct3D11::ID3D11Device;
use windows::Win32::Graphics::Dxgi::{IDXGIAdapter, IDXGIDevice};
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_APPLICATION_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32,
    LoadLibraryExW,
};
use windows::core::{Interface, PCSTR, Result, w};

use crate::d3d::Planes;

/// Generates frames between two source frames.
pub trait Interpolator {
    /// Writes the frame at `t` (between 0 and 1) from `previous` to `next` into `out`. Returns
    /// whether the library repeated a source frame instead of generating one.
    fn interpolate(
        &mut self,
        previous: &Planes,
        next: &Planes,
        t: f64,
        out: &Planes,
    ) -> Result<bool>;
}

/// Shows the earlier source frame in place of a generated one: tests the pipeline's
/// scheduling without a GPU.
pub struct StandIn {
    pub context: windows::Win32::Graphics::Direct3D11::ID3D11DeviceContext,
}

impl Interpolator for StandIn {
    fn interpolate(&mut self, previous: &Planes, _: &Planes, _: f64, out: &Planes) -> Result<bool> {
        unsafe { self.context.CopyResource(&out.texture, &previous.texture) };
        Ok(false)
    }
}

pub const LIBRARY: &str = "NvFRUC.dll";
/// The library's five entry points.
pub const FUNCTIONS: [&str; 5] = [
    "NvOFFRUCCreate",
    "NvOFFRUCRegisterResource",
    "NvOFFRUCUnregisterResource",
    "NvOFFRUCProcess",
    "NvOFFRUCDestroy",
];
/// Oldest driver FRUC runs on, as NVIDIA numbers it.
const MIN_DRIVER: f64 = 511.65;
const NVIDIA: u32 = 0x10de;

/// `NvFRUC.dll`, loaded from next to the executable or System32 only, never from the current
/// directory or `PATH`, and its entry points.
pub struct Library {
    module: HMODULE,
    pub functions: [usize; 5],
}

impl Library {
    pub fn load() -> std::result::Result<Self, String> {
        let flags = LOAD_LIBRARY_SEARCH_APPLICATION_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32;
        let module = unsafe { LoadLibraryExW(w!("NvFRUC.dll"), None, flags) }.map_err(|_| {
            format!(
                "{LIBRARY} was not found. Copy it from the NVIDIA Optical Flow SDK next to \
                 horus.exe (see the README)."
            )
        })?;
        let mut functions = [0; 5];
        for (address, name) in functions.iter_mut().zip(FUNCTIONS) {
            let name = format!("{name}\0");
            match unsafe { GetProcAddress(module, PCSTR(name.as_ptr())) } {
                Some(f) => *address = f as usize,
                None => {
                    unsafe {
                        let _ = FreeLibrary(module);
                    }
                    return Err(format!(
                        "{LIBRARY} does not export {}: use the one from Optical Flow SDK 4.0 or \
                         newer.",
                        name.trim_end_matches('\0')
                    ));
                }
            }
        }
        Ok(Self { module, functions })
    }
}

impl Drop for Library {
    fn drop(&mut self) {
        unsafe {
            let _ = FreeLibrary(self.module);
        }
    }
}

/// Why frame generation cannot run on `device`'s GPU, or `None` if it can.
pub fn unavailable(device: &ID3D11Device) -> Option<String> {
    let adapter = unsafe { device.cast::<IDXGIDevice>().and_then(|d| d.GetAdapter()) }.ok()?;
    let desc = unsafe { adapter.GetDesc() }.ok()?;
    if desc.VendorId != NVIDIA {
        return Some("Frame generation needs an NVIDIA RTX 20 series or newer GPU.".into());
    }
    if let Some(version) = driver(&adapter).filter(|&v| v < MIN_DRIVER) {
        return Some(format!(
            "Frame generation needs NVIDIA driver {MIN_DRIVER} or newer; this PC has {version:.2}."
        ));
    }
    if let Err(reason) = Library::load() {
        return Some(reason);
    }
    // A GPU older than Turing passes these checks; FRUC refuses it when created.
    Some("Frame generation is not built into this version yet.".into())
}

/// The NVIDIA driver version (511.65) from the Windows driver version (31.0.15.1165): the
/// last digit of the third part and the fourth part.
fn driver(adapter: &IDXGIAdapter) -> Option<f64> {
    let umd = unsafe { adapter.CheckInterfaceSupport(&IDXGIDevice::IID) }.ok()?;
    Some(nvidia_version(umd as u64))
}

fn nvidia_version(umd: u64) -> f64 {
    let third = (umd >> 16) & 0xffff;
    let fourth = umd & 0xffff;
    ((third % 10) * 10000 + fourth) as f64 / 100.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::d3d;

    #[test]
    fn driver_version_in_nvidia_numbering() {
        let umd = |a: u64, b: u64, c: u64, d: u64| a << 48 | b << 32 | c << 16 | d;
        assert_eq!(nvidia_version(umd(31, 0, 15, 1165)), 511.65);
        assert_eq!(nvidia_version(umd(32, 0, 15, 6094)), 560.94);
    }

    #[test]
    fn warp_reports_frame_generation_unavailable() {
        let (device, _) = d3d::device(true).unwrap();
        let reason = unavailable(&device).unwrap();
        assert!(reason.contains("NVIDIA"), "{reason}");
    }

    #[test]
    fn a_missing_library_is_explained() {
        // Runners and the test kit never have it.
        let reason = Library::load().err().unwrap();
        assert!(reason.starts_with("NvFRUC.dll was not found"), "{reason}");
        assert!(reason.contains("README"), "{reason}");
    }
}

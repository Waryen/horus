//! `xtask runner-probe`: what a hosted Windows runner can do for the pipeline tests (task 1.8).
//! Every check reports and carries on; the command fails only if it cannot write its report.

use std::fmt::Write as _;
use std::path::Path;

use windows::Win32::Foundation::{HMODULE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_WARP, D3D_FEATURE_LEVEL};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{Interface, PCWSTR, Result, w};

pub fn run(fixtures: &Path, report: &Path) -> std::result::Result<(), String> {
    let mut out = String::new();
    let mut line = |s: String| {
        println!("{s}");
        let _ = writeln!(out, "{s}");
    };

    match warp_device() {
        Err(e) => line(format!("warp device: FAIL {e}")),
        Ok((device, context, video, level)) => {
            line(format!(
                "warp device: ok, feature level {:#x}, video support flag {}",
                level.0,
                if video { "accepted" } else { "rejected" }
            ));
            line(match render_readback(&device, &context) {
                Ok(px) => format!("offscreen read-back: ok, cleared pixel {px:02x?}"),
                Err(e) => format!("offscreen read-back: FAIL {e}"),
            });
            for (name, format) in [("NV12", DXGI_FORMAT_NV12), ("P010", DXGI_FORMAT_P010)] {
                line(format!(
                    "{name} texture: {}",
                    texture_support(&device, format)
                ));
            }
            line(match window_swapchain(&device) {
                Ok(()) => "window + flip swapchain: ok, presented".into(),
                Err(e) => format!("window + flip swapchain: FAIL {e}"),
            });
            if let Err(e) = unsafe { MFStartup(MF_VERSION, MFSTARTUP_FULL) } {
                line(format!("media foundation: FAIL {e}"));
            } else {
                for (clip, subtype) in [
                    ("30in60_1080p.mp4", MFVideoFormat_NV12),
                    ("hdr10_4k60.mp4", MFVideoFormat_P010),
                ] {
                    for advanced in [false, true] {
                        let r = decode(&device, &context, &fixtures.join(clip), subtype, advanced);
                        line(format!(
                            "decode {clip} (advanced processing {}): {}",
                            if advanced { "on" } else { "off" },
                            r.unwrap_or_else(|e| format!("FAIL {e}"))
                        ));
                    }
                }
            }
        }
    }

    std::fs::write(report, out).map_err(|e| format!("{}: {e}", report.display()))
}

fn warp_device() -> Result<(ID3D11Device, ID3D11DeviceContext, bool, D3D_FEATURE_LEVEL)> {
    let base = D3D11_CREATE_DEVICE_BGRA_SUPPORT;
    for (flags, video) in [
        (base | D3D11_CREATE_DEVICE_VIDEO_SUPPORT, true),
        (base, false),
    ] {
        let mut device = None;
        let mut context = None;
        let mut level = D3D_FEATURE_LEVEL::default();
        let created = unsafe {
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_WARP,
                HMODULE::default(),
                flags,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                Some(&mut level),
                Some(&mut context),
            )
        };
        match created {
            Ok(()) => return Ok((device.unwrap(), context.unwrap(), video, level)),
            Err(e) if !video => return Err(e),
            Err(_) => {}
        }
    }
    unreachable!()
}

/// Clears a render target to a known color and reads it back through a staging texture.
fn render_readback(device: &ID3D11Device, context: &ID3D11DeviceContext) -> Result<[u8; 4]> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: 64,
        Height: 64,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
        ..Default::default()
    };
    unsafe {
        let mut target = None;
        device.CreateTexture2D(&desc, None, Some(&mut target))?;
        let target = target.unwrap();
        let mut rtv = None;
        device.CreateRenderTargetView(&target, None, Some(&mut rtv))?;
        // Blue, green, red, alpha in memory order for BGRA.
        context.ClearRenderTargetView(&rtv.unwrap(), &[1.0, 0.5, 0.0, 1.0]);
        let px = read_back(device, context, &target, 0)?;
        Ok([px[0], px[1], px[2], px[3]])
    }
}

/// What a raw-frame fallback needs: upload into the format and sample it in a shader.
fn texture_support(device: &ID3D11Device, format: DXGI_FORMAT) -> String {
    let support = unsafe { device.CheckFormatSupport(format) }.unwrap_or(0) as i32;
    let has = |f: D3D11_FORMAT_SUPPORT| support & f.0 != 0;
    let desc = D3D11_TEXTURE2D_DESC {
        Width: 64,
        Height: 64,
        MipLevels: 1,
        ArraySize: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
        ..Default::default()
    };
    let created = unsafe { device.CreateTexture2D(&desc, None, None) };
    format!(
        "texture2d {}, shader sample {}, create {}",
        has(D3D11_FORMAT_SUPPORT_TEXTURE2D),
        has(D3D11_FORMAT_SUPPORT_SHADER_SAMPLE),
        if created.is_ok() { "ok" } else { "FAIL" }
    )
}

/// Copies one subresource to a staging texture and returns its first row's bytes.
fn read_back(
    device: &ID3D11Device,
    context: &ID3D11DeviceContext,
    texture: &ID3D11Texture2D,
    subresource: u32,
) -> Result<Vec<u8>> {
    unsafe {
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        texture.GetDesc(&mut desc);
        let staging_desc = D3D11_TEXTURE2D_DESC {
            MipLevels: 1,
            ArraySize: 1,
            Usage: D3D11_USAGE_STAGING,
            BindFlags: 0,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            MiscFlags: 0,
            ..desc
        };
        let mut staging = None;
        device.CreateTexture2D(&staging_desc, None, Some(&mut staging))?;
        let staging = staging.unwrap();
        context.CopySubresourceRegion(&staging, 0, 0, 0, 0, texture, subresource, None);
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
        let row = std::slice::from_raw_parts(mapped.pData as *const u8, mapped.RowPitch as usize);
        let row = row.to_vec();
        context.Unmap(&staging, 0);
        Ok(row)
    }
}

/// Decodes up to 30 frames through the source reader on a DXGI device manager and reports
/// whether they arrive as D3D11 textures, their format, and the brightest luma in a middle row.
fn decode(
    device: &ID3D11Device,
    context: &ID3D11DeviceContext,
    file: &Path,
    subtype: windows::core::GUID,
    advanced: bool,
) -> Result<String> {
    unsafe {
        let _ = device
            .cast::<ID3D11Multithread>()?
            .SetMultithreadProtected(true);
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
        if advanced {
            attrs.SetUINT32(&MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, 1)?;
        }
        let url: Vec<u16> = file.to_string_lossy().encode_utf16().chain([0]).collect();
        let reader = MFCreateSourceReaderFromURL(PCWSTR(url.as_ptr()), &attrs)?;

        let stream = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
        let native = reader.GetNativeMediaType(stream, 0)?;
        let codec = native.GetGUID(&MF_MT_SUBTYPE)?;
        let wanted = MFCreateMediaType()?;
        wanted.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        wanted.SetGUID(&MF_MT_SUBTYPE, &subtype)?;
        reader.SetCurrentMediaType(stream, None, &wanted)?;

        let (mut frames, mut textures) = (0, 0);
        let mut format = String::from("none");
        let mut luma = None;
        while frames < 30 {
            let mut flags = 0;
            let mut sample = None;
            reader.ReadSample(stream, 0, None, Some(&mut flags), None, Some(&mut sample))?;
            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                break;
            }
            let Some(sample) = sample else { continue };
            frames += 1;
            let buffer = sample.GetBufferByIndex(0)?;
            let Ok(dxgi) = buffer.cast::<IMFDXGIBuffer>() else {
                continue;
            };
            let mut texture: Option<ID3D11Texture2D> = None;
            dxgi.GetResource(&ID3D11Texture2D::IID, &mut texture as *mut _ as *mut _)?;
            let Some(texture) = texture else { continue };
            textures += 1;
            if luma.is_none() {
                let mut desc = D3D11_TEXTURE2D_DESC::default();
                texture.GetDesc(&mut desc);
                format = format!("{:?} {}x{}", desc.Format, desc.Width, desc.Height);
                let row = read_back(device, context, &texture, dxgi.GetSubresourceIndex()?)?;
                // Row 0 of the luma plane crosses the full-height white bar.
                luma = Some(if desc.Format == DXGI_FORMAT_P010 {
                    row.as_chunks::<2>()
                        .0
                        .iter()
                        .map(|c| u16::from_le_bytes(*c) >> 6)
                        .max()
                } else {
                    row.iter().map(|&b| b as u16).max()
                });
            }
        }
        Ok(format!(
            "codec {}, {frames} frames, {textures} as textures, {format}, max luma {:?}",
            fourcc(codec),
            luma.flatten()
        ))
    }
}

pub fn fourcc(guid: windows::core::GUID) -> String {
    String::from_utf8_lossy(&guid.data1.to_le_bytes()).into_owned()
}

/// Creates a hidden window and presents one frame through a flip-model swapchain.
fn window_swapchain(device: &ID3D11Device) -> Result<()> {
    unsafe extern "system" fn proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        unsafe { DefWindowProcW(h, m, w, l) }
    }
    unsafe {
        let instance = GetModuleHandleW(None)?;
        let class = w!("horus-probe");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(proc),
            hInstance: instance.into(),
            lpszClassName: class,
            ..Default::default()
        };
        RegisterClassW(&wc);
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            class,
            w!("probe"),
            WS_OVERLAPPEDWINDOW,
            0,
            0,
            320,
            180,
            None,
            None,
            Some(instance.into()),
            None,
        )?;
        // The factory that owns the device's (WARP) adapter.
        let factory: IDXGIFactory2 = device.cast::<IDXGIDevice>()?.GetAdapter()?.GetParent()?;
        let desc = DXGI_SWAP_CHAIN_DESC1 {
            Width: 320,
            Height: 180,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 2,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
            ..Default::default()
        };
        let swapchain = factory.CreateSwapChainForHwnd(device, hwnd, &desc, None, None)?;
        swapchain.Present(1, DXGI_PRESENT(0)).ok()?;
        DestroyWindow(hwnd)?;
        Ok(())
    }
}

//! Direct3D 11 device, shader compilation and read-back.

use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP, ID3DBlob,
};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_SAMPLE_DESC};
use windows::core::{Error, Interface, PCSTR, Result};

/// The default GPU, or WARP (the software rasterizer) for tests on runners without one.
pub fn device(warp: bool) -> Result<(ID3D11Device, ID3D11DeviceContext)> {
    let driver = if warp {
        D3D_DRIVER_TYPE_WARP
    } else {
        D3D_DRIVER_TYPE_HARDWARE
    };
    let (mut device, mut context) = (None, None);
    unsafe {
        D3D11CreateDevice(
            None,
            driver,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut context),
        )?;
        let device: ID3D11Device = device.unwrap();
        // Media Foundation uses the device from its own threads.
        let _ = device
            .cast::<ID3D11Multithread>()?
            .SetMultithreadProtected(true);
        Ok((device, context.unwrap()))
    }
}

/// Compiles HLSL at run time with the system's `d3dcompiler_47.dll`.
pub fn compile(source: &str, entry: &str, target: &str) -> Result<Vec<u8>> {
    let entry = format!("{entry}\0");
    let target = format!("{target}\0");
    let (mut code, mut errors): (Option<ID3DBlob>, Option<ID3DBlob>) = (None, None);
    let result = unsafe {
        D3DCompile(
            source.as_ptr().cast(),
            source.len(),
            PCSTR::null(),
            None,
            None,
            PCSTR(entry.as_ptr()),
            PCSTR(target.as_ptr()),
            0,
            0,
            &mut code,
            Some(&mut errors),
        )
    };
    let bytes = |blob: &ID3DBlob| unsafe {
        std::slice::from_raw_parts(blob.GetBufferPointer() as *const u8, blob.GetBufferSize())
            .to_vec()
    };
    match result {
        Ok(()) => Ok(bytes(&code.unwrap())),
        Err(e) => {
            let log = errors.map(|b| String::from_utf8_lossy(&bytes(&b)).into_owned());
            Err(Error::new(e.code(), log.unwrap_or_default()))
        }
    }
}

/// A 2D texture of `format` the pipeline can copy into, sample and render to.
pub fn texture(
    device: &ID3D11Device,
    format: DXGI_FORMAT,
    width: u32,
    height: u32,
    bind: D3D11_BIND_FLAG,
) -> Result<ID3D11Texture2D> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: width,
        Height: height,
        MipLevels: 1,
        ArraySize: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: bind.0 as u32,
        ..Default::default()
    };
    let mut texture = None;
    unsafe { device.CreateTexture2D(&desc, None, Some(&mut texture))? };
    Ok(texture.unwrap())
}

/// Copies a resource to the CPU: `(bytes, row pitch)` of subresource 0. For tests and checks,
/// never on the hot path.
pub fn read_back(
    device: &ID3D11Device,
    context: &ID3D11DeviceContext,
    texture: &ID3D11Texture2D,
) -> Result<(Vec<u8>, usize)> {
    unsafe {
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        texture.GetDesc(&mut desc);
        let staging_desc = D3D11_TEXTURE2D_DESC {
            Usage: D3D11_USAGE_STAGING,
            BindFlags: 0,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            MiscFlags: 0,
            ..desc
        };
        let mut staging = None;
        device.CreateTexture2D(&staging_desc, None, Some(&mut staging))?;
        let staging = staging.unwrap();
        context.CopyResource(&staging, texture);
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
        let pitch = mapped.RowPitch as usize;
        // NV12 and P010 keep the chroma plane after the luma rows: half as many rows again.
        let planar = matches!(
            desc.Format,
            windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_NV12
                | windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_P010
        );
        let rows = desc.Height as usize * if planar { 3 } else { 2 } / 2;
        let bytes = std::slice::from_raw_parts(mapped.pData as *const u8, pitch * rows).to_vec();
        context.Unmap(&staging, 0);
        Ok((bytes, pitch))
    }
}

/// A frame the pipeline owns: decoder textures are reused and cannot be sampled, so each frame
/// is copied (on the GPU) into one of these, cropped to the frame size.
pub struct Planes {
    pub texture: ID3D11Texture2D,
    /// Luma as R8 (NV12) or R16 (P010), chroma as RG.
    pub luma: ID3D11ShaderResourceView,
    pub chroma: ID3D11ShaderResourceView,
    pub width: u32,
    pub height: u32,
}

impl Planes {
    pub fn new(device: &ID3D11Device, width: u32, height: u32, p010: bool) -> Result<Self> {
        use windows::Win32::Graphics::Dxgi::Common::*;
        let (format, luma, chroma) = if p010 {
            (
                DXGI_FORMAT_P010,
                DXGI_FORMAT_R16_UNORM,
                DXGI_FORMAT_R16G16_UNORM,
            )
        } else {
            (
                DXGI_FORMAT_NV12,
                DXGI_FORMAT_R8_UNORM,
                DXGI_FORMAT_R8G8_UNORM,
            )
        };
        let texture = texture(device, format, width, height, D3D11_BIND_SHADER_RESOURCE)?;
        Ok(Self {
            luma: view(device, &texture, luma)?,
            chroma: view(device, &texture, chroma)?,
            texture,
            width,
            height,
        })
    }

    /// Copies the frame size from a decoder texture slice (which may be padded).
    pub fn copy(&self, context: &ID3D11DeviceContext, source: &ID3D11Texture2D, subresource: u32) {
        let region = D3D11_BOX {
            right: self.width,
            bottom: self.height,
            back: 1,
            ..Default::default()
        };
        unsafe {
            context.CopySubresourceRegion(
                &self.texture,
                0,
                0,
                0,
                0,
                source,
                subresource,
                Some(&region),
            )
        };
    }
}

/// A shader view of one plane of a planar texture, or of a whole plain texture.
pub fn view(
    device: &ID3D11Device,
    texture: &ID3D11Texture2D,
    format: DXGI_FORMAT,
) -> Result<ID3D11ShaderResourceView> {
    let desc = D3D11_SHADER_RESOURCE_VIEW_DESC {
        Format: format,
        ViewDimension: windows::Win32::Graphics::Direct3D::D3D11_SRV_DIMENSION_TEXTURE2D,
        Anonymous: D3D11_SHADER_RESOURCE_VIEW_DESC_0 {
            Texture2D: D3D11_TEX2D_SRV {
                MostDetailedMip: 0,
                MipLevels: 1,
            },
        },
    };
    let mut view = None;
    unsafe { device.CreateShaderResourceView(texture, Some(&desc), Some(&mut view))? };
    Ok(view.unwrap())
}

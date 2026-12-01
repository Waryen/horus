//! The difference between consecutive frames that cadence detection reads: the mean absolute
//! luma difference (0..=1) over every 4th pixel each way, computed in a compute shader and
//! read back as one value.

use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R32_UINT;
use windows::core::Result;

use crate::d3d;

const SHADER: &str = r"
Texture2D<float> a : register(t0);
Texture2D<float> b : register(t1);
RWBuffer<uint> sum : register(u0);
cbuffer Size : register(b0) { uint2 size; };
groupshared uint partial;

[numthreads(16, 16, 1)]
void main(uint3 id : SV_DispatchThreadID, uint index : SV_GroupIndex) {
    if (index == 0) partial = 0;
    GroupMemoryBarrierWithGroupSync();
    uint2 p = id.xy * STEP;
    if (all(p < size)) InterlockedAdd(partial, (uint)round(abs(a[p] - b[p]) * SCALE));
    GroupMemoryBarrierWithGroupSync();
    if (index == 0) InterlockedAdd(sum[0], partial);
}
";
/// Every `STEP`th pixel in each direction is compared.
const STEP: u32 = 4;
/// A difference is counted in steps of 1/`SCALE`: 10-bit precision. 4K stays below `u32::MAX`.
const SCALE: f64 = 1023.0;

pub struct Metric {
    context: ID3D11DeviceContext,
    shader: ID3D11ComputeShader,
    size: ID3D11Buffer,
    sum: ID3D11Buffer,
    sum_view: ID3D11UnorderedAccessView,
    staging: ID3D11Buffer,
}

impl Metric {
    pub fn new(device: &ID3D11Device, context: &ID3D11DeviceContext) -> Result<Self> {
        let source = format!("#define STEP {STEP}\n#define SCALE {SCALE:.1}\n{SHADER}");
        let code = d3d::compile(&source, "main", "cs_5_0")?;
        let buffer = |bind: D3D11_BIND_FLAG, usage, cpu: D3D11_CPU_ACCESS_FLAG| {
            let desc = D3D11_BUFFER_DESC {
                ByteWidth: 16,
                Usage: usage,
                BindFlags: bind.0 as u32,
                CPUAccessFlags: cpu.0 as u32,
                ..Default::default()
            };
            let mut buffer = None;
            unsafe { device.CreateBuffer(&desc, None, Some(&mut buffer))? };
            Result::Ok(buffer.unwrap())
        };
        let none = D3D11_CPU_ACCESS_FLAG(0);
        let sum = buffer(D3D11_BIND_UNORDERED_ACCESS, D3D11_USAGE_DEFAULT, none)?;
        let view_desc = D3D11_UNORDERED_ACCESS_VIEW_DESC {
            Format: DXGI_FORMAT_R32_UINT,
            ViewDimension: D3D11_UAV_DIMENSION_BUFFER,
            Anonymous: D3D11_UNORDERED_ACCESS_VIEW_DESC_0 {
                Buffer: D3D11_BUFFER_UAV {
                    FirstElement: 0,
                    NumElements: 1,
                    Flags: 0,
                },
            },
        };
        let (mut shader, mut sum_view) = (None, None);
        unsafe {
            device.CreateComputeShader(&code, None, Some(&mut shader))?;
            device.CreateUnorderedAccessView(&sum, Some(&view_desc), Some(&mut sum_view))?;
        }
        Ok(Self {
            context: context.clone(),
            shader: shader.unwrap(),
            size: buffer(D3D11_BIND_CONSTANT_BUFFER, D3D11_USAGE_DEFAULT, none)?,
            staging: buffer(
                D3D11_BIND_FLAG(0),
                D3D11_USAGE_STAGING,
                D3D11_CPU_ACCESS_READ,
            )?,
            sum,
            sum_view: sum_view.unwrap(),
        })
    }

    /// Mean absolute difference of the luma of two frames of the same size.
    // ponytail: reading back right away stalls on the GPU; read the previous frame's value
    // instead if this shows up in the frame time.
    pub fn difference(&self, a: &d3d::Planes, b: &d3d::Planes) -> Result<f32> {
        let (w, h) = (a.width, a.height);
        let cells = |n: u32| n.div_ceil(STEP);
        let c = &self.context;
        unsafe {
            c.UpdateSubresource(&self.size, 0, None, [w, h, 0, 0].as_ptr().cast(), 0, 0);
            c.ClearUnorderedAccessViewUint(&self.sum_view, &[0; 4]);
            c.CSSetShader(&self.shader, None);
            c.CSSetShaderResources(0, Some(&[Some(a.luma.clone()), Some(b.luma.clone())]));
            c.CSSetUnorderedAccessViews(0, 1, Some(&Some(self.sum_view.clone())), None);
            c.CSSetConstantBuffers(0, Some(&[Some(self.size.clone())]));
            c.Dispatch(cells(w).div_ceil(16), cells(h).div_ceil(16), 1);
            c.CSSetShaderResources(0, Some(&[None, None]));
            c.CSSetUnorderedAccessViews(0, 1, Some(&None), None);
            c.CopyResource(&self.staging, &self.sum);
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            c.Map(&self.staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
            let sum = *(mapped.pData as *const u32);
            c.Unmap(&self.staging, 0);
            let samples = f64::from(cells(w)) * f64::from(cells(h));
            Ok((f64::from(sum) / (samples * SCALE)) as f32)
        }
    }
}

#[cfg(test)]
mod tests {
    use horus_core::cadence::{Cadence, DEFAULT_REPEAT_THRESHOLD};

    use super::*;
    use crate::capture::{FrameSource, Reader};
    use crate::fixture;

    /// The pipeline's detection path on a clip, on WARP.
    fn detect(clip: &str) -> Option<u32> {
        let (device, context) = d3d::device(true).unwrap();
        let mut reader = Reader::file(&device, &fixture(clip)).unwrap();
        let f = reader.format();
        let planes = [0, 1].map(|_| d3d::Planes::new(&device, f.width, f.height, f.p010).unwrap());
        let metric = Metric::new(&device, &context).unwrap();
        let mut cadence = Cadence::new(f.fps, DEFAULT_REPEAT_THRESHOLD);
        let mut n = 0;
        while let Some(frame) = reader.next().unwrap() {
            let (now, before) = (&planes[n % 2], &planes[(n + 1) % 2]);
            now.copy(&context, &frame.texture, frame.subresource);
            if n > 0 {
                cadence.push(metric.difference(now, before).unwrap());
            }
            n += 1;
        }
        cadence.detected()
    }

    #[test]
    fn detects_30_in_60_and_true_60() {
        assert_eq!(detect("30in60_1080p.mp4"), Some(30));
        assert_eq!(detect("60_1080p.mp4"), Some(60));
    }

    #[test]
    fn identical_frames_differ_by_nothing_and_inverted_by_everything() {
        let (device, context) = d3d::device(true).unwrap();
        let metric = Metric::new(&device, &context).unwrap();
        // 64x36 NV12: luma rows, then interleaved chroma rows.
        let frame = |luma: u8| {
            let mut bytes = vec![luma; 64 * 36];
            bytes.extend(vec![128u8; 64 * 18]);
            let planes = d3d::Planes::new(&device, 64, 36, false).unwrap();
            unsafe {
                context.UpdateSubresource(&planes.texture, 0, None, bytes.as_ptr().cast(), 64, 0)
            };
            planes
        };
        let (black, white) = (frame(0), frame(255));
        assert_eq!(metric.difference(&black, &black).unwrap(), 0.0);
        assert!((metric.difference(&black, &white).unwrap() - 1.0).abs() < 1e-3);
    }
}

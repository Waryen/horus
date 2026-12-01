//! The video window: a plain Win32 window with a flip-model swapchain, and the renderer that
//! draws a frame into any render target, scaled with black bars.

use std::cell::RefCell;

use horus_core::window::{Key, Placement, Rect, letterbox};
use windows::Win32::Devices::Display::*;
use windows::Win32::Foundation::{ERROR_SUCCESS, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{VK_ESCAPE, VK_F11};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{Interface, Result, w};

use crate::d3d::{self, Planes};

const SHADER: &str = r"
Texture2D<float> luma : register(t0);
Texture2D<float2> chroma : register(t1);
SamplerState linear_clamp : register(s0);
struct V { float4 pos : SV_Position; float2 uv : TEXCOORD; };

// One triangle covering the viewport.
V vs(uint id : SV_VertexID) {
    V v;
    v.uv = float2((id << 1) & 2, id & 2);
    v.pos = float4(v.uv * float2(2, -2) + float2(-1, 1), 0, 1);
    return v;
}

// BT.709, limited range: what consoles send in SDR.
float4 ps(V v) : SV_Target {
    float y = (luma.Sample(linear_clamp, v.uv) - 16.0 / 255) * (255.0 / 219);
    float2 c = (chroma.Sample(linear_clamp, v.uv) - 128.0 / 255) * (255.0 / 224);
    float3 rgb = float3(y + 1.5748 * c.y, y - 0.1873 * c.x - 0.4681 * c.y, y + 1.8556 * c.x);
    return float4(saturate(rgb), 1);
}
";

/// Draws a frame into a render target.
pub struct Renderer {
    context: ID3D11DeviceContext,
    vs: ID3D11VertexShader,
    ps: ID3D11PixelShader,
    sampler: ID3D11SamplerState,
}

impl Renderer {
    pub fn new(device: &ID3D11Device, context: &ID3D11DeviceContext) -> Result<Self> {
        let vs = d3d::compile(SHADER, "vs", "vs_5_0")?;
        let ps = d3d::compile(SHADER, "ps", "ps_5_0")?;
        let desc = D3D11_SAMPLER_DESC {
            Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR,
            AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
            AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
            AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
            MaxLOD: f32::MAX,
            ..Default::default()
        };
        let (mut v, mut p, mut sampler) = (None, None, None);
        unsafe {
            device.CreateVertexShader(&vs, None, Some(&mut v))?;
            device.CreatePixelShader(&ps, None, Some(&mut p))?;
            device.CreateSamplerState(&desc, Some(&mut sampler))?;
        }
        Ok(Self {
            context: context.clone(),
            vs: v.unwrap(),
            ps: p.unwrap(),
            sampler: sampler.unwrap(),
        })
    }

    /// Clears `target` (of `size`) to black and draws `frame` in the largest centered
    /// rectangle with the frame's aspect ratio.
    pub fn draw(&self, target: &ID3D11RenderTargetView, size: (u32, u32), frame: &Planes) {
        let fit = letterbox((frame.width, frame.height), size);
        let viewport = D3D11_VIEWPORT {
            TopLeftX: fit.x as f32,
            TopLeftY: fit.y as f32,
            Width: fit.width as f32,
            Height: fit.height as f32,
            MinDepth: 0.0,
            MaxDepth: 1.0,
        };
        let c = &self.context;
        unsafe {
            c.ClearRenderTargetView(target, &[0.0, 0.0, 0.0, 1.0]);
            c.OMSetRenderTargets(Some(&[Some(target.clone())]), None);
            c.RSSetViewports(Some(&[viewport]));
            c.IASetPrimitiveTopology(
                windows::Win32::Graphics::Direct3D::D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST,
            );
            c.IASetInputLayout(None);
            c.VSSetShader(&self.vs, None);
            c.PSSetShader(&self.ps, None);
            c.PSSetSamplers(0, Some(&[Some(self.sampler.clone())]));
            c.PSSetShaderResources(
                0,
                Some(&[Some(frame.luma.clone()), Some(frame.chroma.clone())]),
            );
            c.Draw(3, 0);
            c.PSSetShaderResources(0, Some(&[None, None]));
            c.OMSetRenderTargets(None, None);
        }
    }
}

/// What happened to the video window since the last [`VideoWindow::events`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum WindowEvent {
    Key(Key),
    /// The user closed it. The window stays until dropped.
    Closed,
    Resized(u32, u32),
    /// It moved, maybe to another monitor: check the refresh rate.
    Moved,
}

thread_local! {
    /// Window messages arrive on the thread that owns the window, through `proc`.
    static EVENTS: RefCell<Vec<WindowEvent>> = const { RefCell::new(Vec::new()) };
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let event = match msg {
        WM_CLOSE => Some(WindowEvent::Closed),
        WM_SIZE => Some(WindowEvent::Resized(
            (l.0 & 0xffff) as u32,
            ((l.0 >> 16) & 0xffff) as u32,
        )),
        WM_MOVE | WM_DISPLAYCHANGE => Some(WindowEvent::Moved),
        WM_KEYDOWN => Some(WindowEvent::Key(match w.0 as u16 {
            k if k == VK_F11.0 => Key::F11,
            k if k == VK_ESCAPE.0 => Key::Escape,
            _ => Key::Other,
        })),
        _ => None,
    };
    if let Some(event) = event {
        EVENTS.with_borrow_mut(|events| events.push(event));
    }
    match msg {
        // Closing is the pipeline's call: it stops and drops the window.
        WM_CLOSE => LRESULT(0),
        _ => unsafe { DefWindowProcW(hwnd, msg, w, l) },
    }
}

pub struct VideoWindow {
    hwnd: HWND,
    swapchain: IDXGISwapChain1,
    target: Option<ID3D11RenderTargetView>,
    device: ID3D11Device,
    size: (u32, u32),
    placement: Placement,
}

const WINDOWED: WINDOW_STYLE = WS_OVERLAPPEDWINDOW;

impl VideoWindow {
    /// Opens a window with a client area of `width` x `height`.
    pub fn new(device: &ID3D11Device, width: u32, height: u32) -> Result<Self> {
        unsafe {
            let instance = GetModuleHandleW(None)?;
            let class = w!("horus-video");
            let wc = WNDCLASSW {
                lpfnWndProc: Some(proc),
                hInstance: instance.into(),
                lpszClassName: class,
                hCursor: LoadCursorW(None, IDC_ARROW)?,
                ..Default::default()
            };
            // Fails harmlessly when the class exists from an earlier window.
            RegisterClassW(&wc);
            let mut frame = RECT {
                right: width as i32,
                bottom: height as i32,
                ..Default::default()
            };
            AdjustWindowRect(&mut frame, WINDOWED, false)?;
            let hwnd = CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                class,
                w!("Horus"),
                WINDOWED | WS_VISIBLE,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                frame.right - frame.left,
                frame.bottom - frame.top,
                None,
                None,
                Some(instance.into()),
                None,
            )?;
            let factory: IDXGIFactory2 = device.cast::<IDXGIDevice>()?.GetAdapter()?.GetParent()?;
            let desc = DXGI_SWAP_CHAIN_DESC1 {
                Width: width,
                Height: height,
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
            // Alt+Enter would switch to exclusive fullscreen, which this app does not use.
            factory.MakeWindowAssociation(hwnd, DXGI_MWA_NO_ALT_ENTER)?;
            let mut window = Self {
                hwnd,
                swapchain,
                target: None,
                device: device.clone(),
                size: (width, height),
                placement: Placement::default(),
            };
            window.target = Some(window.back_buffer()?);
            Ok(window)
        }
    }

    fn back_buffer(&self) -> Result<ID3D11RenderTargetView> {
        unsafe {
            let buffer: ID3D11Texture2D = self.swapchain.GetBuffer(0)?;
            let mut view = None;
            self.device
                .CreateRenderTargetView(&buffer, None, Some(&mut view))?;
            Ok(view.unwrap())
        }
    }

    /// Handles pending window messages and returns what happened. Resizes the swapchain.
    pub fn events(&mut self) -> Result<Vec<WindowEvent>> {
        unsafe {
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        let events = EVENTS.with_borrow_mut(std::mem::take);
        for event in &events {
            if let WindowEvent::Resized(w, h) = *event
                && w > 0
                && h > 0
                && (w, h) != self.size
            {
                self.target = None;
                unsafe {
                    self.swapchain.ResizeBuffers(
                        0,
                        w,
                        h,
                        DXGI_FORMAT_UNKNOWN,
                        DXGI_SWAP_CHAIN_FLAG(0),
                    )?
                };
                self.size = (w, h);
                self.target = Some(self.back_buffer()?);
            }
        }
        Ok(events)
    }

    pub fn size(&self) -> (u32, u32) {
        self.size
    }

    /// Draws `frame` and shows it. Sync interval 0 on a flip-model swapchain: the newest frame
    /// at each refresh wins, nothing queues up.
    pub fn present(&self, renderer: &Renderer, frame: &Planes) -> Result<()> {
        if let Some(target) = &self.target {
            renderer.draw(target, self.size, frame);
        }
        unsafe { self.swapchain.Present(0, DXGI_PRESENT(0)).ok() }
    }

    /// Borderless over the window's current monitor, or back to the windowed placement.
    pub fn set_fullscreen(&mut self, on: bool) -> Result<()> {
        unsafe {
            let (style, rect) = if on {
                let mut current = RECT::default();
                GetWindowRect(self.hwnd, &mut current)?;
                let Some(rect) = self.placement.enter(rect(current), self.monitor().0) else {
                    return Ok(());
                };
                (WS_POPUP | WS_VISIBLE, rect)
            } else {
                let Some(rect) = self.placement.leave() else {
                    return Ok(());
                };
                (WINDOWED | WS_VISIBLE, rect)
            };
            SetWindowLongPtrW(self.hwnd, GWL_STYLE, style.0 as isize);
            SetWindowPos(
                self.hwnd,
                Some(HWND_TOP),
                rect.x,
                rect.y,
                rect.width as i32,
                rect.height as i32,
                SWP_FRAMECHANGED | SWP_SHOWWINDOW,
            )
        }
    }

    /// The rectangle and GDI device name of the monitor showing the window.
    fn monitor(&self) -> (Rect, [u16; 32]) {
        unsafe {
            let monitor = MonitorFromWindow(self.hwnd, MONITOR_DEFAULTTONEAREST);
            let mut info = MONITORINFOEXW::default();
            info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
            let _ = GetMonitorInfoW(monitor, &mut info.monitorInfo);
            (rect(info.monitorInfo.rcMonitor), info.szDevice)
        }
    }

    /// The exact refresh rate of the window's monitor (59.94 Hz, not 59), or 60 if unknown.
    pub fn refresh_hz(&self) -> f64 {
        refresh_hz(&self.monitor().1).unwrap_or(60.0)
    }
}

impl Drop for VideoWindow {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

fn rect(r: RECT) -> Rect {
    Rect {
        x: r.left,
        y: r.top,
        width: (r.right - r.left) as u32,
        height: (r.bottom - r.top) as u32,
    }
}

/// The active display path whose source is the GDI device `name` (`\\.\DISPLAY1`).
fn refresh_hz(name: &[u16; 32]) -> Option<f64> {
    unsafe {
        let (mut paths, mut modes) = (0, 0);
        let flags = QDC_ONLY_ACTIVE_PATHS;
        if GetDisplayConfigBufferSizes(flags, &mut paths, &mut modes) != ERROR_SUCCESS {
            return None;
        }
        let mut path = vec![DISPLAYCONFIG_PATH_INFO::default(); paths as usize];
        let mut mode = vec![DISPLAYCONFIG_MODE_INFO::default(); modes as usize];
        let r = QueryDisplayConfig(
            flags,
            &mut paths,
            path.as_mut_ptr(),
            &mut modes,
            mode.as_mut_ptr(),
            None,
        );
        if r != ERROR_SUCCESS {
            return None;
        }
        path.truncate(paths as usize);
        path.iter().find_map(|p| {
            let mut source = DISPLAYCONFIG_SOURCE_DEVICE_NAME {
                header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                    r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
                    size: size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32,
                    adapterId: p.sourceInfo.adapterId,
                    id: p.sourceInfo.id,
                },
                ..Default::default()
            };
            let rate = p.targetInfo.refreshRate;
            (DisplayConfigGetDeviceInfo(&mut source.header) == 0
                && source.viewGdiDeviceName == *name
                && rate.Denominator != 0)
                .then(|| f64::from(rate.Numerator) / f64::from(rate.Denominator))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capture::{FrameSource, Reader};
    use crate::fixture;

    /// An offscreen BGRA target and its view.
    fn target(device: &ID3D11Device, w: u32, h: u32) -> (ID3D11Texture2D, ID3D11RenderTargetView) {
        let texture = d3d::texture(
            device,
            DXGI_FORMAT_B8G8R8A8_UNORM,
            w,
            h,
            D3D11_BIND_RENDER_TARGET,
        )
        .unwrap();
        let mut view = None;
        unsafe { device.CreateRenderTargetView(&texture, None, Some(&mut view)) }.unwrap();
        (texture, view.unwrap())
    }

    /// Green channel of each pixel in row `y`.
    fn row(bytes: &[u8], pitch: usize, y: usize, width: usize) -> Vec<u8> {
        (0..width).map(|x| bytes[y * pitch + x * 4 + 1]).collect()
    }

    #[test]
    fn file_frames_render_offscreen_in_order() {
        let (device, context) = d3d::device(true).unwrap();
        let renderer = Renderer::new(&device, &context).unwrap();
        let mut reader = Reader::file(&device, &fixture("60_1080p.mp4")).unwrap();
        let f = reader.format();
        let planes = Planes::new(&device, f.width, f.height, f.p010).unwrap();
        let (texture, view) = target(&device, f.width, f.height);
        let mut bars = Vec::new();
        while let Some(frame) = reader.next().unwrap() {
            planes.copy(&context, &frame.texture, frame.subresource);
            renderer.draw(&view, (f.width, f.height), &planes);
            let (bytes, pitch) = d3d::read_back(&device, &context, &texture).unwrap();
            let middle = row(&bytes, pitch, 540, 1920);
            // The left edge of the white bar.
            bars.push(middle.iter().position(|&g| g > 200).expect("bar not found"));
        }
        assert!((179..=180).contains(&bars.len()), "{}", bars.len());
        // 60 fps content moves the bar 8 pixels every frame: each frame shows, in order.
        for pair in bars.windows(2) {
            assert!((6..=10).contains(&(pair[1] - pair[0])), "{bars:?}");
        }
    }

    #[test]
    fn a_16_9_frame_in_a_16_10_window_has_bars_top_and_bottom() {
        let (device, context) = d3d::device(true).unwrap();
        let renderer = Renderer::new(&device, &context).unwrap();
        let mut reader = Reader::file(&device, &fixture("60_1080p.mp4")).unwrap();
        let frame = reader.next().unwrap().unwrap();
        let planes = Planes::new(&device, 1920, 1080, false).unwrap();
        planes.copy(&context, &frame.texture, frame.subresource);
        let (texture, view) = target(&device, 1920, 1200);
        renderer.draw(&view, (1920, 1200), &planes);
        let (bytes, pitch) = d3d::read_back(&device, &context, &texture).unwrap();
        let white = |y| {
            row(&bytes, pitch, y, 1920)
                .iter()
                .filter(|&&g| g > 200)
                .count()
        };
        for y in [0, 30, 59, 1140, 1170, 1199] {
            assert_eq!(white(y), 0, "row {y} should be a black bar");
        }
        // The bar (an eighth of the width) fills the picture's rows.
        for y in [60, 600, 1139] {
            assert!((230..=250).contains(&white(y)), "row {y}: {}", white(y));
        }
    }

    #[test]
    fn window_presents_toggles_fullscreen_and_reports_closing() {
        let (device, context) = d3d::device(true).unwrap();
        let renderer = Renderer::new(&device, &context).unwrap();
        let mut window = VideoWindow::new(&device, 320, 180).unwrap();
        let planes = Planes::new(&device, 64, 36, false).unwrap();
        window.present(&renderer, &planes).unwrap();
        assert!(window.refresh_hz() > 0.0);

        window.set_fullscreen(true).unwrap();
        window.events().unwrap();
        let (monitor, _) = window.monitor();
        assert_eq!(window.size(), (monitor.width, monitor.height));
        window.present(&renderer, &planes).unwrap();
        window.set_fullscreen(false).unwrap();
        window.events().unwrap();
        assert_eq!(window.size(), (320, 180));

        unsafe { PostMessageW(Some(window.hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)) }.unwrap();
        unsafe {
            PostMessageW(
                Some(window.hwnd),
                WM_KEYDOWN,
                WPARAM(VK_F11.0.into()),
                LPARAM(0),
            )
        }
        .unwrap();
        let events = window.events().unwrap();
        assert!(events.contains(&WindowEvent::Closed), "{events:?}");
        assert!(events.contains(&WindowEvent::Key(Key::F11)), "{events:?}");
    }
}

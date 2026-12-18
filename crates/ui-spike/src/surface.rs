use std::mem::ManuallyDrop;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{Interface, Result, w};

unsafe extern "system" fn video_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
        WM_ERASEBKGND => LRESULT(1),
        // SAFETY: forwards the untouched arguments received from Windows.
        _ => unsafe { DefWindowProcW(window, message, wparam, lparam) },
    }
}

pub fn create_child(parent: HWND, area: RECT) -> Result<HWND> {
    let class = w!("PalaClipsSpikeVideo");
    // SAFETY: the class name and procedure are static and the parent belongs to this thread.
    unsafe {
        let instance = GetModuleHandleW(None)?;
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(video_proc),
            hInstance: instance.into(),
            lpszClassName: class,
            ..Default::default()
        });
        let style = GetWindowLongPtrW(parent, GWL_STYLE);
        SetWindowLongPtrW(parent, GWL_STYLE, style | WS_CLIPCHILDREN.0 as isize);
        CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            class,
            None,
            WS_CHILD | WS_VISIBLE | WS_CLIPSIBLINGS,
            area.left,
            area.top,
            area.right - area.left,
            area.bottom - area.top,
            Some(parent),
            None,
            Some(instance.into()),
            None,
        )
    }
}

fn create_swapchain(
    device: &ID3D11Device,
    window: HWND,
    out_width: u32,
    out_height: u32,
) -> Result<IDXGISwapChain1> {
    // SAFETY: the descriptor outlives the call and the window belongs to this process.
    unsafe {
        let adapter = device.cast::<IDXGIDevice>()?.GetAdapter()?;
        let name = adapter.GetDesc()?.Description;
        let end = name
            .iter()
            .position(|unit| *unit == 0)
            .unwrap_or(name.len());
        println!(
            "video: {} -> {out_width}x{out_height}",
            String::from_utf16_lossy(&name[..end])
        );
        adapter
            .GetParent::<IDXGIFactory2>()?
            .CreateSwapChainForHwnd(
                device,
                window,
                &DXGI_SWAP_CHAIN_DESC1 {
                    Width: out_width,
                    Height: out_height,
                    Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    SampleDesc: DXGI_SAMPLE_DESC {
                        Count: 1,
                        Quality: 0,
                    },
                    BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                    BufferCount: 2,
                    Scaling: DXGI_SCALING_STRETCH,
                    SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
                    ..Default::default()
                },
                None,
                None,
            )
    }
}

#[derive(Debug)]
pub struct Converter {
    video_device: ID3D11VideoDevice,
    video_context: ID3D11VideoContext1,
    enumerator: ID3D11VideoProcessorEnumerator,
    processor: ID3D11VideoProcessor,
}

impl Converter {
    pub fn new(device: &ID3D11Device, input: (u32, u32), output: (u32, u32)) -> Result<Self> {
        let rate = DXGI_RATIONAL {
            Numerator: 60,
            Denominator: 1,
        };
        let content = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
            InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            InputFrameRate: rate,
            InputWidth: input.0,
            InputHeight: input.1,
            OutputFrameRate: rate,
            OutputWidth: output.0,
            OutputHeight: output.1,
            Usage: D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
        };
        let source = RECT {
            left: 0,
            top: 0,
            right: input.0 as i32,
            bottom: input.1 as i32,
        };
        // SAFETY: the descriptors outlive their calls and all interfaces come from `device`.
        unsafe {
            let video_device: ID3D11VideoDevice = device.cast()?;
            let video_context: ID3D11VideoContext1 = device.GetImmediateContext()?.cast()?;
            let enumerator = video_device.CreateVideoProcessorEnumerator(&content)?;
            let processor = video_device.CreateVideoProcessor(&enumerator, 0)?;
            video_context.VideoProcessorSetStreamSourceRect(&processor, 0, true, Some(&source));
            video_context.VideoProcessorSetStreamAutoProcessingMode(&processor, 0, false);
            video_context.VideoProcessorSetStreamColorSpace1(
                &processor,
                0,
                DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709,
            );
            video_context.VideoProcessorSetOutputColorSpace1(
                &processor,
                DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709,
            );
            Ok(Self {
                video_device,
                video_context,
                enumerator,
                processor,
            })
        }
    }

    pub fn output(&self, texture: &ID3D11Texture2D) -> Result<ID3D11VideoProcessorOutputView> {
        let mut output = None;
        // SAFETY: the texture comes from the same device and the out-pointer is valid.
        unsafe {
            self.video_device.CreateVideoProcessorOutputView(
                texture,
                &self.enumerator,
                &D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
                    ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
                    ..Default::default()
                },
                Some(&mut output),
            )?;
        }
        output.ok_or_else(windows::core::Error::empty)
    }

    pub fn convert(
        &self,
        texture: &ID3D11Texture2D,
        slice: u32,
        output: &ID3D11VideoProcessorOutputView,
    ) -> Result<()> {
        // SAFETY: the decoded texture is alive for the whole call and belongs to the same device.
        unsafe {
            let mut input = None;
            self.video_device.CreateVideoProcessorInputView(
                texture,
                &self.enumerator,
                &D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
                    FourCC: 0,
                    ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
                    Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 {
                        Texture2D: D3D11_TEX2D_VPIV {
                            MipSlice: 0,
                            ArraySlice: slice,
                        },
                    },
                },
                Some(&mut input),
            )?;
            let mut stream = D3D11_VIDEO_PROCESSOR_STREAM {
                Enable: true.into(),
                pInputSurface: ManuallyDrop::new(input),
                ..Default::default()
            };
            let drawn = self.video_context.VideoProcessorBlt(
                &self.processor,
                output,
                0,
                std::slice::from_ref(&stream),
            );
            ManuallyDrop::drop(&mut stream.pInputSurface);
            drawn
        }
    }
}

pub trait Target {
    fn show(&mut self, texture: &ID3D11Texture2D, slice: u32) -> Result<()>;
    fn displayed(&self) -> Option<u32>;
}

#[derive(Debug)]
pub struct Surface {
    swapchain: IDXGISwapChain1,
    converter: Converter,
    output: ID3D11VideoProcessorOutputView,
}

impl Surface {
    pub fn new(device: &ID3D11Device, window: HWND, input: (u32, u32)) -> Result<Self> {
        let mut area = RECT::default();
        // SAFETY: the child window outlives the surface and the out-pointer is valid.
        unsafe { GetClientRect(window, &mut area) }?;
        let size = (area.right.max(1) as u32, area.bottom.max(1) as u32);
        let swapchain = create_swapchain(device, window, size.0, size.1)?;
        let converter = Converter::new(device, input, size)?;
        // SAFETY: buffer 0 always exists on a swapchain that was just created.
        let output = converter.output(&unsafe { swapchain.GetBuffer::<ID3D11Texture2D>(0) }?)?;
        Ok(Self {
            swapchain,
            converter,
            output,
        })
    }
}

impl Target for Surface {
    fn show(&mut self, texture: &ID3D11Texture2D, slice: u32) -> Result<()> {
        self.converter.convert(texture, slice, &self.output)?;
        // SAFETY: plain presentation of a swapchain owned by this surface.
        unsafe { self.swapchain.Present(1, DXGI_PRESENT::default()) }.ok()
    }

    fn displayed(&self) -> Option<u32> {
        let mut statistics = DXGI_FRAME_STATISTICS::default();
        // SAFETY: the out-pointer is valid for the call.
        unsafe { self.swapchain.GetFrameStatistics(&mut statistics) }.ok()?;
        Some(statistics.PresentCount)
    }
}

use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11Texture2D};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_UNKNOWN, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    DXGI_MWA_NO_WINDOW_CHANGES, DXGI_PRESENT, DXGI_SCALING_STRETCH, DXGI_SWAP_CHAIN_DESC1,
    DXGI_SWAP_CHAIN_FLAG, DXGI_SWAP_EFFECT_FLIP_DISCARD, DXGI_USAGE_RENDER_TARGET_OUTPUT,
    IDXGIDevice, IDXGIFactory2, IDXGISwapChain1,
};
use windows::Win32::UI::WindowsAndMessaging::GetClientRect;
use windows::core::Interface;

use crate::encode::{Size, gpu_error};
use crate::error::Result;

pub(super) trait Screen {
    fn target(&mut self) -> Result<ID3D11Texture2D>;
    fn present(&mut self) -> Result<()>;
}

pub(super) struct WindowScreen {
    window: HWND,
    swapchain: IDXGISwapChain1,
    size: Size,
}

impl WindowScreen {
    pub(super) fn new(device: &ID3D11Device, window: HWND) -> Result<Self> {
        let size = client_size(window)?;
        let description = DXGI_SWAP_CHAIN_DESC1 {
            Width: size.width,
            Height: size.height,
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
        };
        // SAFETY: the description outlives the calls and the window belongs to this process.
        let swapchain = unsafe {
            let factory: IDXGIFactory2 = device
                .cast::<IDXGIDevice>()
                .and_then(|device| device.GetAdapter())
                .and_then(|adapter| adapter.GetParent())
                .map_err(gpu_error)?;
            let swapchain = factory
                .CreateSwapChainForHwnd(device, window, &description, None, None)
                .map_err(gpu_error)?;
            factory
                .MakeWindowAssociation(window, DXGI_MWA_NO_WINDOW_CHANGES)
                .map_err(gpu_error)?;
            swapchain
        };
        Ok(Self {
            window,
            swapchain,
            size,
        })
    }
}

impl Screen for WindowScreen {
    fn target(&mut self) -> Result<ID3D11Texture2D> {
        let size = client_size(self.window)?;
        if size != self.size {
            // SAFETY: no buffer of the chain is referenced between two images.
            unsafe {
                self.swapchain.ResizeBuffers(
                    0,
                    size.width,
                    size.height,
                    DXGI_FORMAT_UNKNOWN,
                    DXGI_SWAP_CHAIN_FLAG(0),
                )
            }
            .map_err(gpu_error)?;
            self.size = size;
        }
        // SAFETY: buffer 0 always exists on a live swap chain.
        unsafe { self.swapchain.GetBuffer(0) }.map_err(gpu_error)
    }

    fn present(&mut self) -> Result<()> {
        // SAFETY: plain presentation of a swap chain owned by this screen.
        unsafe { self.swapchain.Present(1, DXGI_PRESENT::default()) }
            .ok()
            .map_err(gpu_error)
    }
}

fn client_size(window: HWND) -> Result<Size> {
    let mut area = RECT::default();
    // SAFETY: the out-pointer is valid; a destroyed window is reported as an error.
    unsafe { GetClientRect(window, &mut area) }.map_err(gpu_error)?;
    Ok(Size::new(
        area.right.max(1) as u32,
        area.bottom.max(1) as u32,
    ))
}

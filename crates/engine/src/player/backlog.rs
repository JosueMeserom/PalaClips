use std::collections::VecDeque;

use windows::Win32::Graphics::Direct3D11::{
    D3D11_BOX, D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_TEXTURE2D_DESC, ID3D11Device,
    ID3D11DeviceContext, ID3D11Texture2D,
};

use crate::encode::{Size, gpu_error, staging_texture};
use crate::error::Result;

const WAITING: usize = 1;
const CORNER: Size = Size::new(2, 2);

#[derive(Debug)]
pub struct Backlog {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    waiting: VecDeque<ID3D11Texture2D>,
}

impl Backlog {
    pub fn new(device: &ID3D11Device) -> Result<Self> {
        Ok(Self {
            device: device.clone(),
            // SAFETY: GetImmediateContext has no preconditions on a valid device.
            context: unsafe { device.GetImmediateContext() }.map_err(gpu_error)?,
            waiting: VecDeque::new(),
        })
    }

    // Reading a corner back is the only wait that covers the video engine; without it, a driver
    // was measured keeping 100 MB of work queued while seeking.
    pub fn hold(&mut self, image: &ID3D11Texture2D, slice: u32) -> Result<()> {
        let mut description = D3D11_TEXTURE2D_DESC::default();
        // SAFETY: the out-pointer is valid for the call.
        unsafe { image.GetDesc(&mut description) };
        let copy = staging_texture(&self.device, CORNER, description.Format)?;
        let corner = D3D11_BOX {
            right: CORNER.width,
            bottom: CORNER.height,
            back: 1,
            ..Default::default()
        };
        // SAFETY: both textures belong to this device and share their format.
        unsafe {
            self.context
                .CopySubresourceRegion(&copy, 0, 0, 0, 0, image, slice, Some(&corner));
            self.context.Flush();
        }
        self.waiting.push_back(copy);
        while self.waiting.len() > WAITING {
            let Some(oldest) = self.waiting.pop_front() else {
                break;
            };
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            // SAFETY: the copy is CPU-readable and is unmapped before it is released.
            unsafe {
                self.context
                    .Map(&oldest, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
                    .map_err(gpu_error)?;
                self.context.Unmap(&oldest, 0);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_NV12;

    use super::*;
    use crate::encode::{render_texture, warp_device};

    #[test]
    fn only_the_last_image_is_left_waiting() {
        let device = warp_device();
        let image = render_texture(&device, Size::new(64, 64), DXGI_FORMAT_NV12).expect("image");
        let mut backlog = Backlog::new(&device).expect("backlog");
        for _ in 0..5 {
            backlog.hold(&image, 0).expect("hold");
            assert_eq!(backlog.waiting.len(), WAITING);
        }
    }
}

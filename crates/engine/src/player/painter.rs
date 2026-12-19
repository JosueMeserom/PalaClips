use rsmpeg::avutil::AVFrame;
use rsmpeg::ffi;
use rsmpeg::swscale::SwsContext;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BOX, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D, ID3D11VideoDevice,
};
use windows::core::Interface;

use crate::encode::{GpuConverter, Size, fit_rect, frame_texture, gpu_error};
use crate::error::{EngineError, Result};

const RATE_HINT: u32 = 60;
const BLACK: [f32; 4] = [0.0, 0.0, 0.0, 1.0];

struct Scaler {
    context: SwsContext,
    format: ffi::AVPixelFormat,
    input: Size,
    output: Size,
}

pub struct Painter {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    converter: Option<GpuConverter>,
    scaler: Option<Scaler>,
}

impl std::fmt::Debug for Painter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Painter")
            .field("converter", &self.converter)
            .finish_non_exhaustive()
    }
}

pub fn has_video_processor(device: &ID3D11Device) -> bool {
    device.cast::<ID3D11VideoDevice>().is_ok()
}

impl Painter {
    pub fn new(device: &ID3D11Device) -> Result<Self> {
        Ok(Self {
            device: device.clone(),
            // SAFETY: GetImmediateContext has no preconditions on a valid device.
            context: unsafe { device.GetImmediateContext() }.map_err(gpu_error)?,
            converter: None,
            scaler: None,
        })
    }

    pub fn paint(&mut self, frame: &AVFrame, target: &ID3D11Texture2D) -> Result<()> {
        let image = Size::new(frame.width.max(1) as u32, frame.height.max(1) as u32);
        if frame.format == ffi::AV_PIX_FMT_D3D11 {
            self.paint_texture(frame, image, target)
        } else {
            self.paint_pixels(frame, image, target)
        }
    }

    fn paint_texture(
        &mut self,
        frame: &AVFrame,
        image: Size,
        target: &ID3D11Texture2D,
    ) -> Result<()> {
        let texture = frame_texture(frame)
            .ok_or_else(|| EngineError::Encoder("image décodée sans texture".into()))?;
        let output = Size::of(target);
        let converter = match self.converter.take() {
            Some(converter) if converter.input() == image && converter.output() == output => {
                converter
            }
            _ => GpuConverter::to_screen(&self.device, image, output, RATE_HINT)?,
        };
        self.converter
            .insert(converter)
            .convert_slice(texture, (target, 0))
    }

    fn paint_pixels(
        &mut self,
        frame: &AVFrame,
        image: Size,
        target: &ID3D11Texture2D,
    ) -> Result<()> {
        let place = fit_rect(image, Size::of(target));
        let fitted = Size::new(
            (place.right - place.left).max(1) as u32,
            (place.bottom - place.top).max(1) as u32,
        );
        let pixels = self.scaled(frame, image, fitted)?;
        let area = D3D11_BOX {
            left: place.left as u32,
            top: place.top as u32,
            front: 0,
            right: place.left as u32 + fitted.width,
            bottom: place.top as u32 + fitted.height,
            back: 1,
        };
        let mut view = None;
        // SAFETY: the target belongs to this device and `pixels` holds the whole fitted image.
        unsafe {
            self.device
                .CreateRenderTargetView(target, None, Some(&mut view))
                .map_err(gpu_error)?;
            if let Some(view) = &view {
                self.context.ClearRenderTargetView(view, &BLACK);
            }
            self.context.UpdateSubresource(
                target,
                0,
                Some(&area),
                pixels.data[0].cast(),
                pixels.linesize[0] as u32,
                0,
            );
        }
        Ok(())
    }

    fn scaled(&mut self, frame: &AVFrame, input: Size, output: Size) -> Result<AVFrame> {
        let scaler = match self.scaler.take() {
            Some(scaler)
                if scaler.input == input
                    && scaler.output == output
                    && scaler.format == frame.format =>
            {
                scaler
            }
            _ => Scaler {
                context: bgra_scaler(frame, output)?,
                format: frame.format,
                input,
                output,
            },
        };
        let mut pixels = AVFrame::new();
        pixels.set_width(output.width as i32);
        pixels.set_height(output.height as i32);
        pixels.set_format(ffi::AV_PIX_FMT_BGRA);
        pixels.alloc_buffer().map_err(scaling)?;
        self.scaler
            .insert(scaler)
            .context
            .scale_frame(frame, 0, frame.height, &mut pixels)
            .map_err(scaling)?;
        Ok(pixels)
    }
}

fn bgra_scaler(frame: &AVFrame, output: Size) -> Result<SwsContext> {
    let mut context = SwsContext::get_context(
        frame.width,
        frame.height,
        frame.format,
        output.width as i32,
        output.height as i32,
        ffi::AV_PIX_FMT_BGRA,
        ffi::SWS_BILINEAR,
        None,
        None,
        None,
    )
    .ok_or_else(|| {
        EngineError::Encoder("conversion d'image par le processeur impossible".into())
    })?;
    let full_range = i32::from(frame.color_range == ffi::AVCOL_RANGE_JPEG);
    // SAFETY: the context is valid and sws_getCoefficients returns a static table.
    unsafe {
        let bt709 = ffi::sws_getCoefficients(ffi::SWS_CS_ITU709 as i32);
        ffi::sws_setColorspaceDetails(
            context.as_mut_ptr(),
            bt709,
            full_range,
            bt709,
            1,
            0,
            1 << 16,
            1 << 16,
        );
    }
    Ok(context)
}

fn scaling(error: rsmpeg::error::RsmpegError) -> EngineError {
    EngineError::Encoder(error.to_string())
}

#[cfg(test)]
mod tests {
    use windows::Win32::Graphics::Direct3D11::{D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE};
    use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;

    use super::*;
    use crate::encode::{render_texture, staging_texture, warp_device};

    const RED_BT709_LIMITED: [u8; 3] = [63, 102, 240];

    fn red_image(width: i32, height: i32) -> AVFrame {
        let mut frame = AVFrame::new();
        frame.set_width(width);
        frame.set_height(height);
        frame.set_format(ffi::AV_PIX_FMT_YUV420P);
        frame.alloc_buffer().expect("buffer");
        for (plane, value) in RED_BT709_LIMITED.into_iter().enumerate() {
            let rows = if plane == 0 { height } else { height / 2 };
            let bytes = rows as usize * frame.linesize[plane] as usize;
            // SAFETY: the plane holds `rows` lines of `linesize` bytes.
            unsafe { frame.data[plane].write_bytes(value, bytes) };
        }
        frame
    }

    fn pixel(device: &ID3D11Device, target: &ID3D11Texture2D, x: usize, y: usize) -> [u8; 4] {
        let copy =
            staging_texture(device, Size::of(target), DXGI_FORMAT_B8G8R8A8_UNORM).expect("copy");
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        // SAFETY: the staging copy has the size of the target and the pixel lies inside it.
        unsafe {
            let context = device.GetImmediateContext().expect("context");
            context.CopyResource(&copy, target);
            context
                .Map(&copy, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
                .expect("map");
            let start = y * mapped.RowPitch as usize + x * 4;
            let bytes = std::slice::from_raw_parts(mapped.pData.cast::<u8>().add(start), 4);
            let pixel = [bytes[0], bytes[1], bytes[2], bytes[3]];
            context.Unmap(&copy, 0);
            pixel
        }
    }

    fn is_red([blue, green, red, _]: [u8; 4]) -> bool {
        blue < 6 && green < 6 && red > 249
    }

    #[test]
    fn an_image_decoded_by_the_processor_keeps_its_colours_and_its_shape() {
        let device = warp_device();
        let target = render_texture(&device, Size::new(200, 100), DXGI_FORMAT_B8G8R8A8_UNORM)
            .expect("target");
        let mut painter = Painter::new(&device).expect("painter");
        for (width, height) in [(64, 64), (128, 64)] {
            painter
                .paint(&red_image(width, height), &target)
                .expect("paint");
            let centre = pixel(&device, &target, 100, 50);
            let side = pixel(&device, &target, 5, 50);
            assert!(is_red(centre), "{width}x{height}: {centre:?}");
            assert_eq!(is_red(side), width == 128, "{width}x{height}: {side:?}");
        }
        assert_eq!(pixel(&device, &target, 5, 50)[3], 255);
    }
}

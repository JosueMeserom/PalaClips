use rsmpeg::avutil::AVFrame;
use rsmpeg::ffi;
use rsmpeg::swscale::SwsContext;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BOX, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D,
};

use crate::encode::{
    GpuConverter, Size, ffmpeg_error, fit_rect, frame_texture, gpu_error, scaler, set_bt709_ranges,
};
use crate::error::{EngineError, Result};

const RATE_HINT: u32 = 60;
const PROBE: Size = Size::new(640, 360);
const BLACK: [f32; 4] = [0.0, 0.0, 0.0, 1.0];

struct Scaler {
    context: SwsContext,
    format: ffi::AVPixelFormat,
    full_range: bool,
    input: Size,
    output: Size,
}

pub struct Painter {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    converter: Option<(GpuConverter, bool)>,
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
    GpuConverter::to_screen(device, PROBE, PROBE, RATE_HINT, false)
        .inspect_err(|error| {
            tracing::warn!(%error, "pas de Video Processor, images décodées par le processeur");
        })
        .is_ok()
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
        let full_range = is_full_range(frame);
        let known = self.converter.take().filter(|(converter, full)| {
            converter.input() == image && converter.output() == output && *full == full_range
        });
        let (converter, _) = match known {
            Some(known) => self.converter.insert(known),
            None => self.converter.insert((
                GpuConverter::to_screen(&self.device, image, output, RATE_HINT, full_range)?,
                full_range,
            )),
        };
        converter.convert_slice(texture, (target, 0))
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
        let full_range = is_full_range(frame);
        let ready = match self.scaler.take() {
            Some(scaler)
                if scaler.input == input
                    && scaler.output == output
                    && scaler.format == frame.format
                    && scaler.full_range == full_range =>
            {
                scaler
            }
            _ => {
                let mut context = scaler(input, frame.format, output, ffi::AV_PIX_FMT_BGRA)?;
                set_bt709_ranges(&mut context, full_range, true);
                Scaler {
                    context,
                    format: frame.format,
                    full_range,
                    input,
                    output,
                }
            }
        };
        let mut pixels = AVFrame::new();
        pixels.set_width(output.width as i32);
        pixels.set_height(output.height as i32);
        pixels.set_format(ffi::AV_PIX_FMT_BGRA);
        pixels.alloc_buffer().map_err(ffmpeg_error)?;
        self.scaler
            .insert(ready)
            .context
            .scale_frame(frame, 0, frame.height, &mut pixels)
            .map_err(ffmpeg_error)?;
        Ok(pixels)
    }
}

fn is_full_range(frame: &AVFrame) -> bool {
    frame.color_range == ffi::AVCOL_RANGE_JPEG
}

#[cfg(test)]
mod tests {
    use windows::Win32::Graphics::Direct3D11::{
        D3D11_BIND_RENDER_TARGET, D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_SUBRESOURCE_DATA,
        D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT,
    };
    use windows::Win32::Graphics::Dxgi::Common::{
        DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_NV12, DXGI_SAMPLE_DESC,
    };

    use super::*;
    use crate::encode::{create_playback_device, render_texture, staging_texture, warp_device};

    const RED_BT709_LIMITED: [u8; 3] = [63, 102, 240];

    fn red_image(width: i32, height: i32) -> AVFrame {
        image(RED_BT709_LIMITED, width, height)
    }

    fn image(colour: [u8; 3], width: i32, height: i32) -> AVFrame {
        let mut frame = AVFrame::new();
        frame.set_width(width);
        frame.set_height(height);
        frame.set_format(ffi::AV_PIX_FMT_YUV420P);
        frame.alloc_buffer().expect("buffer");
        for (plane, value) in colour.into_iter().enumerate() {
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

    #[test]
    fn the_range_of_the_colours_and_the_size_of_the_window_may_change() {
        let device = warp_device();
        let mut painter = Painter::new(&device).expect("painter");
        for (full_range, width, expected) in [
            (false, 64, 255),
            (true, 64, 235),
            (true, 96, 235),
            (false, 96, 255),
        ] {
            let size = Size::new(width, width);
            let target = render_texture(&device, size, DXGI_FORMAT_B8G8R8A8_UNORM).expect("target");
            let mut light = image([235, 128, 128], 64, 64);
            if full_range {
                // SAFETY: plain field of a frame owned by this test.
                unsafe { (*light.as_mut_ptr()).color_range = ffi::AVCOL_RANGE_JPEG };
            }
            painter.paint(&light, &target).expect("paint");
            let edge = width as usize - 2;
            let [blue, green, red, _] = pixel(&device, &target, edge, edge);
            for channel in [blue, green, red] {
                assert!(
                    channel.abs_diff(expected) < 3,
                    "{full_range} {width}: {channel}"
                );
            }
        }
    }

    #[test]
    fn the_graphics_card_draws_the_requested_image_of_a_texture_array() {
        let card = create_playback_device().ok().filter(has_video_processor);
        let Some(device) = card else {
            eprintln!("no video processor on this machine, nothing checked");
            return;
        };
        let size = Size::new(64, 64);
        let planes = |[luma, blue, red]: [u8; 3]| -> Vec<u8> {
            let mut bytes = vec![luma; 64 * 64];
            bytes.extend([blue, red].repeat(32 * 32));
            bytes
        };
        let images = [planes([235, 128, 128]), planes(RED_BT709_LIMITED)];
        let data = images.each_ref().map(|bytes| D3D11_SUBRESOURCE_DATA {
            pSysMem: bytes.as_ptr().cast(),
            SysMemPitch: 64,
            SysMemSlicePitch: 0,
        });
        let description = D3D11_TEXTURE2D_DESC {
            Width: size.width,
            Height: size.height,
            MipLevels: 1,
            ArraySize: 2,
            Format: DXGI_FORMAT_NV12,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
            ..Default::default()
        };
        let mut texture = None;
        // SAFETY: one initialised subresource per slice, each holding a whole NV12 image.
        unsafe { device.CreateTexture2D(&description, Some(data.as_ptr()), Some(&mut texture)) }
            .expect("texture");
        let texture = texture.expect("texture");
        let target = render_texture(&device, size, DXGI_FORMAT_B8G8R8A8_UNORM).expect("target");
        for (full_range, slice, expected) in [
            (false, 0, [255, 255, 255]),
            (true, 0, [235, 235, 235]),
            (false, 1, [0, 0, 255]),
        ] {
            let converter = GpuConverter::to_screen(&device, size, size, RATE_HINT, full_range)
                .expect("converter");
            converter
                .convert_slice((&texture, slice), (&target, 0))
                .expect("convert");
            let centre = pixel(&device, &target, 32, 32);
            for (channel, wanted) in centre.into_iter().zip(expected) {
                assert!(
                    channel.abs_diff(wanted) < 6,
                    "{full_range} {slice}: {centre:?}"
                );
            }
        }
    }
}

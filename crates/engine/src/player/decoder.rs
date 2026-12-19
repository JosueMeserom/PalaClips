use std::ffi::c_int;

use rsmpeg::avcodec::{AVCodec, AVCodecContext, AVPacket};
use rsmpeg::avutil::AVFrame;
use rsmpeg::ffi;
use windows::Win32::Graphics::Direct3D11::ID3D11Device;

use super::images::AHEAD;
use super::reader::VideoStream;
use crate::encode::hw_device_context;
use crate::error::{EngineError, Result};
use crate::library::{frames, seconds};

const SOFTWARE_THREADS: usize = 8;
const KEPT_IMAGES: c_int = AHEAD as c_int + 4;

pub struct VideoDecoder {
    stream: VideoStream,
    context: AVCodecContext,
    hardware: bool,
    decoded: bool,
}

impl std::fmt::Debug for VideoDecoder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VideoDecoder")
            .field("hardware", &self.hardware)
            .finish_non_exhaustive()
    }
}

impl VideoDecoder {
    pub fn open(stream: &VideoStream, device: Option<&ID3D11Device>) -> Result<Self> {
        let context = match device.map(|device| hardware_context(stream, device)) {
            Some(Ok(context)) => Some(context),
            Some(Err(error)) => {
                tracing::warn!(%error, "décodage par la carte graphique indisponible");
                None
            }
            None => None,
        };
        let hardware = context.is_some();
        Ok(Self {
            stream: stream.clone(),
            context: match context {
                Some(context) => context,
                None => software_context(stream)?,
            },
            hardware,
            decoded: false,
        })
    }

    pub fn decode(&mut self, packet: Option<&AVPacket>) -> Result<Vec<AVFrame>> {
        match frames(&mut self.context, packet) {
            Err(error) if self.hardware && !self.decoded => {
                tracing::warn!(%error, "codec refusé par la carte graphique, décodage par le processeur");
                self.context = software_context(&self.stream)?;
                self.hardware = false;
                self.decode(packet)
            }
            Ok(decoded) => {
                self.decoded |= !decoded.is_empty();
                Ok(decoded)
            }
            Err(error) => Err(error),
        }
    }

    pub fn flush(&mut self) {
        self.context.flush_buffers();
    }

    pub fn at(&self, frame: &AVFrame) -> f64 {
        seconds(frame.best_effort_timestamp, self.stream.time_base)
    }
}

unsafe extern "C" fn prefer_d3d11(
    _context: *mut ffi::AVCodecContext,
    formats: *const ffi::AVPixelFormat,
) -> ffi::AVPixelFormat {
    let mut software = ffi::AV_PIX_FMT_NONE;
    let mut next = formats;
    // SAFETY: FFmpeg passes a list that ends with AV_PIX_FMT_NONE and valid format values.
    unsafe {
        while *next != ffi::AV_PIX_FMT_NONE {
            if *next == ffi::AV_PIX_FMT_D3D11 {
                return *next;
            }
            let description = ffi::av_pix_fmt_desc_get(*next);
            let on_gpu = !description.is_null()
                && (*description).flags & u64::from(ffi::AV_PIX_FMT_FLAG_HWACCEL) != 0;
            if software == ffi::AV_PIX_FMT_NONE && !on_gpu {
                software = *next;
            }
            next = next.add(1);
        }
    }
    software
}

fn context_for(stream: &VideoStream, hardware: bool) -> Result<AVCodecContext> {
    let id = stream.parameters.codec_id;
    let native_av1 = (hardware && id == ffi::AV_CODEC_ID_AV1)
        .then(|| AVCodec::find_decoder_by_name(c"av1"))
        .flatten();
    let codec = native_av1
        .or_else(|| AVCodec::find_decoder(id))
        .ok_or_else(|| EngineError::Mux("décodeur absent".into()))?;
    let mut context = AVCodecContext::new(&codec);
    context
        .apply_codecpar(&stream.parameters)
        .map_err(failure)?;
    context.set_pkt_timebase(stream.time_base);
    Ok(context)
}

fn hardware_context(stream: &VideoStream, device: &ID3D11Device) -> Result<AVCodecContext> {
    let mut context = context_for(stream, true)?;
    context.set_hw_device_ctx(hw_device_context(device)?);
    context.set_get_format(Some(prefer_d3d11));
    // SAFETY: the context is not open yet, its pool of surfaces may still be enlarged.
    unsafe { (*context.as_mut_ptr()).extra_hw_frames = KEPT_IMAGES };
    context.open(None).map_err(failure)?;
    Ok(context)
}

fn software_context(stream: &VideoStream) -> Result<AVCodecContext> {
    let mut context = context_for(stream, false)?;
    let threads = std::thread::available_parallelism()
        .map_or(1, usize::from)
        .min(SOFTWARE_THREADS);
    // SAFETY: the context is not open yet, its thread count may still be set.
    unsafe { (*context.as_mut_ptr()).thread_count = threads as c_int };
    context.open(None).map_err(failure)?;
    Ok(context)
}

fn failure(error: rsmpeg::error::RsmpegError) -> EngineError {
    EngineError::Mux(error.to_string())
}

#[cfg(test)]
mod tests {
    use std::ffi::CStr;

    use rsmpeg::avutil::ra;

    use super::*;

    const IMAGES: i64 = 30;

    fn encoded(encoder: &CStr) -> (VideoStream, Vec<AVPacket>) {
        let codec = AVCodec::find_encoder_by_name(encoder).expect("encoder");
        let mut context = AVCodecContext::new(&codec);
        context.set_width(320);
        context.set_height(192);
        context.set_pix_fmt(ffi::AV_PIX_FMT_YUV420P);
        context.set_time_base(ra(1, 30));
        context.set_framerate(ra(30, 1));
        context.set_gop_size(15);
        context.set_flags(context.flags | ffi::AV_CODEC_FLAG_GLOBAL_HEADER as i32);
        context.open(None).expect("open");
        let mut packets = Vec::new();
        for index in 0..=IMAGES {
            let mut frame = AVFrame::new();
            frame.set_width(320);
            frame.set_height(192);
            frame.set_format(ffi::AV_PIX_FMT_YUV420P);
            frame.alloc_buffer().expect("buffer");
            frame.set_pts(index);
            context
                .send_frame((index < IMAGES).then_some(&frame))
                .expect("send");
            while let Ok(packet) = context.receive_packet() {
                packets.push(packet);
            }
        }
        let stream = VideoStream {
            parameters: context.extract_codecpar(),
            time_base: context.time_base,
        };
        (stream, packets)
    }

    fn instants(decoder: &mut VideoDecoder, packets: &[AVPacket]) -> Vec<i64> {
        packets
            .iter()
            .map(Some)
            .chain([None])
            .flat_map(|packet| decoder.decode(packet).expect("decode"))
            .map(|frame| frame.best_effort_timestamp)
            .collect()
    }

    #[test]
    fn every_codec_of_a_clip_is_decoded_by_the_processor_in_order() {
        crate::encode::route_ffmpeg_logs();
        for encoder in [c"libopenh264", c"libkvazaar", c"libsvtav1"] {
            let (stream, packets) = encoded(encoder);
            let mut decoder = VideoDecoder::open(&stream, None).expect("decoder");
            assert_eq!(
                instants(&mut decoder, &packets),
                (0..IMAGES).collect::<Vec<_>>(),
                "{encoder:?}"
            );
        }
    }

    #[test]
    fn decoding_starts_again_from_the_first_image_after_a_flush() {
        let (stream, packets) = encoded(c"libopenh264");
        let mut decoder = VideoDecoder::open(&stream, None).expect("decoder");
        for packet in &packets[..20] {
            decoder.decode(Some(packet)).expect("decode");
        }
        decoder.flush();
        assert_eq!(
            instants(&mut decoder, &packets),
            (0..IMAGES).collect::<Vec<_>>()
        );
    }
}

use std::ffi::{CStr, CString};
use std::path::Path;

use rsmpeg::avcodec::{AVCodec, AVCodecContext, AVCodecParameters, AVPacket};
use rsmpeg::avformat::AVFormatContextInput;
use rsmpeg::avutil::{AVChannelLayout, AVFrame, AVRational};
use rsmpeg::error::RsmpegError;
use rsmpeg::ffi;
use rsmpeg::swresample::SwrContext;

use crate::audio::{CHANNELS, SAMPLE_RATE};
use crate::encode::route_ffmpeg_logs;
use crate::error::{EngineError, Result};

pub(crate) fn open_input(path: &Path) -> Result<AVFormatContextInput> {
    route_ffmpeg_logs();
    let url = CString::new(path.to_string_lossy().as_bytes())
        .map_err(|_| EngineError::Mux("chemin de fichier invalide".into()))?;
    AVFormatContextInput::open(&url).map_err(|error| EngineError::Mux(error.to_string()))
}

pub(crate) fn ffmpeg_error(error: RsmpegError) -> EngineError {
    EngineError::Mux(error.to_string())
}

pub(crate) fn seconds(ts: i64, base: AVRational) -> f64 {
    ts as f64 * f64::from(base.num) / f64::from(base.den.max(1))
}

pub(crate) fn timestamp(seconds: f64, base: AVRational) -> i64 {
    (seconds * f64::from(base.den) / f64::from(base.num.max(1))).round() as i64
}

pub(crate) fn decoder(
    parameters: &AVCodecParameters,
    time_base: AVRational,
) -> Result<AVCodecContext> {
    let mut context = unopened_decoder(parameters, time_base, None)?;
    context.open(None).map_err(ffmpeg_error)?;
    Ok(context)
}

pub(crate) fn unopened_decoder(
    parameters: &AVCodecParameters,
    time_base: AVRational,
    preferred: Option<&CStr>,
) -> Result<AVCodecContext> {
    let codec = preferred
        .and_then(AVCodec::find_decoder_by_name)
        .or_else(|| AVCodec::find_decoder(parameters.codec_id))
        .ok_or_else(|| EngineError::Mux("décodeur absent".into()))?;
    let mut context = AVCodecContext::new(&codec);
    context.apply_codecpar(parameters).map_err(ffmpeg_error)?;
    context.set_pkt_timebase(time_base);
    Ok(context)
}

pub(crate) fn frames(
    context: &mut AVCodecContext,
    packet: Option<&AVPacket>,
) -> Result<Vec<AVFrame>> {
    context.send_packet(packet).map_err(ffmpeg_error)?;
    let mut decoded = Vec::new();
    loop {
        match context.receive_frame() {
            Ok(frame) => decoded.push(frame),
            Err(RsmpegError::DecoderDrainError | RsmpegError::DecoderFlushedError) => {
                return Ok(decoded);
            }
            Err(error) => return Err(ffmpeg_error(error)),
        }
    }
}

pub(crate) fn interleaved(frame: &AVFrame, resampler: &mut Option<SwrContext>) -> Result<Vec<f32>> {
    let stereo = AVChannelLayout::from_nb_channels(CHANNELS as i32);
    if resampler.is_none() {
        let mut context = SwrContext::new(
            &stereo,
            ffi::AV_SAMPLE_FMT_FLT,
            SAMPLE_RATE as i32,
            &frame.ch_layout,
            frame.format,
            frame.sample_rate,
        )
        .map_err(ffmpeg_error)?;
        context.init().map_err(ffmpeg_error)?;
        *resampler = Some(context);
    }
    let resampler = resampler
        .as_mut()
        .ok_or_else(|| EngineError::Mux("rééchantillonnage impossible".into()))?;
    let mut output = AVFrame::new();
    output.set_ch_layout(stereo.into_inner());
    output.set_format(ffi::AV_SAMPLE_FMT_FLT);
    output.set_sample_rate(SAMPLE_RATE as i32);
    resampler
        .convert_frame(Some(frame), &mut output)
        .map_err(ffmpeg_error)?;
    let count = output.nb_samples.max(0) as usize * CHANNELS;
    if count == 0 {
        return Ok(Vec::new());
    }
    // SAFETY: swr_convert_frame filled `nb_samples` interleaved stereo f32 samples in data[0].
    Ok(unsafe { std::slice::from_raw_parts(output.data[0].cast::<f32>(), count) }.to_vec())
}

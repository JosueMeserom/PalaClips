use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use rsmpeg::avformat::AVFormatContextInput;
use rsmpeg::avutil::AVRational;
use rsmpeg::ffi;

use super::export::{ffmpeg_error, partial_path, seconds, timestamp};
use super::media::open_input;
use super::{ensure_free_space, stream_title};
use crate::config::DefaultNames;
use crate::error::{EngineError, JoinMismatch, Result};
use crate::mux::{Mp4Writer, MuxStream};

/// Clips put end to end in this order, without re-encoding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JoinRequest {
    pub sources: Vec<PathBuf>,
    pub output: PathBuf,
    /// Names of the same tracks in each language, for clips recorded before a language change.
    pub default_names: Vec<DefaultNames>,
}

/// What a track holds, whatever the language its name was written in.
fn track_role(title: String, languages: &[DefaultNames]) -> String {
    let roles: [fn(&DefaultNames) -> &String; 3] = [
        |names| &names.mix,
        |names| &names.microphone,
        |names| &names.game,
    ];
    roles
        .into_iter()
        .find(|role| languages.iter().any(|names| *role(names) == title))
        .and_then(|role| languages.first().map(role))
        .cloned()
        .unwrap_or(title)
}

#[derive(Debug, PartialEq, Eq)]
struct StreamFormat {
    codec: ffi::AVCodecID,
    pixels_or_samples: i32,
    size: (i32, i32),
    sound: (i32, i32),
    setup: Vec<u8>,
    role: Option<String>,
}

struct Source {
    input: AVFormatContextInput,
    /// Index of the video stream, then of each audio stream.
    streams: Vec<usize>,
    formats: Vec<StreamFormat>,
    specs: Vec<MuxStream>,
}

impl Source {
    fn open(path: &Path, languages: &[DefaultNames]) -> Result<Self> {
        let input = open_input(path)?;
        let of_kind = |kind: ffi::AVMediaType| {
            input
                .streams()
                .iter()
                .enumerate()
                .filter(move |(_, stream)| stream.codecpar().codec_type == kind)
                .map(|(index, _)| index)
        };
        let video = of_kind(ffi::AVMEDIA_TYPE_VIDEO)
            .next()
            .ok_or(EngineError::NotAVideo)?;
        let streams: Vec<usize> = std::iter::once(video)
            .chain(of_kind(ffi::AVMEDIA_TYPE_AUDIO))
            .collect();
        let mut formats = Vec::new();
        let mut specs = Vec::new();
        for index in &streams {
            let stream = &input.streams()[*index];
            let parameters = stream.codecpar();
            let is_video = *index == video;
            let title = (!is_video).then(|| stream_title(stream)).flatten();
            let setup = if parameters.extradata.is_null() || parameters.extradata_size <= 0 {
                Vec::new()
            } else {
                // SAFETY: FFmpeg keeps `extradata_size` readable bytes behind a non-null `extradata`.
                unsafe {
                    std::slice::from_raw_parts(
                        parameters.extradata,
                        parameters.extradata_size as usize,
                    )
                }
                .to_vec()
            };
            formats.push(StreamFormat {
                codec: parameters.codec_id,
                pixels_or_samples: if is_video { parameters.format } else { 0 },
                size: (parameters.width, parameters.height),
                sound: (parameters.sample_rate, parameters.ch_layout.nb_channels),
                setup,
                role: title.clone().map(|title| track_role(title, languages)),
            });
            let rate = stream.avg_frame_rate;
            specs.push(MuxStream {
                codec_parameters: parameters.clone(),
                time_base: stream.time_base,
                frame_rate: (is_video && rate.num > 0 && rate.den > 0)
                    .then(|| (rate.num / rate.den) as u32),
                title,
            });
        }
        Ok(Self {
            input,
            streams,
            formats,
            specs,
        })
    }

    fn duration_secs(&self) -> f64 {
        self.input.duration.max(0) as f64 / f64::from(ffi::AV_TIME_BASE)
    }
}

fn mismatch(first: &[StreamFormat], other: &[StreamFormat]) -> Option<JoinMismatch> {
    let (Some(video), Some(other_video)) = (first.first(), other.first()) else {
        return Some(JoinMismatch::Encoding);
    };
    if video.codec != other_video.codec {
        return Some(JoinMismatch::Codec);
    }
    if video.size != other_video.size {
        return Some(JoinMismatch::Resolution);
    }
    let sounds = |formats: &[StreamFormat]| -> Vec<(ffi::AVCodecID, Option<String>)> {
        formats[1..]
            .iter()
            .map(|format| (format.codec, format.role.clone()))
            .collect()
    };
    if sounds(first) != sounds(other) {
        return Some(JoinMismatch::Tracks);
    }
    (first != other).then_some(JoinMismatch::Encoding)
}

pub fn join_clips(
    request: &JoinRequest,
    progress: &mut dyn FnMut(f64),
    cancel: &AtomicBool,
) -> Result<()> {
    let partial = partial_path(&request.output);
    match write_joined(request, &partial, progress, cancel) {
        Ok(()) => {
            std::fs::rename(&partial, &request.output)?;
            Ok(())
        }
        Err(error) => {
            std::fs::remove_file(&partial).ok();
            Err(error)
        }
    }
}

fn write_joined(
    request: &JoinRequest,
    partial: &Path,
    progress: &mut dyn FnMut(f64),
    cancel: &AtomicBool,
) -> Result<()> {
    let sources = request
        .sources
        .iter()
        .map(|path| Source::open(path, &request.default_names))
        .collect::<Result<Vec<_>>>()?;
    let (Some(first), true) = (sources.first(), sources.len() > 1) else {
        return Err(EngineError::FileMissing);
    };
    for (source, path) in sources.iter().zip(&request.sources).skip(1) {
        if let Some(reason) = mismatch(&first.formats, &source.formats) {
            let name = path
                .file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
                .unwrap_or_default();
            return Err(EngineError::CannotJoin { name, reason });
        }
    }
    let bytes = request
        .sources
        .iter()
        .filter_map(|path| std::fs::metadata(path).ok())
        .map(|metadata| metadata.len())
        .sum();
    if let Some(dir) = partial.parent() {
        ensure_free_space(dir, bytes)?;
    }
    let total: f64 = sources.iter().map(Source::duration_secs).sum();
    let mut joined = Joined {
        bases: first.specs.iter().map(|spec| spec.time_base).collect(),
        ends: vec![None; first.specs.len()],
        writer: Mp4Writer::create(partial, &first.specs)?,
        offset: 0.0,
    };
    for source in sources {
        joined.append(source, total, progress, cancel)?;
    }
    progress(1.0);
    joined.writer.finish()
}

struct Joined {
    writer: Mp4Writer,
    bases: Vec<AVRational>,
    /// Where each stream stops so far, in its own time base.
    ends: Vec<Option<i64>>,
    offset: f64,
}

impl Joined {
    fn append(
        &mut self,
        mut source: Source,
        total: f64,
        progress: &mut dyn FnMut(f64),
        cancel: &AtomicBool,
    ) -> Result<()> {
        let mut reached = 0.0f64;
        while let Some(mut packet) = source.input.read_packet().map_err(ffmpeg_error)? {
            if cancel.load(Ordering::Relaxed) {
                return Err(EngineError::ExportCancelled);
            }
            let Some(output) = source
                .streams
                .iter()
                .position(|index| *index == packet.stream_index as usize)
            else {
                continue;
            };
            let base = self.bases[output];
            packet.rescale_ts(source.specs[output].time_base, base);
            if output == 0 {
                reached = reached.max(seconds(packet.pts + packet.duration, base));
                progress(((self.offset + reached) / total.max(0.001)).clamp(0.0, 1.0));
            }
            let shift = timestamp(self.offset, base);
            packet.set_pts(packet.pts + shift);
            packet.set_dts(packet.dts + shift);
            let overlaps = output > 0
                && self.ends[output].is_some_and(|end| packet.pts + packet.duration / 2 < end);
            if overlaps {
                continue;
            }
            let end = packet.pts + packet.duration;
            self.ends[output] = Some(self.ends[output].map_or(end, |before| before.max(end)));
            self.writer.write(output, packet)?;
        }
        self.offset += reached;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::export::file_tests::{scratch, write_source};
    use super::*;
    use crate::library::probe_clip;

    fn join(dir: &Path, names: &[&str]) -> Result<Vec<f64>> {
        let mut seen = Vec::new();
        let request = JoinRequest {
            sources: names.iter().map(|name| dir.join(name)).collect(),
            output: dir.join("joined.mp4"),
            default_names: Vec::new(),
        };
        join_clips(
            &request,
            &mut |value| seen.push(value),
            &AtomicBool::new(false),
        )?;
        Ok(seen)
    }

    fn timeline(path: &Path) -> Vec<Vec<(i64, i64)>> {
        let mut source = Source::open(path, &[]).expect("open");
        let mut packets = vec![Vec::new(); source.streams.len()];
        while let Some(packet) = source.input.read_packet().expect("read") {
            let output = source
                .streams
                .iter()
                .position(|index| *index == packet.stream_index as usize)
                .expect("stream");
            packets[output].push((packet.pts, packet.duration));
        }
        packets
    }

    #[test]
    fn joined_clips_follow_each_other_without_a_gap_on_any_track() -> Result<()> {
        let dir = scratch("join");
        write_source(&dir.join("a.mp4"), 3);
        write_source(&dir.join("b.mp4"), 2);
        let progress = join(&dir, &["a.mp4", "b.mp4", "a.mp4"])?;
        let info = probe_clip(&dir.join("joined.mp4"))?;
        assert!(
            (info.duration_secs - 8.0).abs() < 0.1,
            "{}",
            info.duration_secs
        );
        assert_eq!(info.tracks, ["Mix", "Discord"]);
        assert_eq!(progress.last(), Some(&1.0));
        assert!(progress.is_sorted());
        for (stream, packets) in timeline(&dir.join("joined.mp4")).iter().enumerate() {
            let allowed = if stream == 0 { 1 } else { 1_024 };
            for pair in packets.windows(2) {
                let gap = pair[1].0 - (pair[0].0 + pair[0].1);
                assert!(pair[1].0 > pair[0].0, "{stream}: {pair:?}");
                assert!(gap.abs() <= allowed, "{stream}: {pair:?}");
            }
        }
        assert_eq!(timeline(&dir.join("joined.mp4"))[0].len(), 8 * 30);
        std::fs::remove_dir_all(&dir).ok();
        Ok(())
    }

    #[test]
    fn a_cancelled_join_leaves_no_file() {
        let dir = scratch("join-cancel");
        write_source(&dir.join("a.mp4"), 1);
        let request = JoinRequest {
            sources: vec![dir.join("a.mp4"), dir.join("a.mp4")],
            output: dir.join("joined.mp4"),
            default_names: Vec::new(),
        };
        let cancelled = join_clips(&request, &mut |_| {}, &AtomicBool::new(true));
        assert!(matches!(cancelled, Err(EngineError::ExportCancelled)));
        assert!(!request.output.exists());
        assert!(!partial_path(&request.output).exists());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_track_keeps_its_role_after_a_language_change() {
        let english = DefaultNames {
            mix: "Full mix".into(),
            microphone: "Mic".into(),
            game: "Game".into(),
            ..DefaultNames::default()
        };
        let languages = [DefaultNames::default(), english];
        let role = |title: &str| track_role(title.into(), &languages);
        assert_eq!(role("Full mix"), role("Mix complet"));
        assert_eq!(role("Mic"), role("Micro"));
        assert_ne!(role("Game"), role("Mic"));
        assert_eq!(role("Discord"), "Discord");
        assert_eq!(track_role("Game".into(), &[]), "Game");
    }

    #[test]
    fn clips_that_differ_are_refused_with_the_reason() {
        let video = |codec, size, setup: &[u8]| StreamFormat {
            codec,
            pixels_or_samples: 0,
            size,
            sound: (0, 0),
            setup: setup.to_vec(),
            role: None,
        };
        let sound = |title: &str| StreamFormat {
            codec: ffi::AV_CODEC_ID_AAC,
            pixels_or_samples: 0,
            size: (0, 0),
            sound: (48_000, 2),
            setup: vec![17, 144],
            role: Some(title.into()),
        };
        let wide = (2_560, 1_440);
        let first = [video(ffi::AV_CODEC_ID_HEVC, wide, &[1]), sound("Mix")];
        let against = |other: &[StreamFormat]| mismatch(&first, other);
        assert_eq!(
            against(&[video(ffi::AV_CODEC_ID_HEVC, wide, &[1]), sound("Mix")]),
            None
        );
        assert_eq!(
            against(&[video(ffi::AV_CODEC_ID_H264, wide, &[1]), sound("Mix")]),
            Some(JoinMismatch::Codec)
        );
        assert_eq!(
            against(&[
                video(ffi::AV_CODEC_ID_HEVC, (1_920, 1_080), &[1]),
                sound("Mix")
            ]),
            Some(JoinMismatch::Resolution)
        );
        assert_eq!(
            against(&[video(ffi::AV_CODEC_ID_HEVC, wide, &[1]), sound("Discord")]),
            Some(JoinMismatch::Tracks)
        );
        assert_eq!(
            against(&[video(ffi::AV_CODEC_ID_HEVC, wide, &[1])]),
            Some(JoinMismatch::Tracks)
        );
        assert_eq!(
            against(&[video(ffi::AV_CODEC_ID_HEVC, wide, &[2]), sound("Mix")]),
            Some(JoinMismatch::Encoding)
        );
    }
}

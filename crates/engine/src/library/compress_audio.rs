use serde::Deserialize;

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct AudioSelection {
    pub tracks: Vec<usize>,
    #[serde(default)]
    pub gains: Vec<f32>,
}

pub(super) type Output = Vec<(usize, f32)>;

pub(super) fn audio_layout(
    count: usize,
    all_tracks: bool,
    selection: Option<&AudioSelection>,
) -> Vec<Output> {
    let Some(selection) = selection else {
        let kept = if all_tracks { count } else { count.min(1) };
        return (0..kept).map(|track| vec![(track, 1.0)]).collect();
    };
    let mut chosen: Output = selection
        .tracks
        .iter()
        .enumerate()
        .filter(|(_, track)| **track < count)
        .map(|(place, track)| (*track, gain(selection.gains.get(place).copied())))
        .collect();
    chosen.sort_by_key(|(track, _)| *track);
    chosen.dedup_by_key(|(track, _)| *track);
    if all_tracks {
        chosen.into_iter().map(|input| vec![input]).collect()
    } else if chosen.is_empty() {
        Vec::new()
    } else {
        vec![chosen]
    }
}

fn gain(value: Option<f32>) -> f32 {
    value
        .filter(|gain| gain.is_finite())
        .map_or(1.0, |gain| gain.clamp(0.0, 1.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn selection(tracks: &[usize], gains: &[f32]) -> AudioSelection {
        AudioSelection {
            tracks: tracks.to_vec(),
            gains: gains.to_vec(),
        }
    }

    #[test]
    fn without_a_selection_only_the_first_track_is_kept() {
        assert_eq!(audio_layout(4, false, None), vec![vec![(0, 1.0)]]);
        assert_eq!(audio_layout(0, false, None), Vec::<Output>::new());
    }

    #[test]
    fn without_a_selection_every_track_is_kept_on_request() {
        assert_eq!(
            audio_layout(3, true, None),
            vec![vec![(0, 1.0)], vec![(1, 1.0)], vec![(2, 1.0)]]
        );
    }

    #[test]
    fn a_selection_is_mixed_into_one_track() {
        let chosen = selection(&[1, 3], &[0.5, 1.0]);
        assert_eq!(
            audio_layout(4, false, Some(&chosen)),
            vec![vec![(1, 0.5), (3, 1.0)]]
        );
    }

    #[test]
    fn a_selection_keeps_each_chosen_track_on_request() {
        let chosen = selection(&[0, 2], &[1.0, 0.25]);
        assert_eq!(
            audio_layout(4, true, Some(&chosen)),
            vec![vec![(0, 1.0)], vec![(2, 0.25)]]
        );
    }

    #[test]
    fn muting_every_track_leaves_no_audio() {
        let chosen = selection(&[], &[]);
        assert_eq!(audio_layout(4, false, Some(&chosen)), Vec::<Output>::new());
        assert_eq!(audio_layout(4, true, Some(&chosen)), Vec::<Output>::new());
    }

    #[test]
    fn a_selection_ignores_unknown_and_repeated_tracks_and_bounds_gains() {
        let chosen = selection(&[2, 9, 2, 0], &[3.0, 1.0, 0.5, f32::NAN]);
        assert_eq!(
            audio_layout(3, true, Some(&chosen)),
            vec![vec![(0, 1.0)], vec![(2, 1.0)]]
        );
    }
}

#[cfg(test)]
mod file_tests {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::AtomicBool;

    use rsmpeg::ffi;

    use super::AudioSelection;
    use crate::config::VideoCodec;
    use crate::encode::EncoderInfo;
    use crate::error::Result;
    use crate::library::compress::{
        AudioPlan, CompressCodec, CompressRequest, SourceInfo, compress, plan, probe_source,
    };
    use crate::library::export::{decoder, file_tests::write_source, frames, interleaved};
    use crate::library::media::open_input;

    fn svt() -> [EncoderInfo; 1] {
        [EncoderInfo {
            name: "libsvtav1".into(),
            description: String::new(),
            codec: VideoCodec::Av1,
            hardware: false,
            failure: None,
        }]
    }

    fn scratch(name: &str) -> Result<PathBuf> {
        let dir = std::env::temp_dir().join(format!(
            "palaclips-compress-audio-{name}-{}",
            std::process::id()
        ));
        std::fs::remove_dir_all(&dir).ok();
        std::fs::create_dir_all(&dir)?;
        write_source(&dir.join("source.mp4"), 3);
        Ok(dir)
    }

    fn compressed(
        dir: &Path,
        name: &str,
        target: u64,
        all_tracks: bool,
        audio: AudioSelection,
    ) -> Result<SourceInfo> {
        let input = dir.join("source.mp4");
        let info = probe_source(&input)?;
        let plan = plan(
            &info,
            target,
            CompressCodec::Av1,
            AudioPlan {
                all_tracks,
                selection: Some(&audio),
                kbps: None,
            },
            info.duration_secs,
        )?;
        let request = CompressRequest {
            source: input,
            output: dir.join(name),
            target_bytes: target,
            codec: CompressCodec::Av1,
            all_tracks,
            audio: Some(audio),
            audio_kbps: None,
            audio_codec: crate::config::AudioCodec::default(),
            start_secs: 0.0,
            end_secs: None,
            plan,
        };
        compress(&request, &svt(), &mut |_| {}, &AtomicBool::new(false))?;
        probe_source(&request.output)
    }

    fn level(path: &Path) -> Result<f64> {
        let mut input = open_input(path)?;
        let (index, parameters, base) = input
            .streams()
            .iter()
            .enumerate()
            .find(|(_, stream)| stream.codecpar().codec_type == ffi::AVMEDIA_TYPE_AUDIO)
            .map(|(index, stream)| (index, stream.codecpar().clone(), stream.time_base))
            .expect("audio stream");
        let mut context = decoder(&parameters, base)?;
        let mut resampler = None;
        let mut samples = Vec::new();
        while let Some(packet) = input
            .read_packet()
            .map_err(super::super::export::ffmpeg_error)?
        {
            if packet.stream_index as usize != index {
                continue;
            }
            for frame in frames(&mut context, Some(&packet))? {
                samples.extend(interleaved(&frame, &mut resampler)?);
            }
        }
        let middle = &samples[samples.len() / 4..samples.len() * 3 / 4];
        let energy: f64 = middle.iter().map(|sample| f64::from(*sample).powi(2)).sum();
        Ok((energy / middle.len().max(1) as f64).sqrt())
    }

    #[test]
    fn a_compressed_clip_mixes_the_chosen_tracks_at_their_volume() -> Result<()> {
        let dir = scratch("mix")?;
        let quiet = AudioSelection {
            tracks: vec![1],
            gains: vec![0.5],
        };
        let alone = compressed(&dir, "alone.mp4", 200_000, false, quiet)?;
        assert_eq!(alone.audio_tracks, ["Discord"]);
        let both = AudioSelection {
            tracks: vec![0, 1],
            gains: vec![1.0, 1.0],
        };
        let mixed = compressed(&dir, "mixed.mp4", 200_000, false, both)?;
        assert_eq!(mixed.audio_tracks, ["Mix"]);
        let quiet_level = level(&dir.join("alone.mp4"))?;
        let mixed_level = level(&dir.join("mixed.mp4"))?;
        assert!(
            mixed_level > quiet_level * 3.0,
            "{quiet_level} {mixed_level}"
        );
        std::fs::remove_dir_all(&dir).ok();
        Ok(())
    }

    #[test]
    fn a_compressed_clip_drops_muted_tracks_even_under_its_target() -> Result<()> {
        let dir = scratch("drop")?;
        let kept = AudioSelection {
            tracks: vec![1],
            gains: vec![1.0],
        };
        let out = compressed(&dir, "kept.mp4", 500_000_000, true, kept)?;
        assert_eq!(out.audio_tracks, ["Discord"]);
        std::fs::remove_dir_all(&dir).ok();
        Ok(())
    }

    #[test]
    fn a_compressed_clip_with_every_track_muted_has_no_audio() -> Result<()> {
        let dir = scratch("silent")?;
        let none = AudioSelection {
            tracks: Vec::new(),
            gains: Vec::new(),
        };
        let out = compressed(&dir, "silent.mp4", 200_000, false, none)?;
        assert!(out.audio_tracks.is_empty(), "{:?}", out.audio_tracks);
        assert!(out.duration_secs > 2.5, "{}", out.duration_secs);
        std::fs::remove_dir_all(&dir).ok();
        Ok(())
    }
}

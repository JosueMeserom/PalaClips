use std::collections::VecDeque;
use std::path::Path;

use rsmpeg::avcodec::{AVCodecContext, AVCodecParameters, AVPacket};
use rsmpeg::avformat::AVFormatContextInput;
use rsmpeg::avutil::AVRational;
use rsmpeg::ffi;
use rsmpeg::swresample::SwrContext;

use super::state::frame_at;
use crate::decode::{decoder, ffmpeg_error, frames, interleaved, open_input, seconds, timestamp};
use crate::error::{EngineError, Result};

#[derive(Debug)]
pub enum Item {
    Image(AVPacket),
    Sound {
        track: usize,
        first: i64,
        samples: Vec<f32>,
    },
    End,
}

#[derive(Debug, Clone)]
pub struct VideoStream {
    pub parameters: AVCodecParameters,
    pub time_base: AVRational,
}

struct Track {
    stream: usize,
    time_base: AVRational,
    decoder: AVCodecContext,
    resampler: Option<SwrContext>,
    unreadable: u64,
}

impl Track {
    fn decode(&mut self, packet: Option<&AVPacket>) -> Result<Vec<(i64, Vec<f32>)>> {
        frames(&mut self.decoder, packet)?
            .iter()
            .map(|frame| {
                let first = frame_at(seconds(frame.best_effort_timestamp, self.time_base));
                Ok((first, interleaved(frame, &mut self.resampler)?))
            })
            .collect()
    }
}

pub struct Reader {
    input: AVFormatContextInput,
    video_index: usize,
    video: VideoStream,
    tracks: Vec<Track>,
    ready: VecDeque<Item>,
}

impl std::fmt::Debug for Reader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Reader")
            .field("tracks", &self.tracks.len())
            .field("ready", &self.ready.len())
            .finish_non_exhaustive()
    }
}

impl Reader {
    pub fn open(path: &Path) -> Result<Self> {
        if !path.exists() {
            return Err(EngineError::FileMissing);
        }
        let input = open_input(path)?;
        let mut video = None;
        let mut tracks = Vec::new();
        for (index, stream) in input.streams().iter().enumerate() {
            let parameters = stream.codecpar();
            match parameters.codec_type {
                ffi::AVMEDIA_TYPE_VIDEO if video.is_none() => {
                    video = Some((
                        index,
                        VideoStream {
                            parameters: parameters.clone(),
                            time_base: stream.time_base,
                        },
                    ));
                }
                ffi::AVMEDIA_TYPE_AUDIO => tracks.push(Track {
                    stream: index,
                    time_base: stream.time_base,
                    decoder: decoder(&parameters, stream.time_base)?,
                    resampler: None,
                    unreadable: 0,
                }),
                _ => {}
            }
        }
        let (video_index, video) = video.ok_or(EngineError::NotAVideo)?;
        Ok(Self {
            input,
            video_index,
            video,
            tracks,
            ready: VecDeque::new(),
        })
    }

    pub fn video(&self) -> &VideoStream {
        &self.video
    }

    pub fn track_count(&self) -> usize {
        self.tracks.len()
    }

    pub fn duration_secs(&self) -> f64 {
        self.input.duration.max(0) as f64 / f64::from(ffi::AV_TIME_BASE)
    }

    pub fn seek(&mut self, to: f64) -> Result<()> {
        self.input
            .seek(
                self.video_index as i32,
                timestamp(to.max(0.0), self.video.time_base),
                ffi::AVSEEK_FLAG_BACKWARD as i32,
            )
            .map_err(ffmpeg_error)?;
        self.ready.clear();
        for track in &mut self.tracks {
            track.decoder.flush_buffers();
            track.resampler = None;
        }
        Ok(())
    }

    pub fn read(&mut self) -> Result<Item> {
        loop {
            if let Some(item) = self.ready.pop_front() {
                return Ok(item);
            }
            let packet = self.input.read_packet().map_err(ffmpeg_error)?;
            let Some(packet) = packet else {
                for track in 0..self.tracks.len() {
                    self.decode(track, None);
                }
                self.ready.push_back(Item::End);
                continue;
            };
            let stream = packet.stream_index as usize;
            if stream == self.video_index {
                return Ok(Item::Image(packet));
            }
            if let Some(track) = self.tracks.iter().position(|track| track.stream == stream) {
                self.decode(track, Some(&packet));
            }
        }
    }

    fn decode(&mut self, index: usize, packet: Option<&AVPacket>) {
        let track = &mut self.tracks[index];
        match track.decode(packet) {
            Ok(heard) => self
                .ready
                .extend(heard.into_iter().map(|(first, samples)| Item::Sound {
                    track: index,
                    first,
                    samples,
                })),
            Err(error) => {
                track.unreadable += 1;
                if track.unreadable == 1 {
                    tracing::warn!(%error, track = index + 1, "son illisible, remplacé par du silence");
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::library::write_source;
    use crate::player::voices::{RATE, Voices};

    fn clip(name: &str, length: i32) -> PathBuf {
        let dir = std::env::temp_dir()
            .join("palaclips-player-tests")
            .join(format!("{name}-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        std::fs::create_dir_all(&dir).expect("scratch");
        let file = dir.join("source.mp4");
        write_source(&file, length);
        file
    }

    fn remove(file: &Path) {
        std::fs::remove_dir_all(file.parent().expect("parent")).ok();
    }

    #[test]
    fn one_reading_gives_every_image_and_the_sound_of_every_track() -> Result<()> {
        let file = clip("whole", 3);
        let mut reader = Reader::open(&file)?;
        assert_eq!(reader.track_count(), 2);
        assert!((reader.duration_secs() - 3.0).abs() < 0.1);
        let mut images = 0;
        let mut heard = [0usize; 2];
        loop {
            match reader.read()? {
                Item::Image(_) => images += 1,
                Item::Sound { track, samples, .. } => heard[track] += samples.len() / 2,
                Item::End => break,
            }
        }
        drop(reader);
        remove(&file);
        assert_eq!(images, 90);
        for frames in heard {
            assert!(frames.abs_diff(3 * RATE as usize) < 3_000, "{heard:?}");
        }
        Ok(())
    }

    #[test]
    fn a_seek_restarts_on_the_keyframe_before_and_the_sound_covers_the_position() -> Result<()> {
        let file = clip("seek", 5);
        let mut reader = Reader::open(&file)?;
        while !matches!(reader.read()?, Item::End) {}
        reader.seek(2.5)?;
        let position = (2.5 * f64::from(RATE)) as i64;
        let mut voices = Voices::new(&[1.0, 1.0]);
        voices.seek(position);
        let mut first_image = None;
        loop {
            match reader.read()? {
                Item::Image(packet) => {
                    first_image.get_or_insert((
                        seconds(packet.pts, reader.video().time_base),
                        packet.flags & ffi::AV_PKT_FLAG_KEY as i32 != 0,
                    ));
                }
                Item::Sound {
                    track,
                    first,
                    samples,
                } => voices.push(track, first, &samples),
                Item::End => break,
            }
        }
        drop(reader);
        remove(&file);
        assert_eq!(first_image, Some((2.0, true)));
        let mut out = vec![0.0; 9_600];
        assert_eq!(voices.read(&mut out), 4_800);
        assert!(out.iter().all(|sample| (sample - 0.4).abs() < 0.05));
        Ok(())
    }

    #[test]
    fn a_missing_file_is_an_error() {
        assert!(Reader::open(Path::new("Z:/absent/clip.mp4")).is_err());
    }

    #[test]
    fn a_damaged_sound_packet_does_not_stop_the_clip() -> Result<()> {
        let file = clip("damaged", 3);
        let mut reader = Reader::open(&file)?;
        let mut sounds = 0;
        let (position, size) = loop {
            let packet = reader.input.read_packet().map_err(ffmpeg_error)?;
            let packet = packet.expect("packet");
            if packet.stream_index as usize == reader.tracks[0].stream {
                sounds += 1;
                if sounds == 40 {
                    break (packet.pos as usize, packet.size as usize);
                }
            }
        };
        drop(reader);
        let mut bytes = std::fs::read(&file)?;
        bytes[position..position + size].fill(0xFF);
        std::fs::write(&file, bytes)?;
        let mut reader = Reader::open(&file)?;
        let mut heard = [0usize; 2];
        loop {
            match reader.read()? {
                Item::Sound { track, samples, .. } => heard[track] += samples.len() / 2,
                Item::Image(_) => {}
                Item::End => break,
            }
        }
        assert!(reader.tracks[0].unreadable > 0);
        assert_eq!(reader.tracks[1].unreadable, 0);
        drop(reader);
        remove(&file);
        assert!(
            heard[0] < heard[1] && heard[1] - heard[0] < 5_000,
            "{heard:?}"
        );
        Ok(())
    }

    #[test]
    fn a_file_without_images_is_refused() {
        let file = clip("sound-only", 1);
        let (rate, samples) = (8_000u32, vec![0u8; 8_000]);
        let mut wav = Vec::new();
        wav.extend(b"RIFF");
        wav.extend((36 + samples.len() as u32).to_le_bytes());
        wav.extend(b"WAVEfmt ");
        wav.extend(16u32.to_le_bytes());
        wav.extend([1u16, 1].map(u16::to_le_bytes).concat());
        wav.extend([rate, rate].map(u32::to_le_bytes).concat());
        wav.extend([1u16, 8].map(u16::to_le_bytes).concat());
        wav.extend(b"data");
        wav.extend((samples.len() as u32).to_le_bytes());
        wav.extend(samples);
        std::fs::write(&file, wav).expect("write");
        assert!(matches!(Reader::open(&file), Err(EngineError::NotAVideo)));
        std::fs::write(&file, "not a clip").expect("write");
        assert!(matches!(Reader::open(&file), Err(EngineError::Mux(_))));
        remove(&file);
    }
}

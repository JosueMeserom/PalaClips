use std::collections::VecDeque;
use std::path::Path;

use rsmpeg::avcodec::{AVCodecContext, AVCodecParameters, AVPacket};
use rsmpeg::avformat::AVFormatContextInput;
use rsmpeg::avutil::{AVFrame, AVRational};
use rsmpeg::ffi;
use rsmpeg::swresample::SwrContext;

use super::voices::RATE;
use crate::error::{EngineError, Result};
use crate::library::{decoder, frames, interleaved, open_input, seconds, timestamp};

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
    pub frame_rate: AVRational,
}

struct Track {
    stream: usize,
    time_base: AVRational,
    decoder: AVCodecContext,
    resampler: Option<SwrContext>,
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
                            frame_rate: stream.avg_frame_rate,
                        },
                    ));
                }
                ffi::AVMEDIA_TYPE_AUDIO => tracks.push(Track {
                    stream: index,
                    time_base: stream.time_base,
                    decoder: decoder(&parameters, stream.time_base)?,
                    resampler: None,
                }),
                _ => {}
            }
        }
        let (video_index, video) =
            video.ok_or_else(|| EngineError::Mux("aucune piste vidéo".into()))?;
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
            .map_err(|error| EngineError::Mux(error.to_string()))?;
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
            let packet = self
                .input
                .read_packet()
                .map_err(|error| EngineError::Mux(error.to_string()))?;
            let Some(packet) = packet else {
                for track in 0..self.tracks.len() {
                    self.decode(track, None)?;
                }
                self.ready.push_back(Item::End);
                continue;
            };
            let stream = packet.stream_index as usize;
            if stream == self.video_index {
                return Ok(Item::Image(packet));
            }
            if let Some(track) = self.tracks.iter().position(|track| track.stream == stream) {
                self.decode(track, Some(&packet))?;
            }
        }
    }

    fn decode(&mut self, index: usize, packet: Option<&AVPacket>) -> Result<()> {
        let track = &mut self.tracks[index];
        for frame in frames(&mut track.decoder, packet)? {
            let first = first_sample(&frame, track.time_base);
            let samples = interleaved(&frame, &mut track.resampler)?;
            self.ready.push_back(Item::Sound {
                track: index,
                first,
                samples,
            });
        }
        Ok(())
    }
}

fn first_sample(frame: &AVFrame, base: AVRational) -> i64 {
    (seconds(frame.best_effort_timestamp, base) * f64::from(RATE)).round() as i64
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::library::write_source;
    use crate::player::Voices;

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
}

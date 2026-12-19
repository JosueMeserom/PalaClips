use std::collections::VecDeque;

pub const RATE: u32 = 48_000;
pub const CHANNELS: usize = 2;

const RAMP_SECS: f32 = 0.015;
const SILENCE: f32 = 1e-4;
const JITTER_FRAMES: u64 = 240;
const LATE_TRACK_FRAMES: usize = 2 * RATE as usize;

#[derive(Debug)]
struct Voice {
    samples: VecDeque<f32>,
    started: bool,
    gain: f32,
    target: f32,
}

impl Voice {
    fn frames(&self) -> usize {
        self.samples.len() / CHANNELS
    }
}

#[derive(Debug)]
pub struct Voices {
    voices: Vec<Voice>,
    position: i64,
    reached: i64,
    ended: bool,
}

impl Voices {
    pub fn new(gains: &[f32]) -> Self {
        let voices = gains
            .iter()
            .map(|gain| Voice {
                samples: VecDeque::new(),
                started: false,
                gain: *gain,
                target: *gain,
            })
            .collect();
        Self {
            voices,
            position: 0,
            reached: 0,
            ended: false,
        }
    }

    pub fn position(&self) -> i64 {
        self.position
    }

    pub fn set_gains(&mut self, gains: &[f32]) {
        for (voice, gain) in self.voices.iter_mut().zip(gains) {
            voice.target = *gain;
        }
    }

    pub fn seek(&mut self, frame: i64) {
        self.position = frame;
        self.reached = frame;
        self.ended = false;
        for voice in &mut self.voices {
            voice.samples.clear();
            voice.started = false;
            voice.gain = voice.target;
        }
    }

    pub fn reach(&mut self, frame: i64) {
        self.reached = self.reached.max(frame);
    }

    pub fn end(&mut self, frame: i64) {
        self.reach(frame);
        self.ended = true;
    }

    pub fn push(&mut self, track: usize, first: i64, samples: &[f32]) {
        let Some(voice) = self.voices.get_mut(track) else {
            return;
        };
        let next = self.position + voice.frames() as i64;
        let first = if voice.started && first.abs_diff(next) <= JITTER_FRAMES {
            next
        } else {
            first
        };
        let known = ((next - first).max(0) as usize * CHANNELS).min(samples.len());
        let gap = (first - next).max(0) as usize * CHANNELS;
        voice.samples.extend(std::iter::repeat_n(0.0, gap));
        voice.samples.extend(&samples[known..]);
        voice.started |= known < samples.len();
    }

    pub fn buffered(&self) -> usize {
        let silent = (self.reached - self.position).max(0) as usize;
        let frames = || self.voices.iter().map(Voice::frames);
        let longest = frames().max().unwrap_or(0).max(silent);
        if self.ended {
            return longest;
        }
        frames()
            .min()
            .unwrap_or(silent)
            .max(longest.saturating_sub(LATE_TRACK_FRAMES))
    }

    pub fn finished(&self) -> bool {
        self.ended && self.buffered() == 0
    }

    pub fn read(&mut self, out: &mut [f32]) -> usize {
        out.fill(0.0);
        let frames = self.buffered().min(out.len() / CHANNELS);
        let step = 1.0 - (-1.0 / (RAMP_SECS * RATE as f32)).exp();
        for voice in &mut self.voices {
            let taken = voice.frames().min(frames) * CHANNELS;
            let mut samples = voice.samples.drain(..taken);
            for frame in out[..frames * CHANNELS].chunks_exact_mut(CHANNELS) {
                voice.gain += (voice.target - voice.gain) * step;
                if (voice.target - voice.gain).abs() < SILENCE {
                    voice.gain = voice.target;
                }
                for slot in frame {
                    *slot += samples.next().unwrap_or(0.0) * voice.gain;
                }
            }
        }
        for sample in &mut out[..frames * CHANNELS] {
            *sample = sample.clamp(-1.0, 1.0);
        }
        self.position += frames as i64;
        frames
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn played(voices: &mut Voices, frames: usize) -> Vec<f32> {
        let mut out = vec![9.0; frames * CHANNELS];
        let read = voices.read(&mut out);
        out.truncate(read * CHANNELS);
        out
    }

    #[test]
    fn tracks_add_up_with_their_gain_and_never_clip() {
        let mut voices = Voices::new(&[1.0, 0.5]);
        voices.push(0, 0, &[0.25, 0.25, 0.9, -0.9]);
        voices.push(1, 0, &[0.5, 0.5, 0.9, -0.9]);
        assert_eq!(played(&mut voices, 2), [0.5, 0.5, 1.0, -1.0]);
        assert_eq!(voices.position(), 2);
    }

    #[test]
    fn playback_waits_for_the_slowest_track_until_the_end_of_the_file() {
        let mut voices = Voices::new(&[1.0, 1.0]);
        voices.push(0, 0, &[0.5; 8]);
        assert_eq!(voices.buffered(), 0);
        voices.push(1, 0, &[0.25; 4]);
        assert_eq!(played(&mut voices, 8), [0.75; 4]);
        voices.end(0);
        assert!(!voices.finished());
        assert_eq!(played(&mut voices, 8), [0.5; 4]);
        assert!(voices.finished());
    }

    #[test]
    fn a_track_that_stops_before_the_others_does_not_stop_playback() {
        let late = LATE_TRACK_FRAMES;
        let mut voices = Voices::new(&[1.0, 1.0]);
        voices.push(0, 0, &vec![0.5; (late + 10) * CHANNELS]);
        voices.push(1, 0, &[0.25; 4]);
        assert_eq!(
            played(&mut voices, 20),
            [vec![0.75; 4], vec![0.5; 16]].concat()
        );
        voices.push(1, 1_010, &[0.25; 2]);
        let heard = played(&mut voices, 2_000);
        assert_eq!(heard.len(), 1_001 * CHANNELS);
        assert_eq!(heard[1_998..], [0.5, 0.5, 0.75, 0.75]);
    }

    #[test]
    fn a_clip_without_sound_is_silent_up_to_its_last_image() {
        let mut voices = Voices::new(&[]);
        assert_eq!(voices.buffered(), 0);
        voices.reach(4);
        assert_eq!(played(&mut voices, 3), [0.0; 6]);
        voices.end(6);
        assert_eq!(played(&mut voices, 10), [0.0; 6]);
        assert!(voices.finished());
    }

    #[test]
    fn what_is_missing_is_silent_in_the_output() {
        let mut voices = Voices::new(&[1.0]);
        voices.push(0, 0, &[0.5; 2]);
        let mut out = [9.0; 6];
        assert_eq!(voices.read(&mut out), 1);
        assert_eq!(out, [0.5, 0.5, 0.0, 0.0, 0.0, 0.0]);
    }

    #[test]
    fn a_hole_in_a_track_is_silent_and_keeps_the_rest_in_place() {
        let mut voices = Voices::new(&[1.0]);
        voices.push(0, 0, &[0.5; 2]);
        voices.push(0, 1_001, &[0.25; 2]);
        let heard = played(&mut voices, 2_000);
        assert_eq!(heard.len(), 1_002 * CHANNELS);
        assert_eq!(heard[..4], [0.5, 0.5, 0.0, 0.0]);
        assert_eq!(heard[2_000..], [0.0, 0.0, 0.25, 0.25]);
    }

    #[test]
    fn a_rounded_timestamp_leaves_no_hole_between_two_packets() {
        let mut voices = Voices::new(&[1.0]);
        voices.push(0, 0, &[0.5; 4]);
        voices.push(0, 3, &[0.5; 4]);
        voices.push(0, 3, &[0.5; 4]);
        assert_eq!(played(&mut voices, 10), [0.5; 12]);
    }

    #[test]
    fn after_a_seek_only_the_sound_from_the_new_position_is_heard() {
        let mut voices = Voices::new(&[1.0]);
        voices.push(0, 0, &[0.9; 20]);
        voices.seek(100);
        voices.push(0, 98, &[0.9, 0.9, 0.9, 0.9, 0.25, 0.25]);
        assert_eq!(played(&mut voices, 4), [0.25, 0.25]);
        assert_eq!(voices.position(), 101);
    }

    #[test]
    fn a_muted_track_fades_out_without_a_step() {
        let mut voices = Voices::new(&[1.0]);
        voices.push(0, 0, &vec![1.0; RATE as usize / 2 * CHANNELS]);
        played(&mut voices, 10);
        voices.set_gains(&[0.0]);
        let heard = played(&mut voices, RATE as usize / 4);
        let steepest = heard
            .chunks_exact(CHANNELS)
            .map(|frame| frame[0])
            .collect::<Vec<_>>()
            .windows(2)
            .map(|pair| (pair[0] - pair[1]).abs())
            .fold(0.0, f32::max);
        assert!(heard[0] > 0.99, "{}", heard[0]);
        assert!(steepest < 0.002, "{steepest}");
        assert_eq!(heard.last(), Some(&0.0));
    }

    #[test]
    fn a_track_muted_during_a_seek_is_silent_at_once() {
        let mut voices = Voices::new(&[1.0]);
        voices.set_gains(&[0.0]);
        voices.seek(0);
        voices.push(0, 0, &[1.0; 4]);
        assert_eq!(played(&mut voices, 2), [0.0; 4]);
    }
}

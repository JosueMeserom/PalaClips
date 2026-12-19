use std::collections::VecDeque;

use parking_lot::{Condvar, Mutex, MutexGuard};
use rsmpeg::avcodec::AVPacket;

use super::reader::VideoStream;
use super::voices::{RATE, Voices};
use crate::clock::Hns;
use crate::error::EngineError;

const SOUND_AHEAD: usize = RATE as usize / 2;
const IMAGES_AHEAD: usize = 8;
const MAX_WAITING_BYTES: usize = 96 * 1024 * 1024;

#[derive(Debug)]
pub enum Event {
    Opened { duration_secs: f64, tracks: usize },
    Shown { at_secs: f64 },
    Ended,
    Failed(EngineError),
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) struct Clock {
    pub(super) secs: f64,
    pub(super) at: Hns,
    pub(super) limit: f64,
    pub(super) running: bool,
}

impl Clock {
    pub(super) fn stopped(secs: f64) -> Self {
        Self {
            secs,
            limit: secs,
            ..Self::default()
        }
    }

    pub(super) fn position(&self, now: Hns) -> f64 {
        if self.running {
            let elapsed = (now - self.at).as_secs_f64().max(0.0);
            (self.secs + elapsed).min(self.limit)
        } else {
            self.secs
        }
    }
}

pub(super) struct State {
    pub(super) generation: u64,
    pub(super) playing: bool,
    pub(super) primed: bool,
    pub(super) ended: bool,
    pub(super) closing: bool,
    pub(super) redraw: bool,
    pub(super) gains: Vec<f32>,
    pub(super) voices: Voices,
    pub(super) video: Option<VideoStream>,
    pub(super) packets: VecDeque<AVPacket>,
    pub(super) waiting_bytes: usize,
    pub(super) read_all: bool,
    pub(super) clock: Clock,
}

impl State {
    pub(super) fn new(gains: &[f32], start: f64) -> Self {
        let mut state = Self {
            generation: 0,
            playing: false,
            primed: false,
            ended: false,
            closing: false,
            redraw: false,
            gains: gains.to_vec(),
            voices: Voices::new(&[]),
            video: None,
            packets: VecDeque::new(),
            waiting_bytes: 0,
            read_all: false,
            clock: Clock::default(),
        };
        state.seek(start);
        state
    }

    pub(super) fn opened(&mut self, video: VideoStream, tracks: usize) {
        self.gains.resize(tracks, 0.0);
        let position = self.voices.position();
        self.voices = Voices::new(&self.gains);
        self.voices.seek(position);
        self.video = Some(video);
    }

    pub(super) fn seek(&mut self, secs: f64) {
        let secs = secs.max(0.0);
        self.generation += 1;
        self.primed = false;
        self.ended = false;
        self.read_all = false;
        self.packets.clear();
        self.waiting_bytes = 0;
        self.voices.seek(frame_at(secs));
        self.clock = Clock::stopped(secs);
    }

    pub(super) fn set_gains(&mut self, gains: &[f32]) {
        for (known, gain) in self.gains.iter_mut().zip(gains) {
            *known = *gain;
        }
        self.voices.set_gains(&self.gains);
    }

    pub(super) fn wants_reading(&self) -> bool {
        !self.read_all
            && self.waiting_bytes < MAX_WAITING_BYTES
            && (self.voices.buffered() < SOUND_AHEAD || self.packets.len() < IMAGES_AHEAD)
    }

    pub(super) fn push_packet(&mut self, packet: AVPacket) {
        self.waiting_bytes += packet.size.max(0) as usize;
        self.packets.push_back(packet);
    }

    pub(super) fn pop_packet(&mut self) -> Option<AVPacket> {
        let packet = self.packets.pop_front()?;
        self.waiting_bytes -= packet.size.max(0) as usize;
        Some(packet)
    }
}

pub(super) struct Shared {
    state: Mutex<State>,
    changed: Condvar,
    on_event: Box<dyn Fn(Event) + Send + Sync>,
}

impl Shared {
    pub(super) fn new(state: State, on_event: Box<dyn Fn(Event) + Send + Sync>) -> Self {
        Self {
            state: Mutex::new(state),
            changed: Condvar::new(),
            on_event,
        }
    }

    pub(super) fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock()
    }

    pub(super) fn update<T>(&self, change: impl FnOnce(&mut State) -> T) -> T {
        let result = change(&mut self.lock());
        self.notify();
        result
    }

    pub(super) fn notify(&self) {
        self.changed.notify_all();
    }

    pub(super) fn wait(&self, state: &mut MutexGuard<'_, State>) {
        self.changed.wait(state);
    }

    pub(super) fn emit(&self, event: Event) {
        (self.on_event)(event);
    }
}

pub(super) fn frame_at(secs: f64) -> i64 {
    (secs * f64::from(RATE)).round() as i64
}

pub(super) fn secs_at(frame: i64) -> f64 {
    frame as f64 / f64::from(RATE)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_clock_follows_the_sound_and_stops_at_what_was_written() {
        let clock = Clock {
            secs: 2.0,
            at: Hns::from_millis(100),
            limit: 2.04,
            running: true,
        };
        assert_eq!(clock.position(Hns::from_millis(90)), 2.0);
        assert!((clock.position(Hns::from_millis(110)) - 2.01).abs() < 1e-9);
        assert_eq!(clock.position(Hns::from_millis(900)), 2.04);
        assert_eq!(Clock::stopped(3.0).position(Hns::from_millis(900)), 3.0);
    }

    #[test]
    fn reading_stops_once_enough_is_waiting_and_starts_again_after_a_seek() {
        let mut state = State::new(&[], 0.0);
        for _ in 0..IMAGES_AHEAD {
            state.push_packet(AVPacket::new());
        }
        assert!(state.wants_reading());
        state.voices.reach(SOUND_AHEAD as i64);
        assert!(!state.wants_reading());
        state.seek(10.0);
        assert!(state.wants_reading());
        assert!(state.packets.is_empty());
        state.waiting_bytes = MAX_WAITING_BYTES;
        assert!(!state.wants_reading());
    }

    #[test]
    fn a_track_without_a_chosen_gain_stays_silent() {
        let mut state = State::new(&[0.5], 1.0);
        state.gains.resize(3, 0.0);
        state.set_gains(&[1.0, 0.25]);
        assert_eq!(state.gains, [1.0, 0.25, 0.0]);
    }
}

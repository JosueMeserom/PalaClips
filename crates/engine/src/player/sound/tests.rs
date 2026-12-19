use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use crossbeam_channel::{Receiver, unbounded};
use rsmpeg::avcodec::AVCodecParameters;
use rsmpeg::avutil::ra;

use super::*;
use crate::player::reader::VideoStream;

const CHUNK: usize = 480;

#[derive(Default)]
struct Log {
    heard: Vec<f32>,
    opened: usize,
    changed: bool,
    absent: bool,
    stuck: bool,
    unplugged: bool,
    stop_fails: bool,
}

struct Tape {
    log: Rc<RefCell<Log>>,
    written: usize,
    played: usize,
}

impl Output for Tape {
    fn wait(&mut self) {}

    fn available(&mut self) -> Result<usize> {
        Ok(CHUNK - (self.written - self.played))
    }

    fn write(&mut self, samples: &[f32]) -> Result<()> {
        if self.log.borrow().unplugged {
            return Err(EngineError::Audio("débranché".into()));
        }
        self.log.borrow_mut().heard.extend(samples);
        self.written += samples.len() / CHANNELS;
        if !self.log.borrow().stuck {
            self.played = self.written;
        }
        Ok(())
    }

    fn start(&mut self) -> Result<()> {
        Ok(())
    }

    fn stop(&mut self) -> Result<()> {
        if self.log.borrow().stop_fails {
            return Err(EngineError::Audio("débranché".into()));
        }
        Ok(())
    }

    fn reset(&mut self) -> Result<()> {
        (self.written, self.played) = (0, 0);
        Ok(())
    }

    fn heard(&mut self) -> Result<Heard> {
        Ok(Heard {
            secs: secs_at(self.played as i64),
            at: Hns::now(),
        })
    }
}

struct Tapes(Rc<RefCell<Log>>);

impl Outputs for Tapes {
    fn open(&mut self) -> Result<Box<dyn Output>> {
        let mut log = self.0.borrow_mut();
        if log.absent {
            return Err(EngineError::Audio("occupée".into()));
        }
        log.opened += 1;
        Ok(Box::new(Tape {
            log: self.0.clone(),
            written: 0,
            played: 0,
        }))
    }

    fn changed(&mut self) -> bool {
        std::mem::take(&mut self.0.borrow_mut().changed)
    }
}

fn playing(tracks: &[(f32, Vec<f32>)]) -> (Shared, Receiver<Event>) {
    let gains: Vec<f32> = tracks.iter().map(|(gain, _)| *gain).collect();
    let mut state = State::new(&gains, 0.0);
    let video = VideoStream {
        parameters: AVCodecParameters::new(),
        time_base: ra(1, 30),
    };
    state.opened(video, tracks.len(), 2.0);
    for (track, (_, samples)) in tracks.iter().enumerate() {
        state.voices.push(track, 0, samples);
    }
    state.primed = true;
    state.playing = true;
    let (sender, events) = unbounded();
    let on_event = move |event| {
        let _ = sender.send(event);
    };
    let shared = Shared::new(Path::new("clip.mp4"), state, Box::new(on_event));
    (shared, events)
}

fn numbered() -> Vec<f32> {
    (0..RATE as usize * CHANNELS)
        .map(|index| index as f32 / 200_000.0)
        .collect()
}

fn steps(booth: &mut Booth<'_>, count: usize) {
    for _ in 0..count {
        assert!(booth.step());
    }
}

fn stall(booth: &mut Booth<'_>) {
    steps(booth, 1);
    std::thread::sleep(STALLED + Duration::from_millis(20));
    steps(booth, 1);
}

#[test]
fn a_pause_neither_repeats_nor_loses_any_sound() {
    let (shared, _events) = playing(&[(1.0, numbered())]);
    let log = Rc::new(RefCell::new(Log::default()));
    let mut outputs = Tapes(log.clone());
    let mut booth = Booth::new(&shared, &mut outputs);
    steps(&mut booth, 1 + 5);
    shared.update(|state| state.playing = false);
    steps(&mut booth, 1);
    let paused = shared.lock().clock;
    assert_eq!((paused.secs, paused.running), (secs_at(2_400), false));
    assert!(next(&shared.lock(), &booth.deck).is_none());
    shared.update(|state| state.playing = true);
    steps(&mut booth, 5);
    assert_eq!(log.borrow().heard, numbered()[..4_800 * CHANNELS]);
}

#[test]
fn a_seek_during_a_pause_stays_paused_at_the_new_position() {
    let (shared, _events) = playing(&[(1.0, numbered())]);
    let mut outputs = Tapes(Rc::default());
    let mut booth = Booth::new(&shared, &mut outputs);
    steps(&mut booth, 3);
    shared.update(|state| state.playing = false);
    steps(&mut booth, 1);
    shared.update(|state| {
        state.seek(1.5);
        state.primed = true;
        state.read_all = true;
    });
    steps(&mut booth, 1);
    assert!(next(&shared.lock(), &booth.deck).is_none());
    assert_eq!(shared.lock().clock, Clock::stopped(1.5));
    assert_eq!(booth.deck.origin, 72_000);
}

#[test]
fn the_chosen_gains_are_heard_during_playback() {
    let tone = vec![0.2; RATE as usize * CHANNELS];
    let (shared, _events) = playing(&[(1.0, tone.clone()), (0.0, tone)]);
    let log = Rc::new(RefCell::new(Log::default()));
    let mut outputs = Tapes(log.clone());
    let mut booth = Booth::new(&shared, &mut outputs);
    steps(&mut booth, 1);
    for (gains, expected) in [([1.0, 0.0], 0.2), ([1.0, 1.0], 0.4), ([1.0, 0.0], 0.2)] {
        shared.update(|state| state.set_gains(&gains));
        steps(&mut booth, 20);
        let last = log.borrow().heard.last().copied().unwrap_or_default();
        assert!((last - expected).abs() < 1e-3, "{gains:?}: {last}");
    }
}

#[test]
fn another_default_output_continues_where_the_sound_was() {
    let (shared, events) = playing(&[(1.0, numbered())]);
    let log = Rc::new(RefCell::new(Log::default()));
    let mut outputs = Tapes(log.clone());
    let mut booth = Booth::new(&shared, &mut outputs);
    steps(&mut booth, 1 + 3);
    log.borrow_mut().changed = true;
    steps(&mut booth, 1 + 3);
    assert_eq!(log.borrow().opened, 2);
    assert_eq!(log.borrow().heard, numbered()[..6 * CHUNK * CHANNELS]);
    assert!(events.try_recv().is_err());
}

#[test]
fn an_output_changed_during_a_pause_is_used_from_the_first_sound() {
    let (shared, _events) = playing(&[(1.0, numbered())]);
    let log = Rc::new(RefCell::new(Log::default()));
    let mut outputs = Tapes(log.clone());
    let mut booth = Booth::new(&shared, &mut outputs);
    steps(&mut booth, 1 + 3);
    shared.update(|state| state.playing = false);
    steps(&mut booth, 1);
    log.borrow_mut().changed = true;
    shared.update(|state| state.playing = true);
    steps(&mut booth, 1);
    assert_eq!(log.borrow().opened, 2);
    assert_eq!(log.borrow().heard.len(), 3 * CHUNK * CHANNELS);
}

#[test]
fn nothing_moves_once_the_player_has_failed() {
    let (shared, events) = playing(&[(1.0, numbered())]);
    let log = Rc::new(RefCell::new(Log::default()));
    let mut outputs = Tapes(log.clone());
    let mut booth = Booth::new(&shared, &mut outputs);
    steps(&mut booth, 1 + 3);
    shared.fail(EngineError::Encoder("écran perdu".into()));
    let stopped = shared.lock().clock;
    assert!(!stopped.running);
    booth.deck.publish(&shared).expect("publish");
    booth.deck.finish(&shared).expect("finish");
    log.borrow_mut().absent = true;
    booth.change_output();
    assert_eq!(shared.lock().clock, stopped);
    assert!(matches!(events.try_recv(), Ok(Event::Failed(_))));
    assert!(events.try_recv().is_err());
    assert!(!booth.step());
}

#[test]
fn an_output_lost_during_a_pause_leaves_the_clock_stopped() {
    let (shared, _events) = playing(&[(1.0, numbered())]);
    let log = Rc::new(RefCell::new(Log::default()));
    let mut outputs = Tapes(log.clone());
    let mut booth = Booth::new(&shared, &mut outputs);
    steps(&mut booth, 1 + 3);
    log.borrow_mut().stop_fails = true;
    shared.update(|state| state.playing = false);
    steps(&mut booth, 1);
    assert_eq!(log.borrow().opened, 2);
    assert!(!shared.lock().clock.running);
    assert!(next(&shared.lock(), &booth.deck).is_none());
}

#[test]
fn outputs_that_take_no_more_sound_end_in_silence() {
    let (shared, events) = playing(&[(1.0, numbered())]);
    let log = Rc::new(RefCell::new(Log::default()));
    let mut outputs = Tapes(log.clone());
    let mut booth = Booth::new(&shared, &mut outputs);
    steps(&mut booth, 1 + 3);
    log.borrow_mut().stuck = true;
    for opened in [2, 2] {
        stall(&mut booth);
        assert_eq!(log.borrow().opened, opened);
    }
    assert!(matches!(events.try_recv(), Ok(Event::Audible(false))));
    let before = shared.lock().clock.limit;
    steps(&mut booth, 3);
    assert!(shared.lock().clock.limit > before);
    assert!(booth.retry_at.is_none());
    log.borrow_mut().changed = true;
    steps(&mut booth, 2);
    assert_eq!(log.borrow().opened, 3);
    assert!(events.try_recv().is_err());
    log.borrow_mut().stuck = false;
    booth.deck.output.reset().expect("reset");
    steps(&mut booth, 1);
    assert!(matches!(events.try_recv(), Ok(Event::Audible(true))));
}

#[test]
fn an_output_lost_then_stuck_once_is_tried_again_later() {
    let (shared, events) = playing(&[(1.0, numbered())]);
    let log = Rc::new(RefCell::new(Log::default()));
    let mut outputs = Tapes(log.clone());
    let mut booth = Booth::new(&shared, &mut outputs);
    steps(&mut booth, 1 + 3);
    log.borrow_mut().unplugged = true;
    steps(&mut booth, 1);
    log.borrow_mut().unplugged = false;
    log.borrow_mut().stuck = true;
    stall(&mut booth);
    assert!(matches!(events.try_recv(), Ok(Event::Audible(false))));
    assert!(booth.retry_at.is_some());
}

#[test]
fn an_output_stuck_on_the_last_sounds_is_replaced() {
    let short = 400;
    let (shared, events) = playing(&[(1.0, numbered()[..short * CHANNELS].to_vec())]);
    shared.update(|state| {
        state.voices.end(short as i64);
        state.read_all = true;
    });
    let log = Rc::new(RefCell::new(Log {
        stuck: true,
        ..Log::default()
    }));
    let mut outputs = Tapes(log.clone());
    let mut booth = Booth::new(&shared, &mut outputs);
    steps(&mut booth, 1);
    stall(&mut booth);
    assert_eq!(log.borrow().opened, 2);
    steps(&mut booth, 1);
    assert!(matches!(events.try_recv(), Ok(Event::Ended)));
}

#[test]
fn waiting_for_the_file_is_not_a_stuck_output() {
    let (shared, _events) = playing(&[(1.0, numbered()[..CHUNK * CHANNELS].to_vec())]);
    shared.update(|state| state.read_all = true);
    let log = Rc::new(RefCell::new(Log::default()));
    let mut outputs = Tapes(log.clone());
    let mut booth = Booth::new(&shared, &mut outputs);
    steps(&mut booth, 1 + 1);
    stall(&mut booth);
    assert_eq!(log.borrow().opened, 1);
}

#[test]
fn an_output_lost_twice_in_a_row_is_tried_again_later() {
    let (shared, events) = playing(&[(1.0, numbered())]);
    let log = Rc::new(RefCell::new(Log::default()));
    let mut outputs = Tapes(log.clone());
    let mut booth = Booth::new(&shared, &mut outputs);
    steps(&mut booth, 1 + 3);
    log.borrow_mut().unplugged = true;
    steps(&mut booth, 2);
    assert_eq!(log.borrow().opened, 2);
    assert!(matches!(events.try_recv(), Ok(Event::Audible(false))));
    for _ in 0..2 {
        assert!(booth.retry_at.is_some());
        booth.retry_at = Some(Instant::now());
        steps(&mut booth, 2);
        assert!(events.try_recv().is_err());
    }
    log.borrow_mut().unplugged = false;
    booth.retry_at = Some(Instant::now());
    steps(&mut booth, 2);
    assert!(matches!(events.try_recv(), Ok(Event::Audible(true))));
}

#[test]
fn the_sound_comes_back_once_the_output_is_free_again() {
    let (shared, events) = playing(&[(1.0, numbered())]);
    let log = Rc::new(RefCell::new(Log {
        absent: true,
        ..Log::default()
    }));
    let mut outputs = Tapes(log.clone());
    let mut booth = Booth::new(&shared, &mut outputs);
    assert!(matches!(events.try_recv(), Ok(Event::Audible(false))));
    steps(&mut booth, 2);
    booth.retry_at = Some(Instant::now());
    steps(&mut booth, 1);
    assert!(events.try_recv().is_err());
    log.borrow_mut().absent = false;
    steps(&mut booth, 1);
    assert_eq!(log.borrow().opened, 0);
    booth.retry_at = Some(Instant::now());
    steps(&mut booth, 2);
    assert!(matches!(events.try_recv(), Ok(Event::Audible(true))));
    assert_eq!(log.borrow().opened, 1);
}

#[test]
fn the_clock_never_passes_what_was_written_and_ignores_an_old_position() {
    let (shared, _events) = playing(&[]);
    let mut deck = Deck::new(Box::new(Silence::default()), 0, 48_000);
    deck.written = 480;
    deck.running = true;
    let heard = |secs| Heard {
        secs,
        at: Hns::ZERO,
    };
    assert_eq!(deck.clock(heard(5.0)).secs, 1.01);
    assert!(!deck.clock(heard(0.0)).running);
    let before = shared.lock().clock;
    deck.publish(&shared).expect("publish");
    assert_eq!(shared.lock().clock, before);
}

#[test]
fn a_long_pause_is_not_a_stuck_output() {
    let (shared, _events) = playing(&[(1.0, numbered())]);
    let log = Rc::new(RefCell::new(Log::default()));
    let mut outputs = Tapes(log.clone());
    let mut booth = Booth::new(&shared, &mut outputs);
    steps(&mut booth, 1 + 3);
    shared.update(|state| state.playing = false);
    steps(&mut booth, 1);
    std::thread::sleep(STALLED + Duration::from_millis(20));
    log.borrow_mut().stuck = true;
    shared.update(|state| state.playing = true);
    steps(&mut booth, 1);
    assert_eq!(log.borrow().opened, 1);
}

#[test]
fn another_output_gets_its_own_second_chance() {
    let (shared, _events) = playing(&[(1.0, numbered())]);
    let log = Rc::new(RefCell::new(Log::default()));
    let mut outputs = Tapes(log.clone());
    let mut booth = Booth::new(&shared, &mut outputs);
    steps(&mut booth, 1 + 3);
    log.borrow_mut().stuck = true;
    stall(&mut booth);
    stall(&mut booth);
    assert!(booth.retry_at.is_none());
    log.borrow_mut().changed = true;
    steps(&mut booth, 1);
    stall(&mut booth);
    assert!(!booth.silent);
    assert_eq!(log.borrow().opened, 4);
}

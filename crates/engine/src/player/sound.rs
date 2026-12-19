use std::time::{Duration, Instant};

use super::output::{Heard, Output, Silence};
use super::state::{Clock, Event, Shared, State, secs_at};
use super::voices::{CHANNELS, RATE};
use crate::clock::Hns;
use crate::error::{EngineError, Result};

const START_FRAMES: usize = RATE as usize / 10;
const END_TOLERANCE_SECS: f64 = 0.005;
const REOPEN_PAUSE: Duration = Duration::from_secs(5);
const RETRY_PERIOD: Duration = Duration::from_secs(3);
const STALLED: Duration = Duration::from_secs(1);

pub(super) trait Outputs {
    fn open(&mut self) -> Result<Box<dyn Output>>;
    fn changed(&mut self) -> bool;
}

struct Deck {
    output: Box<dyn Output>,
    generation: u64,
    origin: i64,
    written: i64,
    running: bool,
    full_since: Option<Instant>,
    samples: Vec<f32>,
}

impl Deck {
    fn new(output: Box<dyn Output>, generation: u64, origin: i64) -> Self {
        Self {
            output,
            generation,
            origin,
            written: 0,
            running: false,
            full_since: None,
            samples: Vec::new(),
        }
    }

    fn clock(&self, heard: Heard) -> Clock {
        let start = secs_at(self.origin);
        let limit = secs_at(self.origin + self.written);
        Clock {
            secs: (start + heard.secs).min(limit),
            at: heard.at,
            limit,
            running: self.running && heard.secs > 0.0,
        }
    }

    fn rewind(&mut self, generation: u64, origin: i64) -> Result<()> {
        self.generation = generation;
        self.origin = origin;
        self.written = 0;
        self.full_since = None;
        if std::mem::take(&mut self.running) {
            self.output.stop()?;
        }
        self.output.reset()
    }

    fn pause(&mut self, shared: &Shared) -> Result<()> {
        self.running = false;
        self.full_since = None;
        self.output.stop()?;
        self.publish(shared)
    }

    fn publish(&mut self, shared: &Shared) -> Result<()> {
        let heard = self.output.heard()?;
        let clock = self.clock(heard);
        shared.update(|state| {
            if state.concerns(self.generation) {
                state.clock = clock;
            }
        });
        Ok(())
    }

    fn play(&mut self, shared: &Shared) -> Result<()> {
        let space = self.output.available()?;
        if space > 0 {
            self.full_since = None;
        } else if self.full_since.get_or_insert_with(Instant::now).elapsed() > STALLED {
            return Err(EngineError::Audio("la sortie ne prend plus de son".into()));
        }
        self.samples.resize(space * CHANNELS, 0.0);
        let read = shared.update(|state| {
            state.concerns(self.generation).then(|| {
                (
                    state.voices.read(&mut self.samples),
                    state.voices.finished(),
                )
            })
        });
        let Some((frames, finished)) = read else {
            return Ok(());
        };
        if frames > 0 {
            self.output.write(&self.samples[..frames * CHANNELS])?;
            self.written += frames as i64;
        }
        if !self.running {
            self.output.start()?;
            self.running = true;
        }
        self.publish(shared)?;
        if finished && self.drained(shared) {
            return self.finish(shared);
        }
        self.output.wait();
        Ok(())
    }

    fn drained(&self, shared: &Shared) -> bool {
        let clock = shared.lock().clock;
        clock.position(Hns::now()) >= clock.limit - END_TOLERANCE_SECS
    }

    fn finish(&mut self, shared: &Shared) -> Result<()> {
        self.running = false;
        let last = secs_at(self.origin + self.written);
        let ended = shared.update(|state| {
            let current = state.concerns(self.generation);
            if current {
                state.clock = Clock::stopped(last);
                state.playing = false;
                state.ended = true;
            }
            current
        });
        if ended {
            shared.emit(Event::Ended);
        }
        self.output.stop()
    }
}

enum Step {
    Close,
    Rewind(u64, i64),
    Pause,
    Play,
}

fn next(state: &State, deck: &Deck) -> Option<Step> {
    if state.over() {
        return Some(Step::Close);
    }
    if state.generation != deck.generation {
        return Some(Step::Rewind(state.generation, state.voices.position()));
    }
    let ready = deck.running || state.read_all || state.voices.buffered() >= START_FRAMES;
    match (state.playing && state.primed && ready, deck.running) {
        (true, _) => Some(Step::Play),
        (false, true) => Some(Step::Pause),
        (false, false) => None,
    }
}

fn wait_for_step(shared: &Shared, deck: &Deck) -> Step {
    let mut state = shared.lock();
    loop {
        match next(&state, deck) {
            Some(step) => return step,
            None => shared.wait(&mut state),
        }
    }
}

struct Booth<'a> {
    shared: &'a Shared,
    outputs: &'a mut dyn Outputs,
    deck: Deck,
    failed_at: Option<Instant>,
    retry_at: Option<Instant>,
}

impl<'a> Booth<'a> {
    fn new(shared: &'a Shared, outputs: &'a mut dyn Outputs) -> Self {
        let mut booth = Self {
            shared,
            outputs,
            deck: Deck::new(Box::new(Silence::default()), 0, 0),
            failed_at: None,
            retry_at: None,
        };
        booth.change_output(true);
        booth
    }

    fn step(&mut self) -> bool {
        let step = wait_for_step(self.shared, &self.deck);
        if matches!(step, Step::Play) && self.better_output_expected() {
            self.change_output(true);
            return true;
        }
        let done = match step {
            Step::Close => return false,
            Step::Rewind(generation, origin) => self.deck.rewind(generation, origin),
            Step::Pause => self.deck.pause(self.shared),
            Step::Play => self.deck.play(self.shared),
        };
        if let Err(error) = done {
            tracing::warn!(%error, "sortie audio perdue pendant la lecture");
            self.outputs.changed();
            let last = self.failed_at.replace(Instant::now());
            self.change_output(last.is_none_or(|at| at.elapsed() > REOPEN_PAUSE));
        }
        true
    }

    fn better_output_expected(&mut self) -> bool {
        self.outputs.changed() || self.retry_at.is_some_and(|at| at <= Instant::now())
    }

    fn change_output(&mut self, look_for_one: bool) {
        let found = if look_for_one {
            self.outputs
                .open()
                .inspect_err(
                    |error| tracing::warn!(%error, "aucune sortie audio, lecture sans son"),
                )
                .ok()
        } else {
            None
        };
        let (audible, was_audible) = (found.is_some(), self.retry_at.is_none());
        self.retry_at = (!audible).then(|| Instant::now() + RETRY_PERIOD);
        if audible != was_audible && !self.shared.lock().over() {
            self.shared.emit(Event::Audible(audible));
        }
        if !audible && !was_audible {
            return;
        }
        let generation = self.deck.generation;
        let origin = self.shared.update(|state| {
            if state.concerns(generation) {
                state.clock = Clock::stopped(state.clock.position(Hns::now()));
            }
            state.voices.position()
        });
        let output = found.unwrap_or_else(|| Box::new(Silence::default()));
        self.deck = Deck::new(output, generation, origin);
    }
}

pub(super) fn run(shared: &Shared, outputs: &mut dyn Outputs) {
    let mut booth = Booth::new(shared, outputs);
    while booth.step() {}
    if booth.deck.running
        && let Err(error) = booth.deck.output.stop()
    {
        tracing::debug!(%error, "arrêt de la sortie audio");
    }
}

#[cfg(test)]
mod tests {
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
        stop_fails: bool,
    }

    struct Tape {
        log: Rc<RefCell<Log>>,
        written: usize,
    }

    impl Output for Tape {
        fn wait(&mut self) {}

        fn available(&mut self) -> Result<usize> {
            Ok(if self.log.borrow().stuck { 0 } else { CHUNK })
        }

        fn write(&mut self, samples: &[f32]) -> Result<()> {
            self.log.borrow_mut().heard.extend(samples);
            self.written += samples.len() / CHANNELS;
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
            self.written = 0;
            Ok(())
        }

        fn heard(&mut self) -> Result<Heard> {
            Ok(Heard {
                secs: secs_at(self.written as i64),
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
        booth.change_output(true);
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
            steps(&mut booth, 1);
            std::thread::sleep(STALLED + Duration::from_millis(20));
            steps(&mut booth, 1);
            assert_eq!(log.borrow().opened, opened);
        }
        assert!(matches!(events.try_recv(), Ok(Event::Audible(false))));
        let before = shared.lock().clock.limit;
        steps(&mut booth, 3);
        assert!(shared.lock().clock.limit > before);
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
        steps(&mut booth, 1);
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
}

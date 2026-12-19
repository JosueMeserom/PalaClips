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
    heard_secs: f64,
    moved_at: Instant,
    stuck: bool,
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
            heard_secs: 0.0,
            moved_at: Instant::now(),
            stuck: false,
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
        self.heard_secs = 0.0;
        if std::mem::take(&mut self.running) {
            self.output.stop()?;
        }
        self.output.reset()
    }

    fn pause(&mut self, shared: &Shared) -> Result<()> {
        self.running = false;
        self.output.stop()?;
        self.publish(shared)
    }

    fn publish(&mut self, shared: &Shared) -> Result<()> {
        let heard = self.output.heard()?;
        self.notice(heard.secs);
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
            self.moved_at = Instant::now();
        }
        self.publish(shared)?;
        if finished && self.drained(shared) {
            return self.finish(shared);
        }
        if self.moved_at.elapsed() > STALLED {
            self.stuck = true;
            return Err(EngineError::Audio("la sortie ne prend plus de son".into()));
        }
        self.output.wait();
        Ok(())
    }

    fn notice(&mut self, heard: f64) {
        let all_heard = heard >= secs_at(self.written) - END_TOLERANCE_SECS;
        if all_heard || heard != self.heard_secs {
            self.heard_secs = heard;
            self.moved_at = Instant::now();
        }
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

#[derive(Clone, Copy)]
struct Loss {
    at: Instant,
    stuck: bool,
}

struct Booth<'a> {
    shared: &'a Shared,
    outputs: &'a mut dyn Outputs,
    deck: Deck,
    silent: bool,
    audible: bool,
    last_loss: Option<Loss>,
    retry_at: Option<Instant>,
}

impl<'a> Booth<'a> {
    fn new(shared: &'a Shared, outputs: &'a mut dyn Outputs) -> Self {
        let mut booth = Self {
            shared,
            outputs,
            deck: Deck::new(Box::new(Silence::default()), 0, 0),
            silent: true,
            audible: true,
            last_loss: None,
            retry_at: None,
        };
        booth.change_output();
        booth
    }

    fn step(&mut self) -> bool {
        let step = wait_for_step(self.shared, &self.deck);
        if matches!(step, Step::Play) && self.better_output_expected() {
            self.change_output();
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
            self.replace_lost_output();
        } else if !self.silent && self.shared.lock().clock.running {
            self.announce(true);
        }
        true
    }

    fn better_output_expected(&mut self) -> bool {
        if self.outputs.changed() {
            self.last_loss = None;
            return true;
        }
        self.retry_at.is_some_and(|at| at <= Instant::now())
    }

    fn replace_lost_output(&mut self) {
        let loss = Loss {
            at: Instant::now(),
            stuck: self.deck.stuck,
        };
        match self.last_loss.replace(loss) {
            Some(last) if last.at.elapsed() <= REOPEN_PAUSE => {
                // A stuck output opens fine, and trying it again would freeze the image each time.
                self.continue_in_silence(!(last.stuck && loss.stuck));
            }
            _ => {
                self.outputs.changed();
                self.change_output();
            }
        }
    }

    fn change_output(&mut self) {
        match self.outputs.open() {
            Ok(output) => {
                self.retry_at = None;
                self.silent = false;
                self.install(output);
            }
            Err(error) => {
                tracing::warn!(%error, "aucune sortie audio, lecture sans son");
                self.continue_in_silence(true);
            }
        }
    }

    fn continue_in_silence(&mut self, retry: bool) {
        self.retry_at = retry.then(|| Instant::now() + RETRY_PERIOD);
        if !std::mem::replace(&mut self.silent, true) {
            self.install(Box::new(Silence::default()));
        }
        self.announce(false);
    }

    fn announce(&mut self, audible: bool) {
        if audible != self.audible && !self.shared.lock().over() {
            self.audible = audible;
            self.shared.emit(Event::Audible(audible));
        }
    }

    fn install(&mut self, output: Box<dyn Output>) {
        let generation = self.deck.generation;
        let origin = self.shared.update(|state| {
            if state.concerns(generation) {
                state.clock = Clock::stopped(state.clock.position(Hns::now()));
            }
            state.voices.position()
        });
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
mod tests;

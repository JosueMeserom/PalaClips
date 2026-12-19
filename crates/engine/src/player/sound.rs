use std::time::{Duration, Instant};

use super::output::{Heard, Output};
use super::state::{Clock, Event, Shared, State, secs_at};
use super::voices::{CHANNELS, RATE};
use crate::clock::Hns;
use crate::error::Result;

const START_FRAMES: usize = RATE as usize / 10;
const END_TOLERANCE_SECS: f64 = 0.005;
const REOPEN_PAUSE: Duration = Duration::from_secs(1);

pub(super) trait Outputs {
    fn open(&mut self) -> Box<dyn Output>;
    fn silent(&mut self) -> Box<dyn Output>;
    fn changed(&mut self) -> bool;
}

struct Deck {
    output: Box<dyn Output>,
    generation: u64,
    origin: i64,
    written: i64,
    running: bool,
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
        let clock = self.clock(heard);
        shared.update(|state| {
            if state.generation == self.generation {
                state.clock = clock;
            }
        });
        Ok(())
    }

    fn play(&mut self, shared: &Shared) -> Result<()> {
        let space = self.output.available()?;
        self.samples.resize(space * CHANNELS, 0.0);
        let read = shared.update(|state| {
            (state.generation == self.generation).then(|| {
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
            let current = state.generation == self.generation;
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
    if state.closing {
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

pub(super) fn run(shared: &Shared, outputs: &mut dyn Outputs) {
    let mut deck = Deck::new(outputs.open(), 0, 0);
    let mut failed_at: Option<Instant> = None;
    loop {
        let done = match wait_for_step(shared, &deck) {
            Step::Close => break,
            Step::Rewind(generation, origin) => deck.rewind(generation, origin),
            Step::Pause => deck.pause(shared),
            Step::Play => deck.play(shared),
        };
        let replaced = match done {
            Err(error) => {
                tracing::warn!(%error, "sortie audio perdue pendant la lecture");
                let alone = failed_at.is_none_or(|at| at.elapsed() > REOPEN_PAUSE);
                failed_at = Some(Instant::now());
                Some(if alone {
                    outputs.open()
                } else {
                    outputs.silent()
                })
            }
            Ok(()) => outputs.changed().then(|| outputs.open()),
        };
        if let Some(output) = replaced {
            let origin = shared.lock().voices.position();
            deck = Deck::new(output, deck.generation, origin);
        }
    }
    if deck.running
        && let Err(error) = deck.output.stop()
    {
        tracing::debug!(%error, "arrêt de la sortie audio");
    }
}

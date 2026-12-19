use std::path::Path;

use super::reader::{Item, Reader};
use super::state::{Event, Shared, State, frame_at};
use crate::error::Result;
use crate::library::seconds;

pub(super) fn run(shared: &Shared, path: &Path) {
    if let Err(error) = open(shared, path).and_then(|reader| feed(shared, reader)) {
        shared.emit(Event::Failed(error));
    }
}

fn open(shared: &Shared, path: &Path) -> Result<Reader> {
    let reader = Reader::open(path)?;
    let (duration_secs, tracks) = (reader.duration_secs(), reader.track_count());
    shared.update(|state| state.opened(reader.video().clone(), tracks));
    shared.emit(Event::Opened {
        duration_secs,
        tracks,
    });
    Ok(reader)
}

fn feed(shared: &Shared, mut reader: Reader) -> Result<()> {
    let end = frame_at(reader.duration_secs());
    let base = reader.video().time_base;
    let mut generation = 0;
    loop {
        let mut state = shared.lock();
        while !state.closing && state.generation == generation && !state.wants_reading() {
            shared.wait(&mut state);
        }
        if state.closing {
            return Ok(());
        }
        let target = (state.generation != generation).then_some(state.clock.secs);
        generation = state.generation;
        drop(state);
        if let Some(target) = target {
            reader.seek(target)?;
        }
        let item = reader.read();
        let failure = shared.update(|state| {
            if state.generation != generation {
                return None;
            }
            match item {
                Ok(item) => {
                    store(state, item, end, |ts| frame_at(seconds(ts, base)));
                    None
                }
                Err(error) => {
                    state.voices.end(0);
                    state.read_all = true;
                    Some(error)
                }
            }
        });
        if let Some(error) = failure {
            shared.emit(Event::Failed(error));
        }
    }
}

fn store(state: &mut State, item: Item, end: i64, frame: impl Fn(i64) -> i64) {
    match item {
        Item::Image(packet) => {
            state.voices.reach(frame(packet.dts));
            state.push_packet(packet);
        }
        Item::Sound {
            track,
            first,
            samples,
        } => state.voices.push(track, first, &samples),
        Item::End => {
            state.voices.end(end);
            state.read_all = true;
        }
    }
}

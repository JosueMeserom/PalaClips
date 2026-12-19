use super::reader::{Item, Reader};
use super::state::{Event, Shared, State, frame_at};
use crate::decode::seconds;
use crate::error::Result;

pub(super) fn run(shared: &Shared) {
    match open(shared) {
        Ok(reader) => feed(shared, reader),
        Err(error) => shared.fail(error),
    }
}

fn open(shared: &Shared) -> Result<Reader> {
    let reader = Reader::open(shared.clip())?;
    let (duration_secs, tracks) = (reader.duration_secs(), reader.track_count());
    shared.update(|state| state.opened(reader.video().clone(), tracks, duration_secs));
    shared.emit(Event::Opened {
        duration_secs,
        tracks,
    });
    Ok(reader)
}

fn feed(shared: &Shared, mut reader: Reader) {
    let end = frame_at(reader.duration_secs());
    let base = reader.video().time_base;
    let mut generation = 0;
    loop {
        let mut state = shared.lock();
        while !state.over() && state.generation == generation && !state.wants_reading() {
            shared.wait(&mut state);
        }
        if state.over() {
            return;
        }
        let target = (state.generation != generation).then_some(state.clock.secs);
        generation = state.generation;
        drop(state);
        let sought = target.map_or(Ok(()), |target| reader.seek(target));
        match sought.and_then(|()| reader.read()) {
            Ok(item) => shared.update(|state| {
                if state.concerns(generation) {
                    store(state, item, end, |ts| frame_at(seconds(ts, base)));
                }
            }),
            Err(error) => shared.fail_during(generation, error),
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

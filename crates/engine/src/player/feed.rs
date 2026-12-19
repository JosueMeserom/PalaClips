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
        let read = sought.and_then(|()| reader.read());
        deliver(shared, generation, read, |state, item| {
            store(state, item, end, |ts| frame_at(seconds(ts, base)));
        });
    }
}

fn deliver(
    shared: &Shared,
    generation: u64,
    read: Result<Item>,
    store: impl FnOnce(&mut State, Item),
) {
    match read {
        Ok(item) => shared.update(|state| {
            if state.concerns(generation) {
                store(state, item);
            }
        }),
        Err(error) => shared.fail_during(generation, error),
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

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::error::EngineError;

    #[test]
    fn what_was_read_before_a_seek_is_dropped_even_an_error() {
        let shared = Shared::new(
            Path::new("clip.mp4"),
            State::new(&[], 0.0),
            Box::new(|_| {}),
        );
        let old = shared.lock().generation;
        shared.update(|state| state.seek(1.0));
        let unreadable = || Err(EngineError::Mux("illisible".into()));
        let store = |state: &mut State, _| state.read_all = true;
        deliver(&shared, old, unreadable(), store);
        deliver(&shared, old, Ok(Item::End), store);
        assert!(!shared.lock().over() && !shared.lock().read_all);
        deliver(&shared, old + 1, Ok(Item::End), store);
        assert!(shared.lock().read_all);
        deliver(&shared, old + 1, unreadable(), store);
        assert!(shared.lock().over());
    }
}

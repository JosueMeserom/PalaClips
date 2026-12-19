use std::time::Duration;

use parking_lot::MutexGuard;
use rsmpeg::avcodec::AVPacket;
use rsmpeg::avutil::AVFrame;
use rsmpeg::ffi;
use windows::Win32::Graphics::Direct3D11::ID3D11Device;

use super::backlog::Backlog;
use super::decoder::VideoDecoder;
use super::images::Images;
use super::painter::Painter;
use super::reader::VideoStream;
use super::screen::Screen;
use super::state::{Event, Shared, State};
use crate::clock::Hns;
use crate::encode::frame_texture;
use crate::error::{EngineError, Result};

const LONGEST_NAP: Duration = Duration::from_millis(5);

pub(super) struct Stage {
    pub(super) device: ID3D11Device,
    pub(super) hardware: bool,
    pub(super) screen: Box<dyn Screen>,
}

enum Step {
    Close,
    Restart(u64),
    Show,
    Decode(AVPacket),
    Drain,
    Nap(Duration),
    Idle,
}

fn next<T>(state: &mut State, generation: u64, images: &mut Images<T>) -> Step {
    if state.closing {
        return Step::Close;
    }
    if state.generation != generation {
        return Step::Restart(state.generation);
    }
    if std::mem::take(&mut state.redraw) {
        images.show_again();
    }
    let now = state.clock.position(Hns::now());
    images.advance(now);
    if images.unseen().is_some() && (state.primed || images.settled()) {
        return Step::Show;
    }
    if images.wants_more() {
        if let Some(packet) = state.pop_packet() {
            return Step::Decode(packet);
        }
        if state.read_all {
            return Step::Drain;
        }
    }
    if !state.clock.running {
        return Step::Idle;
    }
    let until_next = images.next_at().map_or(LONGEST_NAP, |at| {
        Duration::from_secs_f64((at - now).max(0.0))
    });
    Step::Nap(until_next.min(LONGEST_NAP))
}

struct Projector<'a> {
    shared: &'a Shared,
    stage: Stage,
    decoder: VideoDecoder,
    painter: Painter,
    backlog: Backlog,
    images: Images<AVFrame>,
    generation: u64,
}

pub(super) fn run(shared: &Shared, stage: impl FnOnce() -> Result<Stage>) {
    if let Err(error) = project(shared, stage) {
        shared.emit(Event::Failed(error));
    }
}

fn opened_video(shared: &Shared) -> Option<VideoStream> {
    let mut state = shared.lock();
    loop {
        if state.closing {
            return None;
        }
        if let Some(video) = &state.video {
            return Some(video.clone());
        }
        shared.wait(&mut state);
    }
}

fn project(shared: &Shared, stage: impl FnOnce() -> Result<Stage>) -> Result<()> {
    let Some(video) = opened_video(shared) else {
        return Ok(());
    };
    let stage = stage()?;
    let mut projector = Projector {
        shared,
        decoder: VideoDecoder::open(&video, stage.hardware.then_some(&stage.device))?,
        painter: Painter::new(&stage.device)?,
        backlog: Backlog::new(&stage.device)?,
        stage,
        images: Images::default(),
        generation: 0,
    };
    loop {
        let step = projector.step(&mut shared.lock());
        match step {
            Step::Close => return Ok(()),
            Step::Restart(generation) => {
                projector.decoder.flush();
                projector.images = Images::default();
                projector.generation = generation;
            }
            Step::Show => projector.show()?,
            Step::Decode(packet) => {
                shared.notify();
                projector.decode(&packet)?;
            }
            Step::Drain => projector.drain()?,
            Step::Nap(time) => std::thread::sleep(time),
            Step::Idle => {}
        }
    }
}

impl Projector<'_> {
    fn step(&mut self, state: &mut MutexGuard<'_, State>) -> Step {
        loop {
            match next(state, self.generation, &mut self.images) {
                Step::Idle => self.shared.wait(state),
                step => return step,
            }
        }
    }

    fn decode(&mut self, packet: &AVPacket) -> Result<()> {
        match self.decoder.decode(Some(packet)) {
            Ok(frames) => self.keep(frames)?,
            Err(error) => tracing::warn!(%error, "image illisible, passée"),
        }
        Ok(())
    }

    fn drain(&mut self) -> Result<()> {
        match self.decoder.decode(None) {
            Ok(frames) => self.keep(frames)?,
            Err(error) => tracing::warn!(%error, "dernières images illisibles"),
        }
        self.images.end();
        if self.images.is_empty() {
            self.shared.update(|state| state.primed = true);
            self.shared.emit(Event::Failed(EngineError::Mux(
                "aucune image lisible dans la vidéo".into(),
            )));
        }
        Ok(())
    }

    fn keep(&mut self, frames: Vec<AVFrame>) -> Result<()> {
        for frame in frames {
            if frame.format == ffi::AV_PIX_FMT_D3D11
                && let Some((texture, slice)) = frame_texture(&frame)
            {
                self.backlog.hold(texture, slice)?;
            }
            self.images.push(self.decoder.at(&frame), frame);
        }
        Ok(())
    }

    fn show(&mut self) -> Result<()> {
        let Some((at_secs, frame)) = self.images.unseen() else {
            return Ok(());
        };
        let at_secs = *at_secs;
        let target = self.stage.screen.target()?;
        self.painter.paint(frame, &target)?;
        drop(target);
        self.stage.screen.present()?;
        self.images.mark_shown();
        let first = self.shared.update(|state| {
            state.generation == self.generation && !std::mem::replace(&mut state.primed, true)
        });
        if first {
            self.shared.emit(Event::Shown { at_secs });
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paused_at(secs: f64) -> State {
        State::new(&[], secs)
    }

    #[test]
    fn a_seek_decodes_up_to_the_position_before_showing_anything() {
        let mut state = paused_at(1.0);
        let mut images = Images::default();
        state.push_packet(AVPacket::new());
        assert!(matches!(next(&mut state, 0, &mut images), Step::Restart(1)));
        images.push(0.5, ());
        assert!(matches!(next(&mut state, 1, &mut images), Step::Decode(_)));
        images.push(0.9, ());
        images.push(1.1, ());
        assert!(matches!(next(&mut state, 1, &mut images), Step::Show));
        assert_eq!(images.unseen().map(|(at, ())| *at), Some(0.9));
    }

    #[test]
    fn a_seek_past_the_last_image_shows_the_last_image() {
        let mut state = paused_at(9.0);
        let mut images = Images::default();
        images.push(1.0, ());
        state.read_all = true;
        assert!(matches!(next(&mut state, 1, &mut images), Step::Drain));
        images.end();
        assert!(matches!(next(&mut state, 1, &mut images), Step::Show));
    }

    #[test]
    fn a_paused_image_is_drawn_again_only_on_demand() {
        let mut state = paused_at(0.0);
        state.primed = true;
        let mut images = Images::default();
        images.push(0.0, ());
        images.mark_shown();
        assert!(matches!(next(&mut state, 1, &mut images), Step::Idle));
        state.redraw = true;
        assert!(matches!(next(&mut state, 1, &mut images), Step::Show));
        assert!(!state.redraw);
    }
}

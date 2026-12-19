use std::path::Path;
use std::sync::Arc;
use std::thread::JoinHandle;

use wasapi::initialize_mta;
use windows::Win32::Foundation::HWND;

use super::output::{DefaultOutputWatch, Output, Silence, Speaker};
use super::painter::has_video_processor;
use super::picture::Stage;
use super::screen::WindowScreen;
use super::sound::Outputs;
use super::state::{Event, Shared, State};
use super::{feed, picture, sound};
use crate::clock::Hns;
use crate::encode::create_playback_device;
use crate::error::{EngineError, Result};

pub struct Player {
    shared: Arc<Shared>,
    threads: Vec<JoinHandle<()>>,
}

impl std::fmt::Debug for Player {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Player").finish_non_exhaustive()
    }
}

impl Player {
    pub fn open(
        path: &Path,
        window: HWND,
        gains: &[f32],
        start_secs: f64,
        on_event: impl Fn(Event) + Send + Sync + 'static,
    ) -> Result<Self> {
        let window = window.0 as isize;
        let stage = move || {
            let device = create_playback_device()?;
            Ok(Stage {
                hardware: has_video_processor(&device),
                screen: Box::new(WindowScreen::new(&device, HWND(window as *mut _))?),
                device,
            })
        };
        let shared = Shared::new(State::new(gains, start_secs), Box::new(on_event));
        Self::start(path, shared, stage, WindowsOutputs::new)
    }

    fn start<O: Outputs + 'static>(
        path: &Path,
        shared: Shared,
        stage: impl FnOnce() -> Result<Stage> + Send + 'static,
        outputs: impl FnOnce() -> O + Send + 'static,
    ) -> Result<Self> {
        let mut player = Self {
            shared: Arc::new(shared),
            threads: Vec::new(),
        };
        let path = path.to_path_buf();
        player.spawn("player-file", move |shared| feed::run(shared, &path))?;
        player.spawn("player-image", move |shared| picture::run(shared, stage))?;
        player.spawn("player-sound", move |shared| {
            sound::run(shared, &mut outputs());
        })?;
        Ok(player)
    }

    fn spawn(&mut self, name: &str, work: impl FnOnce(&Shared) + Send + 'static) -> Result<()> {
        let shared = self.shared.clone();
        let thread = std::thread::Builder::new()
            .name(name.into())
            .spawn(move || work(&shared))
            .map_err(EngineError::Io)?;
        self.threads.push(thread);
        Ok(())
    }

    pub fn play(&self) {
        self.shared.update(|state| {
            if state.ended {
                state.seek(0.0);
            }
            state.playing = true;
        });
    }

    pub fn pause(&self) {
        self.shared.update(|state| state.playing = false);
    }

    pub fn seek(&self, secs: f64) {
        self.shared.update(|state| state.seek(secs));
    }

    pub fn set_gains(&self, gains: &[f32]) {
        self.shared.update(|state| state.set_gains(gains));
    }

    pub fn redraw(&self) {
        self.shared.update(|state| state.redraw = true);
    }

    pub fn playing(&self) -> bool {
        self.shared.lock().playing
    }

    pub fn position_secs(&self) -> f64 {
        self.shared.lock().clock.position(Hns::now())
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.shared.update(|state| state.closing = true);
        for thread in self.threads.drain(..) {
            if thread.join().is_err() {
                tracing::error!("un fil du lecteur s'est arrêté sur une erreur interne");
            }
        }
    }
}

struct WindowsOutputs {
    watch: Option<DefaultOutputWatch>,
}

impl WindowsOutputs {
    fn new() -> Self {
        let _ = initialize_mta();
        let watch = DefaultOutputWatch::new()
            .inspect_err(|error| tracing::warn!(%error, "changements de sortie audio non suivis"))
            .ok();
        Self { watch }
    }
}

impl Outputs for WindowsOutputs {
    fn open(&mut self) -> Box<dyn Output> {
        match Speaker::open() {
            Ok(speaker) => Box::new(speaker),
            Err(error) => {
                tracing::warn!(%error, "aucune sortie audio, lecture sans son");
                self.silent()
            }
        }
    }

    fn silent(&mut self) -> Box<dyn Output> {
        Box::new(Silence::default())
    }

    fn changed(&mut self) -> bool {
        self.watch
            .as_ref()
            .is_some_and(DefaultOutputWatch::take_change)
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::time::{Duration, Instant};

    use crossbeam_channel::{Receiver, unbounded};
    use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;
    use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;

    use super::*;
    use crate::encode::{Size, render_texture, warp_device};
    use crate::library::write_source;
    use crate::player::output::Heard;
    use crate::player::screen::Screen;

    const PATIENCE: Duration = Duration::from_secs(20);

    struct Offscreen(ID3D11Texture2D);

    impl Screen for Offscreen {
        fn target(&mut self) -> Result<ID3D11Texture2D> {
            Ok(self.0.clone())
        }

        fn present(&mut self) -> Result<()> {
            Ok(())
        }
    }

    #[derive(Default)]
    struct Unplugged {
        output: Silence,
        writes: usize,
    }

    impl Output for Unplugged {
        fn wait(&mut self) {
            self.output.wait();
        }

        fn available(&mut self) -> Result<usize> {
            self.output.available()
        }

        fn write(&mut self, samples: &[f32]) -> Result<()> {
            self.writes += 1;
            if self.writes > 5 {
                return Err(EngineError::Audio("débranché".into()));
            }
            self.output.write(samples)
        }

        fn start(&mut self) -> Result<()> {
            self.output.start()
        }

        fn stop(&mut self) -> Result<()> {
            self.output.stop()
        }

        fn reset(&mut self) -> Result<()> {
            self.output.reset()
        }

        fn heard(&mut self) -> Result<Heard> {
            self.output.heard()
        }
    }

    struct TestOutputs {
        unplugged: bool,
    }

    impl Outputs for TestOutputs {
        fn open(&mut self) -> Box<dyn Output> {
            if self.unplugged {
                Box::new(Unplugged::default())
            } else {
                self.silent()
            }
        }

        fn silent(&mut self) -> Box<dyn Output> {
            Box::new(Silence::default())
        }

        fn changed(&mut self) -> bool {
            false
        }
    }

    struct Bench {
        player: Option<Player>,
        events: Receiver<Event>,
        folder: PathBuf,
    }

    impl Bench {
        fn new(name: &str, start_secs: f64, unplugged: bool) -> Self {
            let folder =
                std::env::temp_dir().join(format!("palaclips-{name}-{}", std::process::id()));
            std::fs::create_dir_all(&folder).expect("folder");
            let path = folder.join("clip.mp4");
            write_source(&path, 2);
            let (sender, events) = unbounded();
            let stage = || {
                let device = warp_device();
                let size = Size::new(64, 36);
                let target = render_texture(&device, size, DXGI_FORMAT_B8G8R8A8_UNORM)?;
                Ok(Stage {
                    device,
                    hardware: false,
                    screen: Box::new(Offscreen(target)),
                })
            };
            let on_event = move |event| {
                let _ = sender.send(event);
            };
            let shared = Shared::new(State::new(&[1.0], start_secs), Box::new(on_event));
            let player = Player::start(&path, shared, stage, move || TestOutputs { unplugged });
            Self {
                player: Some(player.expect("player")),
                events,
                folder,
            }
        }

        fn player(&self) -> &Player {
            self.player.as_ref().expect("player")
        }

        fn event(&self) -> Event {
            self.events.recv_timeout(PATIENCE).expect("event")
        }

        fn shown(&self) -> f64 {
            match self.event() {
                Event::Shown { at_secs } => at_secs,
                other => panic!("{other:?}"),
            }
        }

        fn opened(&self) {
            match self.event() {
                Event::Opened {
                    duration_secs,
                    tracks,
                } => {
                    assert!((duration_secs - 2.0).abs() < 0.1, "{duration_secs}");
                    assert_eq!(tracks, 2);
                }
                other => panic!("{other:?}"),
            }
        }
    }

    impl Drop for Bench {
        fn drop(&mut self) {
            self.player = None;
            let _ = std::fs::remove_dir_all(&self.folder);
        }
    }

    #[test]
    fn a_clip_opens_paused_on_its_image_then_plays_to_its_end_at_normal_speed() {
        let bench = Bench::new("player-end", 1.0, false);
        bench.opened();
        assert!((bench.shown() - 1.0).abs() < 0.04);
        assert_eq!(bench.player().position_secs(), 1.0);
        let started = Instant::now();
        bench.player().play();
        assert!(matches!(bench.event(), Event::Ended));
        let took = started.elapsed().as_secs_f64();
        assert!((0.9..1.6).contains(&took), "{took}");
        assert!(!bench.player().playing());
        assert!((bench.player().position_secs() - 2.0).abs() < 0.1);
        bench.player().play();
        assert!(bench.shown() < 0.01);
    }

    #[test]
    fn seeking_shows_the_image_of_the_position_and_keeps_playing() {
        let bench = Bench::new("player-seek", 0.0, false);
        bench.opened();
        bench.shown();
        bench.player().play();
        bench.player().seek(1.5);
        assert!((bench.shown() - 1.5).abs() < 0.04);
        assert!(bench.player().playing());
        assert!(matches!(bench.event(), Event::Ended));
    }

    #[test]
    fn a_lost_audio_device_does_not_stop_playback() {
        let bench = Bench::new("player-unplugged", 1.0, true);
        bench.opened();
        bench.shown();
        bench.player().play();
        assert!(matches!(bench.event(), Event::Ended));
        assert!((bench.player().position_secs() - 2.0).abs() < 0.1);
    }

    #[test]
    fn a_missing_file_is_reported() {
        let (sender, events) = unbounded();
        let shared = Shared::new(
            State::new(&[], 0.0),
            Box::new(move |event| {
                let _ = sender.send(event);
            }),
        );
        let stage = || Err(EngineError::Audio("jamais ouverte".into()));
        let _player = Player::start(Path::new("absent.mp4"), shared, stage, || TestOutputs {
            unplugged: false,
        });
        assert!(matches!(
            events.recv_timeout(PATIENCE),
            Ok(Event::Failed(EngineError::Mux(_)))
        ));
    }
}

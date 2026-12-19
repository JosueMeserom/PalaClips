use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::sync::Arc;
use std::thread::JoinHandle;

use wasapi::initialize_mta;
use windows::Win32::Foundation::HWND;

use super::output::{DefaultOutputWatch, Output, Speaker};
use super::painter::has_video_processor;
use super::picture::Stage;
use super::screen::WindowScreen;
use super::sound::Outputs;
use super::state::{Event, Shared, State, Stats};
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
        let shared = Shared::new(path, State::new(gains, start_secs), Box::new(on_event));
        Self::start(shared, stage, WindowsOutputs::new)
    }

    fn start<O: Outputs + 'static>(
        shared: Shared,
        stage: impl FnOnce() -> Result<Stage> + Send + 'static,
        outputs: impl FnOnce() -> O + Send + 'static,
    ) -> Result<Self> {
        let mut player = Self {
            shared: Arc::new(shared),
            threads: Vec::new(),
        };
        player.spawn("player-file", feed::run)?;
        player.spawn("player-image", move |shared| picture::run(shared, stage))?;
        player.spawn("player-sound", move |shared| {
            sound::run(shared, &mut outputs());
        })?;
        Ok(player)
    }

    fn spawn(
        &mut self,
        name: &'static str,
        work: impl FnOnce(&Shared) + Send + 'static,
    ) -> Result<()> {
        let shared = self.shared.clone();
        let thread = std::thread::Builder::new()
            .name(name.into())
            .spawn(move || {
                if catch_unwind(AssertUnwindSafe(|| work(&shared))).is_err() {
                    shared.fail(EngineError::Playback(format!("arrêt du fil {name}")));
                }
            })
            .map_err(EngineError::Io)?;
        self.threads.push(thread);
        Ok(())
    }

    pub fn play(&self) {
        self.shared.update(|state| {
            if state.ended {
                state.seek(0.0);
            }
            state.playing = !state.failed;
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

    pub fn stats(&self) -> Stats {
        self.shared.lock().stats
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.shared.update(|state| state.closing = true);
        for thread in self.threads.drain(..) {
            let closed_by_itself = thread.thread().id() == std::thread::current().id();
            if !closed_by_itself && thread.join().is_err() {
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
        if let Err(error) = initialize_mta().ok() {
            tracing::warn!(%error, "COM indisponible pour le son");
        }
        let watch = DefaultOutputWatch::new()
            .inspect_err(|error| tracing::warn!(%error, "changements de sortie audio non suivis"))
            .ok();
        Self { watch }
    }
}

impl Outputs for WindowsOutputs {
    fn open(&mut self) -> Result<Box<dyn Output>> {
        Ok(Box::new(Speaker::open()?))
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
    use rsmpeg::ffi;
    use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;
    use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;

    use super::*;
    use crate::decode::{open_input, seconds};
    use crate::encode::{Size, render_texture, warp_device};
    use crate::library::write_source;
    use crate::player::output::{Heard, Silence};
    use crate::player::screen::Screen;

    const PATIENCE: Duration = Duration::from_secs(20);

    struct Offscreen {
        target: ID3D11Texture2D,
        lasts: usize,
    }

    impl Screen for Offscreen {
        fn target(&mut self) -> Result<ID3D11Texture2D> {
            Ok(self.target.clone())
        }

        fn present(&mut self) -> Result<()> {
            self.lasts = self
                .lasts
                .checked_sub(1)
                .ok_or_else(|| EngineError::Encoder("écran perdu".into()))?;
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
        fn open(&mut self) -> Result<Box<dyn Output>> {
            Ok(if self.unplugged {
                Box::new(Unplugged::default())
            } else {
                Box::new(Silence::default())
            })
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
        fn new(name: &str, start_secs: f64) -> Self {
            Self::with(name, start_secs, false, usize::MAX)
        }

        fn with(name: &str, start_secs: f64, unplugged: bool, images: usize) -> Self {
            let folder = Self::folder(name);
            write_source(&folder.join("clip.mp4"), 2);
            Self::play_from(folder, start_secs, unplugged, images)
        }

        fn folder(name: &str) -> PathBuf {
            let folder =
                std::env::temp_dir().join(format!("palaclips-{name}-{}", std::process::id()));
            std::fs::create_dir_all(&folder).expect("folder");
            folder
        }

        fn play_from(folder: PathBuf, start_secs: f64, unplugged: bool, images: usize) -> Self {
            let path = folder.join("clip.mp4");
            let (sender, events) = unbounded();
            let stage = move || {
                let device = warp_device();
                let size = Size::new(64, 36);
                let target = render_texture(&device, size, DXGI_FORMAT_B8G8R8A8_UNORM)?;
                Ok(Stage {
                    device,
                    hardware: false,
                    screen: Box::new(Offscreen {
                        target,
                        lasts: images,
                    }),
                })
            };
            let on_event = move |event| {
                let _ = sender.send(event);
            };
            let shared = Shared::new(&path, State::new(&[1.0], start_secs), Box::new(on_event));
            let player = Player::start(shared, stage, move || TestOutputs { unplugged });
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
        let bench = Bench::new("player-end", 1.0);
        bench.opened();
        assert!((bench.shown() - 1.0).abs() < 0.04);
        assert_eq!(bench.player().position_secs(), 1.0);
        let started = Instant::now();
        bench.player().play();
        assert!(matches!(bench.event(), Event::Ended));
        let took = started.elapsed().as_secs_f64();
        assert!(took > 0.9, "{took}");
        assert!(
            bench.player().stats().shown > 10,
            "{:?}",
            bench.player().stats()
        );
        assert!(!bench.player().playing());
        assert!((bench.player().position_secs() - 2.0).abs() < 0.1);
        bench.player().play();
        assert!(bench.shown() < 0.01);
    }

    #[test]
    fn seeking_shows_the_image_of_the_position_and_keeps_playing() {
        let bench = Bench::new("player-seek", 0.0);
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
        let bench = Bench::with("player-unplugged", 1.0, true, usize::MAX);
        bench.opened();
        bench.shown();
        bench.player().play();
        assert!(matches!(bench.event(), Event::Audible(false)));
        assert!(matches!(bench.event(), Event::Ended));
        assert!((bench.player().position_secs() - 2.0).abs() < 0.1);
    }

    #[test]
    fn only_the_last_of_many_seeks_counts() {
        let bench = Bench::new("player-burst", 0.0);
        bench.opened();
        bench.shown();
        for playing in [false, true] {
            if playing {
                bench.player().play();
            }
            for index in 0..20 {
                bench.player().seek(f64::from(index) * 0.09);
            }
            bench.player().seek(0.7);
            let mut at = bench.shown();
            while (at - 0.7).abs() > 0.04 {
                at = bench.shown();
            }
            let position = bench.player().position_secs();
            assert!((0.7..1.2).contains(&position), "{position}");
        }
        assert!(matches!(bench.event(), Event::Ended));
    }

    #[test]
    fn a_seek_past_the_end_stays_at_the_end() {
        let bench = Bench::new("player-past", 9.0);
        bench.opened();
        assert!(bench.shown() > 1.9);
        assert!(bench.player().position_secs() < 2.1);
        bench.player().seek(50.0);
        assert!(bench.shown() > 1.9);
        assert!(bench.player().position_secs() < 2.1);
    }

    fn damage_images(path: &Path, from_secs: f64) {
        let mut input = open_input(path).expect("input");
        let mut damaged = Vec::new();
        while let Some(packet) = input.read_packet().expect("packet") {
            let stream = &input.streams()[packet.stream_index as usize];
            let is_image = stream.codecpar().codec_type == ffi::AVMEDIA_TYPE_VIDEO;
            if is_image && seconds(packet.pts, stream.time_base) >= from_secs {
                damaged.push(packet.pos as usize..(packet.pos + i64::from(packet.size)) as usize);
            }
        }
        drop(input);
        let mut bytes = std::fs::read(path).expect("read");
        assert!(!damaged.is_empty());
        for range in damaged {
            bytes[range].fill(0);
        }
        std::fs::write(path, bytes).expect("write");
    }

    #[test]
    fn a_seek_among_unreadable_images_keeps_the_player_usable() {
        let folder = Bench::folder("player-damaged");
        let path = folder.join("clip.mp4");
        write_source(&path, 2);
        damage_images(&path, 1.0);
        let bench = Bench::play_from(folder, 0.0, false, usize::MAX);
        bench.opened();
        bench.shown();
        bench.player().seek(1.5);
        assert_eq!(bench.shown(), 1.5);
        assert_eq!(bench.player().stats().shown, 1);
        bench.player().seek(0.5);
        assert!((bench.shown() - 0.5).abs() < 0.04);
    }

    #[test]
    fn a_long_unreadable_part_stops_the_player() {
        let folder = Bench::folder("player-long-damage");
        let path = folder.join("clip.mp4");
        write_source(&path, 6);
        damage_images(&path, 1.0);
        let bench = Bench::play_from(folder, 0.0, false, usize::MAX);
        assert!(matches!(bench.event(), Event::Opened { .. }));
        bench.shown();
        bench.player().seek(1.5);
        assert!(matches!(
            bench.event(),
            Event::Failed(EngineError::Playback(_))
        ));
    }

    #[test]
    fn a_clip_without_any_readable_image_is_reported() {
        let folder = Bench::folder("player-unreadable");
        let path = folder.join("clip.mp4");
        write_source(&path, 2);
        damage_images(&path, 0.0);
        let bench = Bench::play_from(folder, 0.0, false, usize::MAX);
        bench.opened();
        assert!(matches!(
            bench.event(),
            Event::Failed(EngineError::Playback(_))
        ));
    }

    #[test]
    fn a_lost_screen_stops_everything_once() {
        let bench = Bench::with("player-screen", 0.0, false, 5);
        bench.opened();
        bench.shown();
        bench.player().play();
        match bench.event() {
            Event::Failed(EngineError::Playback(detail)) => assert_eq!(detail, "écran perdu"),
            other => panic!("{other:?}"),
        }
        bench.player().play();
        bench.player().seek(1.0);
        assert!(!bench.player().playing());
        let after = bench.events.recv_timeout(Duration::from_millis(300));
        assert!(after.is_err(), "{after:?}");
    }

    #[test]
    fn a_crash_inside_the_player_is_reported() {
        let (sender, events) = unbounded();
        let shared = Shared::new(
            Path::new("clip.mp4"),
            State::new(&[], 0.0),
            Box::new(move |event| {
                let _ = sender.send(event);
            }),
        );
        let mut player = Player {
            shared: Arc::new(shared),
            threads: Vec::new(),
        };
        player
            .spawn("player-test", |_| panic!("expected by the test"))
            .expect("thread");
        assert!(matches!(
            events.recv_timeout(PATIENCE),
            Ok(Event::Failed(EngineError::Playback(_)))
        ));
    }

    #[test]
    fn a_missing_file_is_reported() {
        let (sender, events) = unbounded();
        let shared = Shared::new(
            Path::new("absent.mp4"),
            State::new(&[], 0.0),
            Box::new(move |event| {
                let _ = sender.send(event);
            }),
        );
        let stage = || Err(EngineError::Audio("jamais ouverte".into()));
        let _player = Player::start(shared, stage, || TestOutputs { unplugged: false });
        assert!(matches!(
            events.recv_timeout(PATIENCE),
            Ok(Event::Failed(EngineError::FileMissing))
        ));
    }
}

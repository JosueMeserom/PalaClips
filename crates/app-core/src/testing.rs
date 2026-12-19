use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use palaclips_engine::chime::Sound;
use palaclips_engine::encode::AacEncoder;
use palaclips_engine::events::Localized;
use palaclips_engine::mux::{Mp4Writer, MuxStream};

use crate::app::AppPaths;
use crate::hotkeys::{self, Shortcut};
use crate::i18n::{Language, LanguageSetting};
use crate::{AppCore, AppEvent, Shell, TrayState};

const PATIENCE: Duration = Duration::from_secs(20);

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir()
        .join("palaclips-app-core-tests")
        .join(format!("{name}-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok();
    std::fs::create_dir_all(&dir).expect("scratch");
    dir
}

#[derive(Debug)]
pub struct Scratch(PathBuf);

impl Scratch {
    pub fn new(name: &str) -> Self {
        Self(scratch(name))
    }
}

impl std::ops::Deref for Scratch {
    type Target = Path;

    fn deref(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).ok();
    }
}

pub fn wait_until(done: impl Fn() -> bool) {
    let deadline = Instant::now() + PATIENCE;
    while !done() {
        assert!(Instant::now() < deadline, "never happened");
        std::thread::sleep(Duration::from_millis(5));
    }
}

pub fn write_clip(path: &Path) {
    std::fs::create_dir_all(path.parent().expect("dir")).expect("dir");
    let mut encoder = AacEncoder::open(48_000, 2).expect("aac");
    let mut packets = Vec::new();
    for chunk in vec![0.1f32; 48_000].chunks(960) {
        encoder
            .encode(chunk, &mut |packet| {
                packets.push(packet);
                Ok(())
            })
            .expect("encode");
    }
    let stream = MuxStream {
        codec_parameters: encoder.codec_parameters(),
        time_base: encoder.time_base(),
        frame_rate: None,
        title: Some("Mix".into()),
    };
    let mut writer = Mp4Writer::create(path, &[stream]).expect("writer");
    for packet in packets {
        writer.write(0, packet).expect("write");
    }
    writer.finish().expect("finish");
}

#[derive(Debug, Default)]
struct Seen {
    events: Vec<AppEvent>,
    toasts: Vec<(String, String)>,
    sounds: Vec<Sound>,
    trays: Vec<TrayState>,
    tray_language: Option<Language>,
    icons: Vec<bool>,
    taken: Vec<String>,
    registered: Vec<String>,
    autostart_disabled: bool,
}

#[derive(Debug, Clone, Default)]
pub struct FakeShell(Arc<Mutex<Seen>>);

impl FakeShell {
    fn with<T>(&self, action: impl FnOnce(&mut Seen) -> T) -> T {
        action(&mut self.0.lock().expect("shell"))
    }

    pub fn clear(&self) {
        self.with(|seen| seen.events.clear());
    }

    pub fn events(&self) -> Vec<AppEvent> {
        self.with(|seen| seen.events.clone())
    }

    pub fn toasts(&self) -> Vec<(String, String)> {
        self.with(|seen| seen.toasts.clone())
    }

    pub fn sounds(&self) -> Vec<Sound> {
        self.with(|seen| seen.sounds.clone())
    }

    pub fn last_tray(&self) -> Option<TrayState> {
        self.with(|seen| seen.trays.last().copied())
    }

    pub fn icons(&self) -> Vec<bool> {
        self.with(|seen| seen.icons.clone())
    }

    pub fn tray_language(&self) -> Option<Language> {
        self.with(|seen| seen.tray_language)
    }

    pub fn registered(&self) -> Vec<String> {
        self.with(|seen| seen.registered.clone())
    }

    pub fn autostart_disabled(&self) -> bool {
        self.with(|seen| seen.autostart_disabled)
    }

    pub fn wait_for(&self, wanted: impl Fn(&AppEvent) -> bool) {
        let deadline = Instant::now() + PATIENCE;
        while !self.events().iter().any(&wanted) {
            assert!(Instant::now() < deadline, "{:?}", self.events());
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    pub fn take_shortcut(&self, keys: &str) {
        self.with(|seen| seen.taken.push(keys.to_owned()));
    }

    pub fn removed_clips(&self) -> Vec<String> {
        self.events()
            .into_iter()
            .filter_map(|event| match event {
                AppEvent::LibraryChanged(change) => Some(change.removed),
                _ => None,
            })
            .flatten()
            .collect()
    }
}

impl Shell for FakeShell {
    fn emit(&self, event: &AppEvent) {
        self.with(|seen| seen.events.push(event.clone()));
    }

    fn toast(&self, title: &str, body: &str) {
        self.with(|seen| seen.toasts.push((title.to_owned(), body.to_owned())));
    }

    fn play(&self, sound: Sound) {
        self.with(|seen| seen.sounds.push(sound));
    }

    fn refresh_tray_menu(&self, language: Language, state: TrayState) {
        self.with(|seen| {
            seen.trays.push(state);
            seen.tray_language = Some(language);
        });
    }

    fn refresh_tray_icon(&self, recording: bool) {
        self.with(|seen| seen.icons.push(recording));
    }

    fn register_hotkey(&self, shortcut: &Shortcut) -> Result<(), String> {
        let keys = hotkeys::canonical(shortcut);
        self.with(|seen| {
            if seen.taken.contains(&keys) {
                return Err("taken".to_owned());
            }
            seen.registered.push(keys);
            Ok(())
        })
    }

    fn unregister_hotkey(&self, shortcut: &Shortcut) {
        let keys = hotkeys::canonical(shortcut);
        self.with(|seen| seen.registered.retain(|registered| *registered != keys));
    }

    fn disable_autostart(&self) -> Result<(), Localized> {
        self.with(|seen| seen.autostart_disabled = true);
        Ok(())
    }
}

#[derive(Debug)]
pub struct TestApp {
    pub core: Arc<AppCore>,
    pub shell: FakeShell,
    pub dir: Scratch,
}

impl Drop for TestApp {
    fn drop(&mut self) {
        self.core.shutdown();
        let deadline = Instant::now() + PATIENCE;
        while Arc::strong_count(&self.core) > 1
            && !std::thread::panicking()
            && Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

impl TestApp {
    pub fn new(name: &str) -> Self {
        let dir = Scratch::new(name);
        let shell = FakeShell::default();
        let (core, problem) =
            AppCore::load(Box::new(shell.clone()), AppPaths::Inside(dir.to_path_buf()));
        assert!(problem.is_none());
        core.update(|settings| {
            settings.language = LanguageSetting::Fr;
            settings.engine.storage.clips_dir = Some(dir.join("clips"));
        })
        .expect("settings");
        shell.clear();
        Self { core, shell, dir }
    }

    pub fn with_engine(name: &str) -> Self {
        let app = Self::new(name);
        app.core
            .update(|settings| settings.engine.replay.arm_on_startup = false)
            .expect("settings");
        app.core.start_engine().expect("engine");
        app.core.open_library().expect("library");
        app.shell.clear();
        app
    }

    pub fn clips_dir(&self) -> PathBuf {
        self.dir.join("clips")
    }

    pub fn video_clip(&self, name: &str) -> PathBuf {
        let path = self.clips_dir().join("Jeu").join(format!("{name}.mp4"));
        std::fs::create_dir_all(path.parent().expect("dir")).expect("dir");
        let video = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/blank.mp4");
        std::fs::copy(video, &path).expect("copy");
        path
    }

    pub fn clip(&self, name: &str) -> PathBuf {
        let path = self
            .clips_dir()
            .join("Jeu")
            .join(format!("app-core-{name}.mp4"));
        write_clip(&path);
        path
    }
}

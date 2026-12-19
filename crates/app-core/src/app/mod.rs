mod bindings;
mod preferences;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use palaclips_engine::calibrate::Calibration;
use palaclips_engine::capture::PreviewCapture;
use palaclips_engine::encode::{EncoderInfo, video_encoders};
use palaclips_engine::engine::{Engine, EngineHandle, LevelRate, track_descriptors};
use palaclips_engine::events::{EngineEvent, EngineState, Localized, Severity};
use palaclips_engine::library::{Library, LibraryWatch, TrackCache};
use palaclips_engine::record::Journal;
use palaclips_engine::{EngineError, diagnostic, migrate, paths};

use crate::compress::CompressQueue;
use crate::hotkeys::{self, HotkeyAction, Hotkeys, Shortcut};
use crate::settings::{self, Settings};
use crate::shell::{AppEvent, Shell, TrayState};
use crate::status::{AppStatus, TrackInfo, alert, hotkey_unavailable};
use crate::{explorer, internal_error};

const MAX_PREVIEWS: usize = 12;

#[derive(Debug)]
pub(crate) enum AppPaths {
    Installed,
    #[cfg(test)]
    Inside(PathBuf),
}

impl AppPaths {
    fn settings(&self) -> palaclips_engine::Result<PathBuf> {
        match self {
            Self::Installed => paths::settings_path(),
            #[cfg(test)]
            Self::Inside(dir) => Ok(dir.join("settings.json")),
        }
    }

    pub(crate) fn library_db(&self) -> palaclips_engine::Result<PathBuf> {
        match self {
            Self::Installed => paths::library_db(),
            #[cfg(test)]
            Self::Inside(dir) => Ok(dir.join("library.db")),
        }
    }

    pub(crate) fn thumbnails(&self) -> palaclips_engine::Result<PathBuf> {
        match self {
            Self::Installed => paths::thumbnail_dir(),
            #[cfg(test)]
            Self::Inside(dir) => Ok(dir.join("thumbnails")),
        }
    }

    fn default_clips(&self) -> palaclips_engine::Result<PathBuf> {
        match self {
            Self::Installed => paths::default_clips_dir(),
            #[cfg(test)]
            Self::Inside(dir) => Ok(dir.join("default-clips")),
        }
    }

    pub(crate) fn recordings(&self) -> Option<Journal> {
        match self {
            Self::Installed => Journal::open_default().ok(),
            #[cfg(test)]
            Self::Inside(dir) => Some(Journal::at(dir.join("recordings.json"))),
        }
    }

    pub(crate) fn track_cache(&self) -> palaclips_engine::Result<PathBuf> {
        match self {
            Self::Installed => paths::track_cache_dir(),
            #[cfg(test)]
            Self::Inside(dir) => Ok(dir.join("tracks")),
        }
    }
}

#[derive(Debug)]
pub struct AppCore {
    pub(crate) shell: Box<dyn Shell>,
    pub(crate) paths: AppPaths,
    settings_path: Option<PathBuf>,
    settings_writable: bool,
    settings: Mutex<Settings>,
    shortcuts: Mutex<Vec<(HotkeyAction, Shortcut)>>,
    unavailable: Mutex<Vec<HotkeyAction>>,
    encoders: Mutex<Option<Vec<EncoderInfo>>>,
    previews: Mutex<HashMap<u32, PreviewCapture>>,
    next_preview: AtomicU32,
    performance_panel: AtomicBool,
    engine: Mutex<Option<Engine>>,
    handle: OnceLock<EngineHandle>,
    status: Mutex<AppStatus>,
    pub(crate) library: Mutex<Option<Library>>,
    pub(crate) library_watch: Mutex<Option<LibraryWatch>>,
    pub(crate) track_cache: Mutex<Option<TrackCache>>,
    pub(crate) extracting: Mutex<()>,
    pub(crate) exports: Mutex<HashMap<u32, Arc<AtomicBool>>>,
    pub(crate) next_export: AtomicU32,
    pub(crate) compress: Mutex<CompressQueue>,
    pub(crate) last_diagnostic: Mutex<Option<PathBuf>>,
}

impl AppCore {
    pub fn start(shell: Box<dyn Shell>) -> palaclips_engine::Result<Arc<Self>> {
        migrate_data();
        let (core, problem) = Self::load(shell, AppPaths::Installed);
        core.start_engine()?;
        if let Some(problem) = problem {
            core.publish(alert(Severity::Warning, problem));
        }
        if diagnostic::windows_too_old(diagnostic::windows_build()) {
            core.publish(alert(
                Severity::Warning,
                EngineError::UnsupportedWindowsBuild.localized(),
            ));
        }
        let bindings = hotkeys::validate(&core.hotkeys())
            .or_else(|_| hotkeys::validate(&Hotkeys::default()))
            .unwrap_or_default();
        for (_, shortcut) in core.register_hotkeys(&bindings) {
            core.publish(hotkey_unavailable(&hotkeys::canonical(&shortcut)));
        }
        Ok(core)
    }

    pub(crate) fn load(shell: Box<dyn Shell>, paths: AppPaths) -> (Arc<Self>, Option<Localized>) {
        let settings_path = paths.settings().ok();
        let loaded = settings_path.as_deref().map_or_else(
            || settings::Loaded {
                settings: Settings::default(),
                writable: false,
                problem: Some(Localized::new("settings_dir_missing")),
            },
            settings::load,
        );
        let core = Self {
            shell,
            paths,
            settings_path,
            settings_writable: loaded.writable,
            settings: Mutex::new(loaded.settings),
            shortcuts: Mutex::default(),
            unavailable: Mutex::default(),
            encoders: Mutex::default(),
            previews: Mutex::default(),
            next_preview: AtomicU32::new(1),
            performance_panel: AtomicBool::new(false),
            engine: Mutex::default(),
            handle: OnceLock::new(),
            status: Mutex::default(),
            library: Mutex::default(),
            library_watch: Mutex::default(),
            track_cache: Mutex::default(),
            extracting: Mutex::default(),
            exports: Mutex::default(),
            next_export: AtomicU32::new(1),
            compress: Mutex::default(),
            last_diagnostic: Mutex::default(),
        };
        (Arc::new(core), loaded.problem)
    }

    fn start_engine(self: &Arc<Self>) -> palaclips_engine::Result<()> {
        let mut config = self.config();
        config.audio.default_names = settings::default_names(self.language());
        let arm = config.replay.arm_on_startup;
        let engine = Engine::start_with_journal(config.clone(), self.paths.recordings())?;
        let handle = engine.handle();
        if let Ok(mut status) = self.status.lock() {
            status.tracks = track_descriptors(&config)
                .into_iter()
                .map(TrackInfo::named)
                .collect();
        }
        self.handle.set(handle.clone()).ok();
        let events = engine.events().clone();
        let core = Arc::downgrade(self);
        std::thread::Builder::new()
            .name("palaclips-events".into())
            .spawn(move || {
                for event in events.iter() {
                    let Some(core) = core.upgrade() else { return };
                    core.receive(event);
                }
            })?;
        if let Ok(mut slot) = self.engine.lock() {
            *slot = Some(engine);
        }
        if arm {
            handle.arm()?;
        }
        Ok(())
    }

    pub fn engine(&self) -> palaclips_engine::Result<&EngineHandle> {
        self.handle.get().ok_or(EngineError::Stopped)
    }

    pub fn shutdown(&self) {
        let engine = self.engine.lock().ok().and_then(|mut engine| engine.take());
        drop(engine);
    }

    pub(crate) fn receive(&self, event: EngineEvent) {
        self.react(&event);
        self.publish(event);
    }

    pub(crate) fn publish(&self, event: EngineEvent) {
        if let Ok(mut status) = self.status.lock() {
            status.apply(&event);
        }
        self.shell.emit(&AppEvent::Engine(event));
    }

    pub(crate) fn clear_alert(&self, code: &'static str) {
        let shown = self
            .status
            .lock()
            .is_ok_and(|status| status.alerts.iter().any(|alert| alert.text.code == code));
        if shown {
            self.publish(EngineEvent::AlertCleared { code });
        }
    }

    pub fn status(&self) -> Result<AppStatus, Localized> {
        self.status
            .lock()
            .map(|status| status.clone())
            .map_err(|_| internal_error())
    }

    pub fn state(&self) -> EngineState {
        self.status
            .lock()
            .map(|status| status.state)
            .unwrap_or_default()
    }

    pub(crate) fn tray_state(&self) -> TrayState {
        self.status
            .lock()
            .map(|status| TrayState {
                recording: status.state == EngineState::Recording,
                clip_in_progress: status.clip_ends_at_ms.is_some(),
            })
            .unwrap_or_default()
    }

    pub fn toggle_recording(&self) -> palaclips_engine::Result<()> {
        if self.state() == EngineState::Recording {
            self.engine()?.stop_recording()
        } else {
            self.engine()?.start_recording()
        }
    }

    pub(super) fn toggle_replay(&self) -> palaclips_engine::Result<()> {
        if self.state() == EngineState::Idle {
            self.engine()?.arm()
        } else {
            self.engine()?.disarm()
        }
    }

    pub fn calibrate(&self) -> Result<Calibration, Localized> {
        self.engine()
            .and_then(EngineHandle::calibrate)
            .map_err(|error| Localized::new("calibration_failed").with("reason", error.localized()))
    }

    #[cfg(test)]
    pub(crate) fn encoders_cache(&self) -> std::sync::MutexGuard<'_, Option<Vec<EncoderInfo>>> {
        self.encoders.lock().expect("encoders")
    }

    pub fn encoders(&self) -> Result<Vec<EncoderInfo>, Localized> {
        if let Some(encoders) = self.encoders.lock().ok().and_then(|cache| cache.clone()) {
            return Ok(encoders);
        }
        let encoders = video_encoders()?;
        if let Ok(mut cache) = self.encoders.lock() {
            *cache = Some(encoders.clone());
        }
        Ok(encoders)
    }
}

impl AppCore {
    pub fn add_preview(&self, preview: PreviewCapture) -> Result<u32, Localized> {
        let mut previews = self.previews.lock().map_err(|_| internal_error())?;
        if previews.len() >= MAX_PREVIEWS {
            return Err(Localized::new("too_many_previews"));
        }
        let id = self.next_preview.fetch_add(1, Ordering::Relaxed);
        previews.insert(id, preview);
        Ok(id)
    }

    pub fn stop_preview(&self, id: u32) {
        let removed = self
            .previews
            .lock()
            .ok()
            .and_then(|mut previews| previews.remove(&id));
        drop(removed);
    }

    pub fn stop_previews(&self) {
        let removed: Vec<_> = self
            .previews
            .lock()
            .map(|mut previews| previews.drain().map(|(_, preview)| preview).collect())
            .unwrap_or_default();
        drop(removed);
    }

    pub fn window_closed(&self) {
        self.stop_previews();
        self.performance_panel.store(false, Ordering::Relaxed);
    }

    pub fn set_level_rate(&self, rate: LevelRate) {
        if let Err(error) = self.engine().and_then(|engine| engine.set_level_rate(rate)) {
            tracing::warn!(%error, "niveaux audio non transmis");
        }
    }

    pub fn set_performance_panel(&self, open: bool) {
        self.performance_panel.store(open, Ordering::Relaxed);
        self.apply_performance(true);
    }

    pub fn apply_performance(&self, visible: bool) {
        let enabled = visible && self.performance_panel.load(Ordering::Relaxed);
        if let Err(error) = self
            .engine()
            .and_then(|engine| engine.set_performance(enabled))
        {
            tracing::warn!(%error, "mesures de performances non transmises");
        }
    }

    pub fn clips_root(&self) -> palaclips_engine::Result<PathBuf> {
        match self.config().storage.clips_dir {
            Some(dir) => Ok(dir),
            None => self.paths.default_clips(),
        }
    }

    pub fn open_clips_dir(&self) -> Result<(), Localized> {
        let root = self.clips_root()?;
        std::fs::create_dir_all(&root).map_err(|error| {
            Localized::new("clips_dir_not_created").with("detail", error.to_string())
        })?;
        explorer::open(&root)
    }
}

fn migrate_data() {
    match paths::data_dirs_to_migrate() {
        Ok(Some((old, new))) => {
            if let Err(error) = migrate::migrate_data(&old, &new) {
                tracing::warn!(%error, "déplacement des données impossible");
            }
        }
        Ok(None) => {}
        Err(error) => tracing::warn!(%error, "dossiers de données introuvables"),
    }
}

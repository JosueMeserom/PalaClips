use std::sync::Arc;

use palaclips_engine::engine::try_video_output;
use palaclips_engine::events::Localized;
use palaclips_engine::{EngineConfig, EngineError};

use super::AppCore;
use crate::hotkeys::Hotkeys;
use crate::i18n::{Language, LanguageSetting};
use crate::internal_error;
use crate::settings::{self, Feedback, Player, Settings, Theme};
use crate::shell::AppEvent;

impl AppCore {
    fn read<T: Default>(&self, pick: impl FnOnce(&Settings) -> T) -> T {
        self.settings
            .lock()
            .map(|settings| pick(&settings))
            .unwrap_or_default()
    }

    pub fn config(&self) -> EngineConfig {
        self.read(|settings| settings.engine.clone())
    }

    pub fn feedback(&self) -> Feedback {
        self.read(|settings| settings.feedback)
    }

    pub fn player(&self) -> Player {
        self.read(|settings| settings.player)
    }

    pub fn theme(&self) -> Theme {
        self.read(|settings| settings.theme)
    }

    pub fn language_setting(&self) -> LanguageSetting {
        self.read(|settings| settings.language)
    }

    pub fn language(&self) -> Language {
        self.language_setting().resolve()
    }

    pub fn hotkeys(&self) -> Hotkeys {
        self.read(|settings| settings.hotkeys.clone())
    }

    pub fn onboarding_needed(&self) -> bool {
        self.read(|settings| !settings.onboarded)
    }

    pub fn update(&self, change: impl FnOnce(&mut Settings)) -> Result<(), Localized> {
        if !self.settings_writable {
            return Err(Localized::new("settings_read_only"));
        }
        let mut current = self.settings.lock().map_err(|_| internal_error())?;
        let mut changed = current.clone();
        change(&mut changed);
        if let Some(path) = &self.settings_path {
            settings::save(path, &changed).map_err(|error| {
                Localized::new("settings_not_saved").with("detail", error.to_string())
            })?;
        }
        let engine_changed = current.engine != changed.engine;
        let hotkeys_changed = current.hotkeys != changed.hotkeys;
        *current = changed;
        let engine = current.engine.clone();
        drop(current);
        if engine_changed {
            self.shell.emit(&AppEvent::ConfigChanged(Box::new(engine)));
        }
        if hotkeys_changed {
            self.shell.emit(&AppEvent::HotkeysChanged);
        }
        Ok(())
    }

    pub fn set_config(
        self: &Arc<Self>,
        patch: serde_json::Value,
    ) -> Result<EngineConfig, Localized> {
        let current = self.config();
        let config = settings::patched(&current, patch)
            .map_err(|error| EngineError::InvalidConfig(error.to_string()))?;
        if current.video != config.video || current.capture != config.capture {
            try_video_output(&config, &self.encoders()?)?;
        }
        if config.records_separately() && current.record_video() != config.record_video() {
            let recording = EngineConfig {
                video: config.record_video(),
                ..config.clone()
            };
            try_video_output(&recording, &self.encoders()?)?;
        }
        self.apply(config)?;
        Ok(self.config())
    }

    fn apply(self: &Arc<Self>, mut config: EngineConfig) -> Result<(), Localized> {
        config.audio.default_names = settings::default_names(self.language());
        config.validate()?;
        let previous = self.config().storage;
        self.update(|settings| settings.engine = config.clone())?;
        let storage = config.storage.clone();
        self.engine()?.configure(config)?;
        if previous.clips_dir != storage.clips_dir {
            self.start_library();
        } else if previous.quota_gb != storage.quota_gb {
            self.library_changed(&[]);
        }
        Ok(())
    }

    pub fn set_language(&self, language: LanguageSetting) -> Result<Language, Localized> {
        let resolved = language.resolve();
        let mut config = self.config();
        config.audio.default_names = settings::default_names(resolved);
        self.update(|settings| {
            settings.language = language;
            settings.engine = config.clone();
        })?;
        self.engine()?.configure(config)?;
        self.shell.refresh_tray_menu(resolved, self.tray_state());
        Ok(resolved)
    }

    pub fn reset(self: &Arc<Self>) -> Result<(), Localized> {
        let defaults = Settings::default();
        self.set_hotkeys(&defaults.hotkeys)?;
        self.set_language(defaults.language)?;
        self.apply(defaults.engine.clone())?;
        self.update(|settings| {
            *settings = Settings {
                onboarded: settings.onboarded,
                ..defaults
            }
        })?;
        self.shell
            .refresh_tray_menu(self.language(), self.tray_state());
        self.shell.disable_autostart()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::AppPaths;
    use crate::hotkeys::HotkeyAction;
    use crate::testing::{FakeShell, Scratch, TestApp, wait_until, write_clip};

    #[test]
    fn a_change_is_saved_and_only_announced_when_the_engine_settings_moved() {
        let app = TestApp::new("preferences");
        app.core
            .update(|settings| settings.theme = Theme::Light)
            .expect("theme");
        assert!(app.shell.events().is_empty());
        app.core
            .update(|settings| settings.engine.storage.quota_gb = Some(50))
            .expect("quota");
        assert!(
            matches!(&app.shell.events()[..], [AppEvent::ConfigChanged(config)] if config.storage.quota_gb == Some(50))
        );
        let saved = settings::load(&app.dir.join("settings.json")).settings;
        assert_eq!(saved.theme, Theme::Light);
        assert_eq!(saved.engine.storage.quota_gb, Some(50));
    }

    #[test]
    fn every_reader_sees_the_config_changed_elsewhere() {
        let app = TestApp::new("config-readers");
        let opened = app.core.config();
        app.core
            .update(|settings| settings.engine.replay.duration_secs += 60)
            .expect("duration");
        let read = app.core.config();
        assert_eq!(read.replay.duration_secs, opened.replay.duration_secs + 60);
        assert!(
            matches!(&app.shell.events()[..], [AppEvent::ConfigChanged(config)] if **config == read)
        );
    }

    #[test]
    fn an_invalid_change_is_refused_and_changes_nothing() {
        let app = TestApp::new("invalid-patch");
        let path = app.dir.join("settings.json");
        let saved = std::fs::read_to_string(&path).expect("saved");
        let before = app.core.config();
        for patch in [
            serde_json::json!({ "storage": { "clips_dir": "relative" } }),
            serde_json::json!({ "replay": { "duration_secs": "long" } }),
        ] {
            let refused = app.core.set_config(patch).expect_err("refused");
            assert_ne!(refused.code, "engine_stopped");
            assert_eq!(app.core.config(), before);
            assert_eq!(std::fs::read_to_string(&path).expect("saved"), saved);
        }
        assert!(app.shell.events().is_empty());
    }

    #[test]
    fn a_video_setting_no_encoder_can_hold_is_refused() {
        let app = TestApp::new("impossible-video");
        *app.core.encoders_cache() = Some(Vec::new());
        let before = app.core.config();
        let video = serde_json::to_value(&before.video).expect("video");
        let mut recording = video.clone();
        recording["fps"] = 30.into();
        for patch in [
            serde_json::json!({ "video": { "fps": 30 } }),
            serde_json::json!({ "record": { "video": recording } }),
        ] {
            let refused = app.core.set_config(patch).expect_err("refused");
            assert_ne!(refused.code, "engine_stopped");
            assert_eq!(app.core.config(), before);
        }
    }

    #[test]
    fn settings_of_a_newer_version_are_never_written_over() {
        let dir = Scratch::new("newer-settings");
        let path = dir.join("settings.json");
        let newer = r#"{ "schema_version": 99, "engine": {} }"#;
        std::fs::write(&path, newer).expect("write");
        let shell = FakeShell::default();
        let (core, problem) =
            AppCore::load(Box::new(shell.clone()), AppPaths::Inside(dir.to_path_buf()));
        assert!(problem.is_some());
        let refused = core
            .update(|settings| settings.engine.replay.duration_secs += 60)
            .expect_err("read only");
        assert_eq!(refused.code, "settings_read_only");
        assert_eq!(std::fs::read_to_string(&path).expect("read"), newer);
        assert!(shell.events().is_empty());
    }

    #[test]
    fn a_change_that_cannot_be_saved_changes_nothing() {
        let app = TestApp::new("settings-not-saved");
        let before = app.core.config();
        let blocked = app.dir.join("settings.json.tmp");
        std::fs::create_dir(&blocked).expect("block the writing");
        let refused = app
            .core
            .update(|settings| settings.engine.replay.duration_secs += 60)
            .expect_err("not saved");
        assert_eq!(refused.code, "settings_not_saved");
        assert_eq!(app.core.config(), before);
        assert!(app.shell.events().is_empty());
    }

    #[test]
    fn a_change_arriving_before_the_engine_starts_wins() {
        let app = TestApp::new("early-change");
        app.core
            .update(|settings| {
                settings.engine.replay.arm_on_startup = false;
                settings.engine.replay.duration_secs = 120;
                settings.engine.audio.microphone_label = Some("Voix".into());
            })
            .expect("settings");
        app.core.start_engine().expect("engine");
        assert_eq!(app.core.config().replay.duration_secs, 120);
        let tracks = app.core.status().expect("status").tracks;
        assert!(
            tracks.iter().any(|track| track.title == "Voix"),
            "{tracks:?}"
        );
    }

    #[test]
    fn a_recording_cut_by_a_crash_is_handled_at_the_next_start() {
        const DEAD_PID: u32 = u32::MAX - 1;
        let app = TestApp::new("interrupted");
        let cut = app.dir.join("cut.mp4");
        std::fs::write(&cut, b"").expect("write");
        let journal = app.dir.join("recordings.json");
        std::fs::write(&journal, format!("{DEAD_PID}\t{}\n", cut.display())).expect("journal");
        app.core
            .update(|settings| settings.engine.replay.arm_on_startup = false)
            .expect("settings");
        app.core.start_engine().expect("engine");
        wait_until(|| !cut.exists() && !journal.exists());
    }

    fn library_event(event: &AppEvent) -> bool {
        matches!(event, AppEvent::LibraryChanged(_))
    }

    #[test]
    fn a_new_clips_folder_or_quota_refreshes_the_library() {
        let app = TestApp::with_engine("storage-change");
        app.core
            .set_config(serde_json::json!({ "storage": { "quota_gb": 5 } }))
            .expect("quota");
        assert!(app.shell.events().iter().any(library_event));

        app.shell.clear();
        let moved = app.dir.join("moved");
        write_clip(&moved.join("Jeu").join("Jeu_a.mp4"));
        app.core
            .set_config(serde_json::json!({ "storage": { "clips_dir": moved } }))
            .expect("folder");
        app.shell.wait_for(library_event);
        assert_eq!(app.core.clip_games().expect("games"), ["Jeu"]);
    }

    #[test]
    fn a_new_language_reaches_the_track_names_and_the_tray_menu() {
        let app = TestApp::with_engine("language");
        let resolved = app
            .core
            .set_language(LanguageSetting::En)
            .expect("language");
        assert_eq!(resolved, Language::En);
        assert_eq!(
            app.core.config().audio.default_names,
            settings::default_names(Language::En)
        );
        assert_eq!(app.shell.tray_language(), Some(Language::En));
    }

    #[test]
    fn a_reset_restores_the_defaults_but_not_the_first_launch() {
        let app = TestApp::with_engine("reset");
        let hotkeys = Hotkeys {
            save_replay: Some("Ctrl+Shift+S".to_owned()),
            toggle_replay: None,
            toggle_recording: None,
        };
        app.core.set_hotkeys(&hotkeys).expect("hotkeys");
        app.core
            .update(|settings| {
                settings.onboarded = true;
                settings.theme = Theme::Light;
                settings.language = LanguageSetting::En;
            })
            .expect("settings");
        app.shell.clear();
        app.core.reset().expect("reset");
        app.shell.wait_for(library_event);
        assert_eq!(app.core.hotkeys(), Hotkeys::default());
        assert_eq!(
            app.shell.registered(),
            ["Alt+F10", "Ctrl+Alt+F10", "Ctrl+Alt+F9"]
        );
        assert!(!app.core.onboarding_needed());
        let (theme, language) = app
            .core
            .read(|settings| (settings.theme, settings.language));
        assert_eq!(theme, Settings::default().theme);
        assert_eq!(language, Settings::default().language);
        assert_eq!(app.core.config().storage.clips_dir, None);
        assert!(app.shell.autostart_disabled());
    }

    #[test]
    fn finishing_the_first_launch_is_remembered() {
        let app = TestApp::new("onboarding");
        assert!(app.core.onboarding_needed());
        app.core.finish_onboarding().expect("finish");
        assert!(!app.core.onboarding_needed());
        assert!(
            settings::load(&app.dir.join("settings.json"))
                .settings
                .onboarded
        );
    }

    #[test]
    fn a_stopped_engine_is_reported_instead_of_ignored() {
        let app = TestApp::new("stopped-engine");
        assert!(matches!(app.core.engine(), Err(EngineError::Stopped)));
        assert!(app.core.run(HotkeyAction::ToggleRecording).is_err());
    }
}

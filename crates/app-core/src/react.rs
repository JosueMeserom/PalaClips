use std::path::{Path, PathBuf};

use palaclips_engine::chime::Sound;
use palaclips_engine::events::{EngineEvent, EngineState, Localized, SaveOrigin};

use crate::AppCore;
use crate::i18n;
use crate::shell::TrayState;

impl AppCore {
    pub(crate) fn react(&self, event: &EngineEvent) {
        match event {
            EngineEvent::StateChanged { state } => self.state_changed(*state),
            EngineEvent::PostRoll { ends_in_secs } => self.post_roll_changed(*ends_in_secs),
            EngineEvent::GameNamed { exe_name, name } => self.remember_game(exe_name, name),
            EngineEvent::ClipSaved {
                path,
                duration_secs,
                origin,
                ..
            } => self.clip_saved(Path::new(path), *duration_secs, *origin),
            EngineEvent::Alert { text, .. } if text.code == "clip_save_failed" => {
                self.clip_not_saved(text);
            }
            _ => {}
        }
    }

    fn state_changed(&self, state: EngineState) {
        let was_recording = self.state() == EngineState::Recording;
        let recording = state == EngineState::Recording;
        if was_recording != recording {
            self.chime(if recording {
                Sound::RecordingStarted
            } else {
                Sound::RecordingStopped
            });
        }
        let tray = TrayState {
            recording,
            ..self.tray_state()
        };
        self.shell.refresh_tray_menu(self.language(), tray);
        self.shell.refresh_tray_icon(recording);
    }

    fn post_roll_changed(&self, ends_in_secs: Option<f64>) {
        let language = self.language();
        let tray = TrayState {
            clip_in_progress: ends_in_secs.is_some(),
            ..self.tray_state()
        };
        self.shell.refresh_tray_menu(language, tray);
        let Some(seconds) = ends_in_secs else {
            return;
        };
        self.chime(Sound::Saved);
        self.toast(
            "toast.clipInProgress",
            &i18n::text(language, "toast.clipInProgressBody")
                .replace("{seconds}", &format!("{}", seconds.round() as u64)),
        );
    }

    fn remember_game(&self, exe_name: &str, name: &str) {
        let saved = self.update(|settings| {
            settings
                .engine
                .storage
                .game_names
                .insert(exe_name.to_owned(), name.to_owned());
        });
        if let Err(error) = saved {
            tracing::warn!(%error, "nom de jeu non enregistré");
        }
    }

    fn clip_saved(&self, path: &Path, duration_secs: f64, origin: SaveOrigin) {
        self.library_changed(&[PathBuf::from(path)]);
        match origin {
            SaveOrigin::Replay => self.chime(Sound::Saved),
            SaveOrigin::PostRoll => self.chime(Sound::ClipFinished),
            SaveOrigin::Recording => {}
        }
        let game = path
            .parent()
            .and_then(Path::file_name)
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let seconds = duration_secs.round() as u64;
        self.toast(
            "toast.clipSaved",
            &format!("{game} · {}:{:02}", seconds / 60, seconds % 60),
        );
    }

    fn clip_not_saved(&self, text: &Localized) {
        self.toast("toast.clipNotSaved", &i18n::render(self.language(), text));
    }

    fn chime(&self, sound: Sound) {
        if self.feedback().sound {
            self.shell.play(sound);
        }
    }

    fn toast(&self, title: &str, body: &str) {
        if self.feedback().toast {
            self.shell.toast(&i18n::text(self.language(), title), body);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::Feedback;
    use crate::testing::TestApp;

    fn state(state: EngineState) -> EngineEvent {
        EngineEvent::StateChanged { state }
    }

    fn saved(path: &Path, origin: SaveOrigin) -> EngineEvent {
        EngineEvent::ClipSaved {
            path: path.to_string_lossy().into_owned(),
            duration_secs: 75.4,
            save_latency_ms: 20,
            thumbnail: None,
            origin,
        }
    }

    fn receive(app: &TestApp, event: EngineEvent) {
        app.core.react(&event);
        app.core.publish(event);
    }

    #[test]
    fn a_recording_chimes_once_when_it_starts_and_once_when_it_stops() {
        let app = TestApp::new("recording-chime");
        receive(&app, state(EngineState::ReplayArmed));
        assert!(app.shell.sounds().is_empty());
        receive(&app, state(EngineState::Recording));
        receive(&app, state(EngineState::Recording));
        assert_eq!(app.shell.last_tray().map(|tray| tray.recording), Some(true));
        receive(&app, state(EngineState::ReplayArmed));
        assert_eq!(
            app.shell.sounds(),
            [Sound::RecordingStarted, Sound::RecordingStopped]
        );
        assert_eq!(app.shell.last_tray(), Some(TrayState::default()));
    }

    #[test]
    fn a_saved_clip_is_listed_and_announced_with_its_game_and_length() {
        let app = TestApp::new("saved-clip");
        app.core.open_library().expect("library");
        let clip = app.clip("saved");
        receive(&app, saved(&clip, SaveOrigin::Replay));
        assert_eq!(app.core.clip_games().expect("games"), ["Jeu"]);
        assert_eq!(app.shell.sounds(), [Sound::Saved]);
        assert_eq!(
            app.shell.toasts(),
            [("Clip sauvegardé".to_owned(), "Jeu · 1:15".to_owned())]
        );
    }

    #[test]
    fn each_way_of_saving_has_its_own_sound() {
        let app = TestApp::new("save-sounds");
        let clip = app.clip("sounds");
        receive(&app, saved(&clip, SaveOrigin::PostRoll));
        receive(&app, saved(&clip, SaveOrigin::Recording));
        assert_eq!(app.shell.sounds(), [Sound::ClipFinished]);
    }

    #[test]
    fn a_clip_still_being_filled_shows_in_the_tray_until_it_ends() {
        let app = TestApp::new("post-roll");
        receive(
            &app,
            EngineEvent::PostRoll {
                ends_in_secs: Some(14.6),
            },
        );
        assert_eq!(
            app.shell.last_tray().map(|tray| tray.clip_in_progress),
            Some(true)
        );
        assert_eq!(
            app.shell.toasts(),
            [("Clip en cours".to_owned(), "+15 s".to_owned())]
        );
        receive(&app, EngineEvent::PostRoll { ends_in_secs: None });
        assert_eq!(app.shell.last_tray(), Some(TrayState::default()));
        assert_eq!(app.shell.toasts().len(), 1);
    }

    #[test]
    fn sounds_and_notifications_stay_quiet_when_turned_off() {
        let app = TestApp::new("quiet");
        app.core
            .update(|settings| {
                settings.feedback = Feedback {
                    sound: false,
                    toast: false,
                };
            })
            .expect("settings");
        receive(&app, state(EngineState::Recording));
        receive(&app, saved(&app.clip("quiet"), SaveOrigin::Replay));
        receive(
            &app,
            crate::status::alert(
                palaclips_engine::events::Severity::Error,
                Localized::new("clip_save_failed"),
            ),
        );
        assert!(app.shell.sounds().is_empty());
        assert!(app.shell.toasts().is_empty());
    }

    #[test]
    fn a_clip_that_could_not_be_saved_is_announced() {
        let app = TestApp::new("not-saved");
        receive(
            &app,
            crate::status::alert(
                palaclips_engine::events::Severity::Error,
                Localized::new("clip_save_failed"),
            ),
        );
        assert_eq!(app.shell.toasts()[0].0, "Clip non sauvegardé");
    }

    #[test]
    fn the_name_of_a_game_is_kept_in_the_settings() {
        let app = TestApp::new("game-name");
        receive(
            &app,
            EngineEvent::GameNamed {
                exe_name: "jeu.exe".into(),
                name: "Mon jeu".into(),
            },
        );
        let reloaded = crate::settings::load(&app.dir.join("settings.json")).settings;
        assert_eq!(reloaded.engine.storage.game_names["jeu.exe"], "Mon jeu");
        assert!(matches!(
            app.shell.events()[0],
            crate::AppEvent::ConfigChanged(_)
        ));
    }
}

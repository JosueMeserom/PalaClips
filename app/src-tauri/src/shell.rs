use palaclips_app_core::hotkeys::Shortcut;
use palaclips_app_core::i18n::Language;
use palaclips_app_core::{AppEvent, Shell, TrayState};
use palaclips_engine::chime::{self, Sound};
use palaclips_engine::events::Localized;
use serde::Serialize;
use tauri::Emitter;
use tauri_plugin_autostart::ManagerExt;
use tauri_plugin_notification::NotificationExt;

use crate::{shortcuts, tray};

#[derive(Debug)]
pub struct TauriShell(pub tauri::AppHandle);

impl TauriShell {
    fn send(&self, name: &str, payload: impl Serialize + Clone) {
        if let Err(error) = self.0.emit(name, payload) {
            tracing::warn!(%error, name, "événement non transmis à l'interface");
        }
    }
}

fn event_name(event: &AppEvent) -> &'static str {
    match event {
        AppEvent::Engine(_) => "engine-event",
        AppEvent::ConfigChanged(_) => "config-changed",
        AppEvent::HotkeysChanged => "hotkeys-changed",
        AppEvent::LibraryChanged(_) => "library-changed",
        AppEvent::CompressChanged(_) => "compress-changed",
        AppEvent::ExportProgress(_) => "export-progress",
        AppEvent::ExportFinished(_) => "export-finished",
    }
}

impl Shell for TauriShell {
    fn emit(&self, event: &AppEvent) {
        let name = event_name(event);
        match event {
            AppEvent::Engine(event) => self.send(name, event),
            AppEvent::ConfigChanged(config) => self.send(name, config),
            AppEvent::HotkeysChanged => self.send(name, ()),
            AppEvent::LibraryChanged(change) => self.send(name, change),
            AppEvent::CompressChanged(job) => self.send(name, job),
            AppEvent::ExportProgress(progress) => self.send(name, progress),
            AppEvent::ExportFinished(finished) => self.send(name, finished),
        }
    }

    fn toast(&self, title: &str, body: &str) {
        let toast = self.0.notification().builder().title(title).body(body);
        if let Err(error) = toast.show() {
            tracing::warn!(%error, "notification non affichée");
        }
    }

    fn play(&self, sound: Sound) {
        chime::play(sound);
    }

    fn refresh_tray_menu(&self, language: Language, state: TrayState) {
        tray::refresh_menu(&self.0, language, state);
    }

    fn refresh_tray_icon(&self, recording: bool) {
        tray::refresh_icon(&self.0, recording);
    }

    fn register_hotkey(&self, shortcut: &Shortcut) -> Result<(), String> {
        shortcuts::register(&self.0, shortcut).map_err(|error| error.to_string())
    }

    fn unregister_hotkey(&self, shortcut: &Shortcut) {
        shortcuts::unregister(&self.0, shortcut);
    }

    fn disable_autostart(&self) -> Result<(), Localized> {
        if palaclips_engine::paths::isolated_dir().is_some() {
            return Ok(());
        }
        self.0.autolaunch().disable().map_err(|error| {
            Localized::new("autostart_not_disabled").with("detail", error.to_string())
        })
    }
}

#[cfg(test)]
mod tests {
    use palaclips_app_core::clips::LibraryChange;
    use palaclips_app_core::compress::{CompressJob, JobState};
    use palaclips_app_core::export::{ExportFinished, ExportProgress};
    use palaclips_engine::events::{EngineEvent, EngineState};
    use palaclips_engine::library::{CompressCodec, CompressPlan};

    use super::*;

    #[test]
    fn the_interface_listens_to_every_event_by_its_name() {
        let listened = include_str!("../../src/lib/ipc.ts");
        for (event, expected) in [
            (
                AppEvent::Engine(EngineEvent::StateChanged {
                    state: EngineState::Idle,
                }),
                "engine-event",
            ),
            (AppEvent::ConfigChanged(Box::default()), "config-changed"),
            (AppEvent::HotkeysChanged, "hotkeys-changed"),
            (
                AppEvent::LibraryChanged(LibraryChange {
                    removed: Vec::new(),
                }),
                "library-changed",
            ),
            (
                AppEvent::CompressChanged(CompressJob {
                    id: 1,
                    source: String::new(),
                    target_bytes: 0,
                    codec: CompressCodec::H264,
                    plan: CompressPlan {
                        width: 0,
                        height: 0,
                        fps: 0,
                        video_kbps: 0,
                        audio_kbps: 0,
                        audio_tracks: 0,
                        copy_bytes: None,
                    },
                    state: JobState::Queued,
                }),
                "compress-changed",
            ),
            (
                AppEvent::ExportProgress(ExportProgress {
                    id: 1,
                    progress: 0.5,
                }),
                "export-progress",
            ),
            (
                AppEvent::ExportFinished(ExportFinished {
                    id: 1,
                    path: None,
                    error: None,
                }),
                "export-finished",
            ),
        ] {
            assert_eq!(event_name(&event), expected);
            assert!(listened.contains(&format!("\"{expected}\"")), "{expected}");
        }
    }
}

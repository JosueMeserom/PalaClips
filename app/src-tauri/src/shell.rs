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
        self.0.emit(name, payload).ok();
    }
}

impl Shell for TauriShell {
    fn emit(&self, event: &AppEvent) {
        match event {
            AppEvent::Engine(event) => self.send("engine-event", event),
            AppEvent::ConfigChanged(config) => self.send("config-changed", config),
            AppEvent::HotkeysChanged => self.send("hotkeys-changed", ()),
            AppEvent::LibraryChanged(change) => self.send("library-changed", change),
            AppEvent::CompressChanged(job) => self.send("compress-changed", job),
            AppEvent::ExportProgress(progress) => self.send("export-progress", progress),
            AppEvent::ExportFinished(finished) => self.send("export-finished", finished),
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

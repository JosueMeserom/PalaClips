use palaclips_engine::engine::EngineHandle;
use palaclips_engine::events::Localized;

use super::AppCore;
use crate::hotkeys::{self, HotkeyAction, Hotkeys, Shortcut};

impl AppCore {
    pub fn unavailable_hotkeys(&self) -> Vec<HotkeyAction> {
        self.unavailable
            .lock()
            .map(|unavailable| unavailable.clone())
            .unwrap_or_default()
    }

    fn action_of(&self, shortcut: &Shortcut) -> Option<HotkeyAction> {
        self.shortcuts.lock().ok().and_then(|shortcuts| {
            shortcuts
                .iter()
                .find(|(_, registered)| registered == shortcut)
                .map(|(action, _)| *action)
        })
    }

    pub fn run_hotkey(&self, shortcut: &Shortcut) {
        let result = match self.action_of(shortcut) {
            Some(HotkeyAction::SaveReplay) => self.engine().and_then(EngineHandle::save_replay),
            Some(HotkeyAction::ToggleRecording) => self.toggle_recording(),
            Some(HotkeyAction::ToggleReplay) => self.toggle_replay(),
            None => return,
        };
        if let Err(error) = result {
            tracing::warn!(%error, "action du raccourci impossible");
        }
    }

    pub(super) fn register_hotkeys(
        &self,
        bindings: &[(HotkeyAction, Shortcut)],
    ) -> Vec<(HotkeyAction, Shortcut)> {
        let mut failed = Vec::new();
        let mut registered = Vec::new();
        for (action, shortcut) in bindings {
            match self.shell.register_hotkey(shortcut) {
                Ok(()) => registered.push((*action, *shortcut)),
                Err(error) => {
                    tracing::warn!(%error, keys = %hotkeys::canonical(shortcut), "raccourci indisponible");
                    failed.push((*action, *shortcut));
                }
            }
        }
        if let Ok(mut shortcuts) = self.shortcuts.lock() {
            *shortcuts = registered;
        }
        if let Ok(mut unavailable) = self.unavailable.lock() {
            *unavailable = failed.iter().map(|(action, _)| *action).collect();
        }
        failed
    }

    pub fn suspend_hotkeys(&self) {
        let shortcuts = self
            .shortcuts
            .lock()
            .map(|mut shortcuts| std::mem::take(&mut *shortcuts))
            .unwrap_or_default();
        for (_, shortcut) in shortcuts {
            self.shell.unregister_hotkey(&shortcut);
        }
    }

    pub fn resume_hotkeys(&self) {
        self.suspend_hotkeys();
        let bindings = hotkeys::validate(&self.hotkeys()).unwrap_or_default();
        self.register_hotkeys(&bindings);
    }

    pub fn set_hotkeys(&self, wanted: &Hotkeys) -> Result<(), Localized> {
        let bindings = hotkeys::validate(wanted)?;
        let previous = hotkeys::validate(&self.hotkeys()).unwrap_or_default();
        self.suspend_hotkeys();
        let failed = self.register_hotkeys(&bindings);
        if !failed.is_empty() {
            self.suspend_hotkeys();
            self.register_hotkeys(&previous);
            let taken: Vec<String> = failed
                .iter()
                .map(|(_, shortcut)| hotkeys::canonical(shortcut))
                .collect();
            return Err(Localized::new("hotkeys_taken").with("keys", taken.join(", ")));
        }
        let saved = Hotkeys::from_bindings(&bindings);
        self.update(|settings| settings.hotkeys = saved)
            .inspect_err(|_| {
                self.suspend_hotkeys();
                self.register_hotkeys(&previous);
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::AppEvent;
    use crate::app::AppPaths;
    use crate::testing::{FakeShell, Scratch, TestApp};

    fn hotkeys(save_replay: &str) -> Hotkeys {
        Hotkeys {
            save_replay: Some(save_replay.to_owned()),
            toggle_replay: None,
            toggle_recording: None,
        }
    }

    #[test]
    fn new_shortcuts_replace_the_old_ones_and_are_saved_in_one_form() {
        let app = TestApp::new("new-hotkeys");
        app.core.resume_hotkeys();
        app.core
            .set_hotkeys(&hotkeys("shift+control+KeyS"))
            .expect("set");
        assert_eq!(app.shell.registered(), ["Ctrl+Shift+S"]);
        assert_eq!(app.core.hotkeys(), hotkeys("Ctrl+Shift+S"));
        assert!(matches!(
            app.shell.events().last(),
            Some(AppEvent::HotkeysChanged)
        ));
    }

    #[test]
    fn a_shortcut_taken_by_another_app_leaves_the_previous_ones_in_place() {
        let app = TestApp::new("taken-hotkey");
        app.core.resume_hotkeys();
        let before = app.shell.registered();
        app.shell.take_shortcut("Ctrl+Shift+S");
        let refused = app
            .core
            .set_hotkeys(&hotkeys("Ctrl+Shift+S"))
            .expect_err("taken");
        assert_eq!(refused.code, "hotkeys_taken");
        assert_eq!(refused.params["keys"], "Ctrl+Shift+S");
        assert_eq!(app.shell.registered(), before);
        assert_eq!(app.core.hotkeys(), Hotkeys::default());
        assert!(app.core.unavailable_hotkeys().is_empty());
    }

    #[test]
    fn shortcuts_that_cannot_be_saved_give_way_to_the_previous_ones() {
        let dir = Scratch::new("unsaved-hotkeys");
        std::fs::write(dir.join("settings.json"), r#"{ "schema_version": 99 }"#).expect("write");
        let shell = FakeShell::default();
        let (core, _) = AppCore::load(Box::new(shell.clone()), AppPaths::Inside(dir.to_path_buf()));
        core.resume_hotkeys();
        let before = shell.registered();
        let refused = core
            .set_hotkeys(&hotkeys("Ctrl+Shift+S"))
            .expect_err("read only");
        assert_eq!(refused.code, "settings_read_only");
        assert_eq!(shell.registered(), before);
        assert_eq!(core.hotkeys(), Hotkeys::default());
    }

    #[test]
    fn a_refused_shortcut_changes_nothing() {
        let app = TestApp::new("refused-hotkey");
        app.core.resume_hotkeys();
        let before = app.shell.registered();
        assert!(app.core.set_hotkeys(&hotkeys("Alt+F4")).is_err());
        assert_eq!(app.shell.registered(), before);
    }

    #[test]
    fn each_shortcut_leads_to_its_own_action_until_it_is_suspended() {
        let app = TestApp::new("hotkey-actions");
        app.core.resume_hotkeys();
        let bindings = hotkeys::validate(&Hotkeys::default()).expect("defaults");
        assert_eq!(bindings.len(), 3);
        for (action, shortcut) in &bindings {
            assert_eq!(app.core.action_of(shortcut), Some(*action));
        }
        let other = hotkeys::validate(&hotkeys("Ctrl+Shift+S")).expect("other");
        assert_eq!(app.core.action_of(&other[0].1), None);
        app.core.suspend_hotkeys();
        assert_eq!(app.core.action_of(&bindings[0].1), None);
    }

    #[test]
    fn suspended_shortcuts_come_back_and_missing_ones_are_reported() {
        let app = TestApp::new("suspended-hotkeys");
        app.core.resume_hotkeys();
        app.core.suspend_hotkeys();
        assert!(app.shell.registered().is_empty());
        app.shell.take_shortcut("Alt+F10");
        app.core.resume_hotkeys();
        assert_eq!(app.shell.registered(), ["Ctrl+Alt+F10", "Ctrl+Alt+F9"]);
        assert_eq!(app.core.unavailable_hotkeys(), [HotkeyAction::SaveReplay]);
    }
}

use palaclips_engine::events::{EngineState, Localized};

use super::AppCore;
use crate::hotkeys::{self, HotkeyAction, Hotkeys, Shortcut};
use crate::status::hotkey_unavailable;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Order {
    SaveReplay,
    StartRecording,
    StopRecording,
    Arm,
    Disarm,
}

fn order(action: HotkeyAction, state: EngineState) -> Order {
    match (action, state) {
        (HotkeyAction::SaveReplay, _) => Order::SaveReplay,
        (HotkeyAction::ToggleRecording, EngineState::Recording) => Order::StopRecording,
        (HotkeyAction::ToggleRecording, _) => Order::StartRecording,
        (HotkeyAction::ToggleReplay, EngineState::Idle) => Order::Arm,
        (HotkeyAction::ToggleReplay, _) => Order::Disarm,
    }
}

impl AppCore {
    pub fn run(&self, action: HotkeyAction) -> palaclips_engine::Result<()> {
        let engine = self.engine()?;
        match order(action, self.state()) {
            Order::SaveReplay => engine.save_replay(),
            Order::StartRecording => engine.start_recording(),
            Order::StopRecording => engine.stop_recording(),
            Order::Arm => engine.arm(),
            Order::Disarm => engine.disarm(),
        }
    }

    fn usable_hotkeys(&self) -> Vec<(HotkeyAction, Shortcut)> {
        hotkeys::validate(&self.hotkeys())
            .inspect_err(|error| {
                tracing::warn!(%error, "raccourcis enregistrés invalides, ceux par défaut les remplacent");
            })
            .or_else(|_| hotkeys::validate(&Hotkeys::default()))
            .unwrap_or_default()
    }

    pub(super) fn start_hotkeys(&self) {
        for (_, shortcut) in self.register_hotkeys(&self.usable_hotkeys()) {
            self.publish(hotkey_unavailable(&hotkeys::canonical(&shortcut)));
        }
    }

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
        let Some(action) = self.action_of(shortcut) else {
            return;
        };
        if let Err(error) = self.run(action) {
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
        self.register_hotkeys(&self.usable_hotkeys());
    }

    pub fn set_hotkeys(&self, wanted: &Hotkeys) -> Result<(), Localized> {
        let bindings = hotkeys::validate(wanted)?;
        let previous = self.usable_hotkeys();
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
    use palaclips_engine::events::EngineEvent;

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
    fn a_shortcut_starts_or_stops_depending_on_what_runs() {
        use EngineState::{Idle, Recording, ReplayArmed};
        for (action, state, expected) in [
            (HotkeyAction::SaveReplay, Idle, Order::SaveReplay),
            (HotkeyAction::SaveReplay, Recording, Order::SaveReplay),
            (HotkeyAction::ToggleRecording, Idle, Order::StartRecording),
            (
                HotkeyAction::ToggleRecording,
                ReplayArmed,
                Order::StartRecording,
            ),
            (
                HotkeyAction::ToggleRecording,
                Recording,
                Order::StopRecording,
            ),
            (HotkeyAction::ToggleReplay, Idle, Order::Arm),
            (HotkeyAction::ToggleReplay, ReplayArmed, Order::Disarm),
        ] {
            assert_eq!(order(action, state), expected, "{action:?} {state:?}");
        }
    }

    #[test]
    fn the_save_shortcut_reaches_the_engine() {
        let app = TestApp::with_engine("save-shortcut");
        app.core.start_hotkeys();
        let save = hotkeys::validate(&Hotkeys::default()).expect("defaults")[0];
        assert_eq!(save.0, HotkeyAction::SaveReplay);
        app.core.run_hotkey(&save.1);
        app.shell.wait_for(|event| {
            matches!(event, AppEvent::Engine(EngineEvent::Alert { text, .. }) if text.code == "clip_save_failed")
        });
    }

    #[test]
    fn saved_shortcuts_that_make_no_sense_never_leave_the_app_without_any() {
        let app = TestApp::new("invalid-hotkeys");
        app.core
            .update(|settings| settings.hotkeys = hotkeys("Banane+F10"))
            .expect("settings");
        let defaults = ["Alt+F10", "Ctrl+Alt+F10", "Ctrl+Alt+F9"];
        app.core.start_hotkeys();
        assert_eq!(app.shell.registered(), defaults);
        app.core.resume_hotkeys();
        assert_eq!(app.shell.registered(), defaults);
    }

    #[test]
    fn a_shortcut_taken_at_launch_is_reported() {
        let app = TestApp::new("taken-at-launch");
        app.shell.take_shortcut("Alt+F10");
        app.core.start_hotkeys();
        let alerts = app.core.status().expect("status").alerts;
        assert_eq!(alerts.len(), 1);
        assert_eq!(alerts[0].text.code, "hotkey_unavailable");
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

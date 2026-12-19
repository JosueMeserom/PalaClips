mod shortcut;

use std::str::FromStr;

use palaclips_engine::events::Localized;
use serde::{Deserialize, Serialize};

pub use shortcut::{Key, Modifiers, Shortcut};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HotkeyAction {
    SaveReplay,
    ToggleReplay,
    ToggleRecording,
}

impl HotkeyAction {
    pub fn text(self) -> Localized {
        match self {
            Self::SaveReplay => Localized::new("action_save_replay"),
            Self::ToggleReplay => Localized::new("action_toggle_replay"),
            Self::ToggleRecording => Localized::new("action_toggle_recording"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Hotkeys {
    pub save_replay: Option<String>,
    pub toggle_replay: Option<String>,
    pub toggle_recording: Option<String>,
}

impl Default for Hotkeys {
    fn default() -> Self {
        Self {
            save_replay: Some("Alt+F10".into()),
            toggle_replay: Some("Ctrl+Alt+F10".into()),
            toggle_recording: Some("Ctrl+Alt+F9".into()),
        }
    }
}

impl Hotkeys {
    pub fn from_bindings(bindings: &[(HotkeyAction, Shortcut)]) -> Self {
        let keys = |wanted| {
            bindings
                .iter()
                .find(|(action, _)| *action == wanted)
                .map(|(_, shortcut)| canonical(shortcut))
        };
        Self {
            save_replay: keys(HotkeyAction::SaveReplay),
            toggle_replay: keys(HotkeyAction::ToggleReplay),
            toggle_recording: keys(HotkeyAction::ToggleRecording),
        }
    }

    pub fn bindings(&self) -> Vec<(HotkeyAction, &str)> {
        [
            (HotkeyAction::SaveReplay, self.save_replay.as_deref()),
            (HotkeyAction::ToggleReplay, self.toggle_replay.as_deref()),
            (
                HotkeyAction::ToggleRecording,
                self.toggle_recording.as_deref(),
            ),
        ]
        .into_iter()
        .filter_map(|(action, keys)| keys.map(|keys| (action, keys)))
        .collect()
    }
}

const SYSTEM_SHORTCUTS: &[(Modifiers, &str)] = &[
    (Modifiers::ALT, "F4"),
    (Modifiers::ALT, "Tab"),
    (Modifiers::ALT, "Escape"),
    (Modifiers::ALT, "Space"),
    (Modifiers::ALT, "Enter"),
    (Modifiers::CTRL, "Escape"),
    (Modifiers::CTRL_SHIFT, "Escape"),
    (Modifiers::CTRL_ALT, "Delete"),
];

pub fn parse(keys: &str) -> Result<Shortcut, Localized> {
    let refused = |text: Localized| Err(text.with("keys", keys));
    let Ok(shortcut) = Shortcut::from_str(keys.trim()) else {
        return refused(Localized::new("hotkey_unrecognized"));
    };
    let Shortcut { modifiers, key } = shortcut;
    if key.code() == "Tab" {
        return refused(Localized::new("hotkey_tab"));
    }
    if modifiers.windows {
        return refused(Localized::new("hotkey_windows_key"));
    }
    if SYSTEM_SHORTCUTS.contains(&(modifiers, key.code())) {
        return refused(Localized::new("hotkey_system"));
    }
    if modifiers == Modifiers::NONE && !key.is_spare_function_key() {
        return refused(Localized::new("hotkey_needs_modifier"));
    }
    if modifiers == Modifiers::SHIFT && key.types_text() {
        return refused(Localized::new("hotkey_shift_types"));
    }
    Ok(shortcut)
}

pub fn canonical(shortcut: &Shortcut) -> String {
    let Shortcut { modifiers, key } = shortcut;
    [
        (modifiers.ctrl, "Ctrl"),
        (modifiers.alt, "Alt"),
        (modifiers.shift, "Shift"),
        (true, key.short_name()),
    ]
    .into_iter()
    .filter_map(|(held, name)| held.then_some(name))
    .collect::<Vec<_>>()
    .join("+")
}

pub fn validate(hotkeys: &Hotkeys) -> Result<Vec<(HotkeyAction, Shortcut)>, Localized> {
    let mut parsed: Vec<(HotkeyAction, Shortcut)> = Vec::new();
    for (action, keys) in hotkeys.bindings() {
        let shortcut = parse(keys)?;
        if let Some((other, _)) = parsed.iter().find(|(_, taken)| *taken == shortcut) {
            return Err(Localized::new("hotkey_duplicate")
                .with("keys", keys)
                .with("action", other.text()));
        }
        parsed.push((action, shortcut));
    }
    Ok(parsed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_hotkeys_are_valid() {
        let parsed = validate(&Hotkeys::default()).expect("defaults");
        assert_eq!(parsed.len(), 3);
        assert_eq!(canonical(&parsed[0].1), "Alt+F10");
        assert_eq!(canonical(&parsed[1].1), "Ctrl+Alt+F10");
        assert_eq!(canonical(&parsed[2].1), "Ctrl+Alt+F9");
    }

    #[test]
    fn canonical_names_parse_back_to_the_same_shortcut() {
        for keys in ["ctrl+shift+s", "Alt+1", "Ctrl+Alt+F9", "F13"] {
            let shortcut = parse(keys).expect(keys);
            assert_eq!(parse(&canonical(&shortcut)).expect("canonical"), shortcut);
        }
        assert_eq!(
            canonical(&parse("ctrl+shift+s").expect("parse")),
            "Ctrl+Shift+S"
        );
    }

    #[test]
    fn reserved_and_game_breaking_shortcuts_are_refused() {
        for keys in [
            "Alt+F4",
            "Alt+Tab",
            "Ctrl+Shift+Escape",
            "Super+G",
            "G",
            "F10",
            "Shift+R",
            "Alt+Enter",
        ] {
            assert!(parse(keys).is_err(), "{keys}");
        }
        assert!(parse("Ctrl+Shift+R").is_ok());
    }

    #[test]
    fn tab_stays_free_for_keyboard_navigation() {
        for keys in ["Shift+Tab", "Ctrl+Tab", "Ctrl+Alt+Tab"] {
            assert!(parse(keys).is_err(), "{keys}");
        }
    }

    #[test]
    fn unreadable_shortcuts_are_refused() {
        assert!(parse("Alt+").is_err());
        assert!(parse("Banane+F10").is_err());
    }

    #[test]
    fn one_shortcut_cannot_serve_two_actions() {
        let hotkeys = Hotkeys {
            save_replay: Some("Alt+F10".into()),
            toggle_replay: Some("alt+f10".into()),
            toggle_recording: None,
        };
        let error = validate(&hotkeys).expect_err("duplicate");
        assert_eq!(error.code, "hotkey_duplicate");
        assert_eq!(error.params["action"]["code"], "action_save_replay");
    }

    #[test]
    fn an_action_can_have_no_shortcut() {
        let hotkeys = Hotkeys {
            save_replay: Some("Alt+F10".into()),
            toggle_replay: None,
            toggle_recording: None,
        };
        assert_eq!(validate(&hotkeys).expect("valid").len(), 1);
    }
}

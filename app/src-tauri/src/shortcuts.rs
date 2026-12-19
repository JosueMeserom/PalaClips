use std::str::FromStr;

use palaclips_app_core::hotkeys::{Modifiers, Shortcut};
use tauri_plugin_global_shortcut::{
    Code, Error, GlobalShortcutExt, Modifiers as PluginModifiers, Shortcut as PluginShortcut,
};

pub fn register(app: &tauri::AppHandle, shortcut: &Shortcut) -> Result<(), Error> {
    match to_plugin(shortcut) {
        Some(shortcut) => app.global_shortcut().register(shortcut),
        None => Err(Error::GlobalHotkey(format!(
            "unknown key {}",
            shortcut.key.code()
        ))),
    }
}

pub fn unregister(app: &tauri::AppHandle, shortcut: &Shortcut) {
    if let Some(shortcut) = to_plugin(shortcut)
        && let Err(error) = app.global_shortcut().unregister(shortcut)
    {
        tracing::warn!(%error, %shortcut, "raccourci non libéré");
    }
}

pub fn from_plugin(shortcut: &PluginShortcut) -> Option<Shortcut> {
    Shortcut::from_str(&shortcut.to_string()).ok()
}

fn to_plugin(shortcut: &Shortcut) -> Option<PluginShortcut> {
    let Modifiers {
        ctrl,
        alt,
        shift,
        windows,
    } = shortcut.modifiers;
    let mut modifiers = PluginModifiers::empty();
    modifiers.set(PluginModifiers::CONTROL, ctrl);
    modifiers.set(PluginModifiers::ALT, alt);
    modifiers.set(PluginModifiers::SHIFT, shift);
    modifiers.set(PluginModifiers::SUPER, windows);
    let key = Code::from_str(shortcut.key.code()).ok()?;
    Some(PluginShortcut::new(Some(modifiers), key))
}

#[cfg(test)]
mod tests {
    use palaclips_app_core::hotkeys::Key;

    use super::*;

    fn assert_read_alike(text: &str) {
        let ours = Shortcut::from_str(text).ok();
        let theirs = PluginShortcut::from_str(text).ok();
        assert_eq!(ours.as_ref().and_then(to_plugin), theirs, "{text}");
        assert_eq!(theirs.as_ref().and_then(from_plugin), ours, "{text}");
    }

    #[test]
    fn every_key_name_is_read_like_the_plugin_does() {
        for (key, others) in Key::all() {
            let code = key.code();
            assert!(Shortcut::from_str(code).is_ok(), "{code}");
            let short = code.trim_start_matches("Key").trim_start_matches("Digit");
            for name in [code, short].iter().chain(others) {
                assert_read_alike(name);
                assert_read_alike(&format!("Ctrl+Alt+{}", name.to_lowercase()));
            }
        }
    }

    #[test]
    fn modifiers_are_read_like_the_plugin_does() {
        for name in [
            "Control",
            "ctrl",
            "CmdOrCtrl",
            "CommandOrControl",
            "CommandOrCtrl",
            "CmdOrControl",
            "Option",
            "ALT",
            "shift",
            "Command",
            "cmd",
            "Super",
            "Meta",
            "Win",
        ] {
            assert_read_alike(&format!("{name}+F10"));
            assert_read_alike(&format!(" {name} + Shift + s "));
        }
    }

    #[test]
    fn malformed_shortcuts_are_refused_like_the_plugin_does() {
        for text in [
            "",
            "+",
            "Alt",
            "Alt+",
            "+F10",
            "Ctrl++",
            "Ctrl+A+B",
            "Ctrl+C+Shift",
            "Ctrl+Alt",
            "Banane+F10",
            "F25",
            "Ctrl+Key",
            "Ctrl+Digit",
            "Ctrl+é",
        ] {
            assert_read_alike(text);
            assert!(Shortcut::from_str(text).is_err(), "{text}");
        }
    }
}

use std::str::FromStr;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Modifiers {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub windows: bool,
}

impl Modifiers {
    pub(super) const NONE: Self = Self {
        ctrl: false,
        alt: false,
        shift: false,
        windows: false,
    };
    pub(super) const ALT: Self = Self {
        alt: true,
        ..Self::NONE
    };
    pub(super) const CTRL: Self = Self {
        ctrl: true,
        ..Self::NONE
    };
    pub(super) const SHIFT: Self = Self {
        shift: true,
        ..Self::NONE
    };
    pub(super) const CTRL_SHIFT: Self = Self {
        shift: true,
        ..Self::CTRL
    };
    pub(super) const CTRL_ALT: Self = Self {
        alt: true,
        ..Self::CTRL
    };

    fn add(&mut self, name: &str) -> bool {
        match name {
            "CONTROL" | "CTRL" | "COMMANDORCONTROL" | "COMMANDORCTRL" | "CMDORCTRL"
            | "CMDORCONTROL" => self.ctrl = true,
            "OPTION" | "ALT" => self.alt = true,
            "SHIFT" => self.shift = true,
            "COMMAND" | "CMD" | "SUPER" => self.windows = true,
            _ => return false,
        }
        true
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Key(&'static str);

impl Key {
    pub fn code(self) -> &'static str {
        self.0
    }

    pub fn all() -> impl Iterator<Item = (Self, &'static [&'static str])> {
        KEYS.iter().map(|(code, others)| (Self(code), *others))
    }

    fn named(name: &str) -> Option<Self> {
        let wanted = name.to_uppercase();
        Self::all()
            .find(|(key, others)| {
                key.0.eq_ignore_ascii_case(&wanted)
                    || key.short_name().eq_ignore_ascii_case(&wanted)
                    || others.contains(&wanted.as_str())
            })
            .map(|(key, _)| key)
    }

    pub(super) fn short_name(self) -> &'static str {
        self.0
            .strip_prefix("Key")
            .or_else(|| self.0.strip_prefix("Digit"))
            .unwrap_or(self.0)
    }

    pub(super) fn types_text(self) -> bool {
        self.short_name() != self.0
            || matches!(
                self.0,
                "Space"
                    | "Minus"
                    | "Equal"
                    | "Comma"
                    | "Period"
                    | "Slash"
                    | "Semicolon"
                    | "Quote"
                    | "Backquote"
                    | "BracketLeft"
                    | "BracketRight"
                    | "Backslash"
            )
    }

    pub(super) fn is_spare_function_key(self) -> bool {
        self.0
            .strip_prefix('F')
            .and_then(|number| number.parse::<u8>().ok())
            .is_some_and(|number| number >= 13)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shortcut {
    pub modifiers: Modifiers,
    pub key: Key,
}

impl FromStr for Shortcut {
    type Err = ();

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let mut modifiers = Modifiers::default();
        let mut names = text.split('+').map(str::trim).peekable();
        while let Some(name) = names.next() {
            if names.peek().is_none() {
                let key = Key::named(name).ok_or(())?;
                return Ok(Self { modifiers, key });
            }
            if !modifiers.add(&name.to_uppercase()) {
                return Err(());
            }
        }
        Err(())
    }
}

const KEYS: &[(&str, &[&str])] = &[
    ("Backquote", &["`"]),
    ("Backslash", &["\\"]),
    ("BracketLeft", &["["]),
    ("BracketRight", &["]"]),
    ("Pause", &["PAUSEBREAK"]),
    ("Comma", &[","]),
    ("Digit0", &[]),
    ("Digit1", &[]),
    ("Digit2", &[]),
    ("Digit3", &[]),
    ("Digit4", &[]),
    ("Digit5", &[]),
    ("Digit6", &[]),
    ("Digit7", &[]),
    ("Digit8", &[]),
    ("Digit9", &[]),
    ("Equal", &["="]),
    ("KeyA", &[]),
    ("KeyB", &[]),
    ("KeyC", &[]),
    ("KeyD", &[]),
    ("KeyE", &[]),
    ("KeyF", &[]),
    ("KeyG", &[]),
    ("KeyH", &[]),
    ("KeyI", &[]),
    ("KeyJ", &[]),
    ("KeyK", &[]),
    ("KeyL", &[]),
    ("KeyM", &[]),
    ("KeyN", &[]),
    ("KeyO", &[]),
    ("KeyP", &[]),
    ("KeyQ", &[]),
    ("KeyR", &[]),
    ("KeyS", &[]),
    ("KeyT", &[]),
    ("KeyU", &[]),
    ("KeyV", &[]),
    ("KeyW", &[]),
    ("KeyX", &[]),
    ("KeyY", &[]),
    ("KeyZ", &[]),
    ("Minus", &["-"]),
    ("Period", &["."]),
    ("Quote", &["'"]),
    ("Semicolon", &[";"]),
    ("Slash", &["/"]),
    ("Backspace", &[]),
    ("CapsLock", &[]),
    ("Enter", &[]),
    ("Space", &[]),
    ("Tab", &[]),
    ("Delete", &[]),
    ("End", &[]),
    ("Home", &[]),
    ("Insert", &[]),
    ("PageDown", &[]),
    ("PageUp", &[]),
    ("PrintScreen", &[]),
    ("ScrollLock", &[]),
    ("ArrowDown", &["DOWN"]),
    ("ArrowLeft", &["LEFT"]),
    ("ArrowRight", &["RIGHT"]),
    ("ArrowUp", &["UP"]),
    ("NumLock", &[]),
    ("Numpad0", &["NUM0"]),
    ("Numpad1", &["NUM1"]),
    ("Numpad2", &["NUM2"]),
    ("Numpad3", &["NUM3"]),
    ("Numpad4", &["NUM4"]),
    ("Numpad5", &["NUM5"]),
    ("Numpad6", &["NUM6"]),
    ("Numpad7", &["NUM7"]),
    ("Numpad8", &["NUM8"]),
    ("Numpad9", &["NUM9"]),
    ("NumpadAdd", &["NUMADD", "NUMPADPLUS", "NUMPLUS"]),
    ("NumpadDecimal", &["NUMDECIMAL"]),
    ("NumpadDivide", &["NUMDIVIDE"]),
    ("NumpadEnter", &["NUMENTER"]),
    ("NumpadEqual", &["NUMEQUAL"]),
    ("NumpadMultiply", &["NUMMULTIPLY"]),
    ("NumpadSubtract", &["NUMSUBTRACT"]),
    ("Escape", &["ESC"]),
    ("F1", &[]),
    ("F2", &[]),
    ("F3", &[]),
    ("F4", &[]),
    ("F5", &[]),
    ("F6", &[]),
    ("F7", &[]),
    ("F8", &[]),
    ("F9", &[]),
    ("F10", &[]),
    ("F11", &[]),
    ("F12", &[]),
    ("F13", &[]),
    ("F14", &[]),
    ("F15", &[]),
    ("F16", &[]),
    ("F17", &[]),
    ("F18", &[]),
    ("F19", &[]),
    ("F20", &[]),
    ("F21", &[]),
    ("F22", &[]),
    ("F23", &[]),
    ("F24", &[]),
    ("AudioVolumeDown", &["VOLUMEDOWN"]),
    ("AudioVolumeUp", &["VOLUMEUP"]),
    ("AudioVolumeMute", &["VOLUMEMUTE"]),
    ("MediaPlay", &[]),
    ("MediaPause", &[]),
    ("MediaPlayPause", &[]),
    ("MediaStop", &[]),
    ("MediaTrackNext", &[]),
    ("MediaTrackPrevious", &["MEDIATRACKPREV"]),
];

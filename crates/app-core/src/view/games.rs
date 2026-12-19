use std::collections::{BTreeMap, HashSet};

use palaclips_engine::capture::TargetInfo;
use palaclips_engine::config::GameSettings;
use palaclips_engine::games::exe_stem;
use palaclips_engine::sources::AppSession;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GameRole {
    Always,
    Ignored,
}

pub fn role_of(games: &GameSettings, exe: &str) -> Option<GameRole> {
    if lists(&games.always, exe) {
        Some(GameRole::Always)
    } else {
        lists(&games.ignored, exe).then_some(GameRole::Ignored)
    }
}

pub fn with_role(games: &GameSettings, exe: &str, role: Option<GameRole>) -> GameSettings {
    let mut next = games.clone();
    if role.is_some() && role_of(games, exe) == role {
        return next;
    }
    next.always.retain(|listed| !same_exe(listed, exe));
    next.ignored.retain(|listed| !same_exe(listed, exe));
    let list = match role {
        Some(GameRole::Always) => &mut next.always,
        Some(GameRole::Ignored) => &mut next.ignored,
        None => return next,
    };
    list.push(exe.to_owned());
    list.sort_by_key(|listed| listed.to_lowercase());
    next
}

fn lists(list: &[String], exe: &str) -> bool {
    list.iter().any(|listed| same_exe(listed, exe))
}

fn same_exe(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KnownApp {
    pub exe: String,
    pub name: String,
    pub process_id: Option<u32>,
}

pub fn known_apps(
    game_names: &BTreeMap<String, String>,
    sessions: &[AppSession],
    targets: &[TargetInfo],
    listed: &[String],
) -> Vec<KnownApp> {
    let playing = sessions.iter().map(|session| {
        (
            &session.exe_name,
            &*session.app_name,
            Some(session.process_id),
        )
    });
    let windows = targets.iter().filter_map(|target| match target {
        TargetInfo::Window {
            exe_name,
            app_name,
            process_id,
            ..
        } => Some((exe_name, &**app_name, Some(*process_id))),
        TargetInfo::Monitor { .. } => None,
    });
    let closed = game_names
        .keys()
        .chain(listed)
        .map(|exe| (exe, exe_stem(exe), None));
    let mut seen = HashSet::new();
    playing
        .chain(windows)
        .chain(closed)
        .filter_map(|(exe, name, process_id)| {
            let key = exe.to_lowercase();
            let name = game_names.get(&key).map_or(name, String::as_str);
            seen.insert(key).then(|| KnownApp {
                exe: exe.clone(),
                name: name.to_owned(),
                process_id,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lists_of(always: &[&str], ignored: &[&str]) -> GameSettings {
        let owned = |list: &[&str]| list.iter().map(|exe| (*exe).to_owned()).collect();
        GameSettings {
            always: owned(always),
            ignored: owned(ignored),
        }
    }

    fn games() -> GameSettings {
        lists_of(&["DeltaForceClient-Win64-Shipping.exe"], &["Tools3000.exe"])
    }

    #[test]
    fn an_app_changes_list_whatever_its_case() {
        let next = with_role(&games(), "tools3000.exe", Some(GameRole::Always));
        let always = ["DeltaForceClient-Win64-Shipping.exe", "tools3000.exe"];
        assert_eq!(next, lists_of(&always, &[]));
        assert_eq!(role_of(&next, "TOOLS3000.EXE"), Some(GameRole::Always));
    }

    #[test]
    fn a_choice_made_again_or_undone_changes_nothing() {
        let two = lists_of(&["a.exe", "B.exe"], &[]);
        let always = |games: &GameSettings| with_role(games, "a.exe", Some(GameRole::Always));
        assert_eq!(always(&two), two);
        let ignored = with_role(&two, "a.exe", Some(GameRole::Ignored));
        assert_eq!(always(&ignored), two);
        assert_eq!(always(&with_role(&two, "a.exe", None)), two);
    }

    #[test]
    fn a_removed_app_is_in_no_list() {
        let next = with_role(&games(), "TOOLS3000.exe", None);
        assert!(next.ignored.is_empty());
        assert_eq!(role_of(&next, "Tools3000.exe"), None);
    }

    fn window() -> TargetInfo {
        TargetInfo::Window {
            exe_name: "discord.exe".into(),
            app_name: "Discord".into(),
            title: "Discord".into(),
            process_id: 8,
            width: 800,
            height: 600,
            minimized: false,
        }
    }

    fn known(exe: &str, name: &str, process_id: Option<u32>) -> KnownApp {
        KnownApp {
            exe: exe.into(),
            name: name.into(),
            process_id,
        }
    }

    #[test]
    fn an_app_is_known_once() {
        let session = AppSession {
            exe_name: "Discord.exe".into(),
            app_name: "Discord".into(),
            process_id: 7,
            peak: 0.0,
        };
        let listed = ["DISCORD.EXE".into()];
        let apps = known_apps(&BTreeMap::new(), &[session], &[window()], &listed);
        assert_eq!(apps, [known("Discord.exe", "Discord", Some(7))]);
    }

    #[test]
    fn an_app_is_known_by_its_window_but_not_by_a_screen() {
        let screen = TargetInfo::Monitor {
            device_name: r"\\.\DISPLAY1".into(),
            monitor_path: None,
            name: "Screen".into(),
            width: 2560,
            height: 1440,
            refresh_rate: 240,
            primary: true,
        };
        let apps = known_apps(&BTreeMap::new(), &[], &[window(), screen], &[]);
        assert_eq!(apps, [known("discord.exe", "Discord", Some(8))]);
    }

    #[test]
    fn a_closed_app_taken_for_a_game_is_still_known() {
        let names = BTreeMap::from([("tools3000.exe".to_owned(), "Tools".to_owned())]);
        let apps = known_apps(&names, &[], &[], &["cs2.exe".into()]);
        let expected = [
            known("tools3000.exe", "Tools", None),
            known("cs2.exe", "cs2", None),
        ];
        assert_eq!(apps, expected);
    }
}

use palaclips_engine::config::AudioSettings;
use palaclips_engine::events::TrackKind;

use crate::i18n::Language;
use crate::settings::default_names;

const APP_COLORS: u32 = 11;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrackColor {
    Mix,
    Microphone,
    Game,
    Application(u32),
}

pub fn kind_of_title(title: &str, audio: Option<&AudioSettings>) -> TrackKind {
    audio
        .and_then(|audio| {
            named(
                title,
                [
                    audio.full_mix_label.as_deref(),
                    audio.microphone_label.as_deref(),
                    audio.game_label.as_deref(),
                ],
            )
        })
        .or_else(|| {
            [Language::Fr, Language::En]
                .map(default_names)
                .iter()
                .find_map(|names| {
                    named(
                        title,
                        [&names.mix, &names.microphone, &names.game].map(|name| Some(&**name)),
                    )
                })
        })
        .unwrap_or(TrackKind::Application)
}

fn named(title: &str, [mix, microphone, game]: [Option<&str>; 3]) -> Option<TrackKind> {
    [
        (mix, TrackKind::Mix),
        (microphone, TrackKind::Microphone),
        (game, TrackKind::Game),
    ]
    .into_iter()
    .find_map(|(name, kind)| (name == Some(title)).then_some(kind))
}

pub fn chosen_name(name: &str, default_name: &str) -> Option<String> {
    (name != default_name).then(|| name.to_owned())
}

pub fn track_color(kind: TrackKind, title: &str, app_order: &[String]) -> TrackColor {
    match kind {
        TrackKind::Mix => TrackColor::Mix,
        TrackKind::Microphone => TrackColor::Microphone,
        TrackKind::Game => TrackColor::Game,
        TrackKind::Application => {
            let place = app_order.iter().position(|app| app == title);
            let slot = place.map_or_else(|| hash(title), |place| place as u32);
            TrackColor::Application(slot % APP_COLORS)
        }
    }
}

fn hash(text: &str) -> u32 {
    let mut units = [0; 2];
    text.chars().fold(0_u32, |value, char| {
        let first = char.encode_utf16(&mut units)[0];
        value.wrapping_mul(31).wrapping_add(u32::from(first))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SLOTS_OF_THE_WEB_INTERFACE: [(&str, u32); 4] = [
        ("Discord", 1),
        ("Spotify", 7),
        ("Mozilla Firefox", 10),
        ("Écoute \u{1F3A7} zoé", 4),
    ];

    #[test]
    fn a_track_is_known_by_its_name_in_either_language() {
        for (title, kind) in [
            ("Mix complet", TrackKind::Mix),
            ("Full mix", TrackKind::Mix),
            ("Micro", TrackKind::Microphone),
            ("Mic", TrackKind::Microphone),
            ("Jeu", TrackKind::Game),
            ("Game", TrackKind::Game),
            ("Discord", TrackKind::Application),
        ] {
            assert_eq!(kind_of_title(title, None), kind, "{title}");
        }
    }

    #[test]
    fn a_chosen_name_wins_over_the_default_ones() {
        let audio = AudioSettings {
            full_mix_label: Some("Jeu".into()),
            game_label: Some("Partie".into()),
            ..AudioSettings::default()
        };
        assert_eq!(kind_of_title("Jeu", Some(&audio)), TrackKind::Mix);
        assert_eq!(kind_of_title("Partie", Some(&audio)), TrackKind::Game);
        assert_eq!(kind_of_title("Micro", Some(&audio)), TrackKind::Microphone);
    }

    #[test]
    fn a_name_equal_to_the_default_is_not_a_choice() {
        assert_eq!(chosen_name("Micro", "Micro"), None);
        assert_eq!(chosen_name("Voix", "Micro"), Some("Voix".into()));
    }

    #[test]
    fn an_app_keeps_its_color_by_place_then_by_name() {
        let order: Vec<String> = (0..12).map(|index| format!("app{index}")).collect();
        let color = |title: &str| track_color(TrackKind::Application, title, &order);
        assert_eq!(color("app1"), TrackColor::Application(1));
        assert_eq!(color("app11"), TrackColor::Application(0));
        for (title, slot) in SLOTS_OF_THE_WEB_INTERFACE {
            assert_eq!(color(title), TrackColor::Application(slot), "{title}");
        }
        assert_eq!(track_color(TrackKind::Mix, "app1", &order), TrackColor::Mix);
    }
}

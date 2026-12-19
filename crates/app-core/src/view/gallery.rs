use std::ops::Range;

use palaclips_engine::library::{Clip, ClipSort};

use crate::i18n::{Language, text};
use crate::view::format::day_and_month;
use crate::view::time::Zone;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Period {
    #[default]
    All,
    Today,
    Week,
    Month,
}

#[derive(Debug, Clone)]
pub struct Calendar {
    pub language: Language,
    pub zone: Zone,
    pub now_ms: u64,
}

impl Calendar {
    pub fn since_ms(&self, period: Period) -> Option<u64> {
        let days = match period {
            Period::All => return None,
            Period::Today => 0,
            Period::Week => 6,
            Period::Month => 29,
        };
        Some(self.zone.start_of_day_before(self.now_ms, days))
    }

    pub fn day_label(&self, ms: u64) -> String {
        if self.same_day(ms, self.now_ms) {
            return text(self.language, "gallery.today");
        }
        if self.zone.start_of_day(ms) == self.zone.start_of_day_before(self.now_ms, 1) {
            return text(self.language, "gallery.yesterday");
        }
        let label = day_and_month(self.language, &self.zone, ms);
        let year = self.zone.local(ms).year;
        if year == self.zone.local(self.now_ms).year {
            return label;
        }
        match self.language {
            Language::Fr => format!("{label} {year}"),
            Language::En => format!("{label}, {year}"),
        }
    }

    fn same_day(&self, a: u64, b: u64) -> bool {
        self.zone.start_of_day(a) == self.zone.start_of_day(b)
    }
}

pub fn auto_named(clip: &Clip) -> bool {
    clip.name
        .strip_prefix(clip.game.as_str())
        .and_then(|rest| strip_pattern(rest, "_0000-00-00_00-00-00"))
        .is_some_and(|rest| {
            let rest = rest.strip_prefix("_replay").unwrap_or(rest);
            rest.is_empty()
                || rest.strip_prefix('_').is_some_and(|number| {
                    !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit())
                })
        })
}

fn strip_pattern<'a>(text: &'a str, pattern: &str) -> Option<&'a str> {
    let (start, rest) = text.split_at_checked(pattern.len())?;
    let matches = start.bytes().zip(pattern.bytes()).all(|(byte, expected)| {
        if expected == b'0' {
            byte.is_ascii_digit()
        } else {
            byte == expected
        }
    });
    matches.then_some(rest)
}

pub fn clip_title(language: Language, clip: &Clip) -> String {
    if !auto_named(clip) {
        clip.name.clone()
    } else if clip.game.is_empty() {
        text(language, "clips.fallbackName")
    } else {
        clip.game.clone()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GridRow {
    Day { label: String, count: usize },
    Cards(Range<usize>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Left,
    Right,
    Up,
    Down,
}

pub fn grid_rows(
    clips: &[Clip],
    columns: usize,
    sort: ClipSort,
    calendar: &Calendar,
) -> Vec<GridRow> {
    let by_day = matches!(sort, ClipSort::Newest | ClipSort::Oldest);
    let mut rows = Vec::new();
    let mut first = 0;
    for group in clips.chunk_by(|a, b| !by_day || calendar.same_day(a.modified_ms, b.modified_ms)) {
        if by_day {
            rows.push(GridRow::Day {
                label: calendar.day_label(group[0].modified_ms),
                count: group.len(),
            });
        }
        let end = first + group.len();
        rows.extend(
            (first..end)
                .step_by(columns.max(1))
                .map(|start| GridRow::Cards(start..end.min(start + columns.max(1)))),
        );
        first = end;
    }
    rows
}

pub fn neighbour(rows: &[GridRow], index: usize, step: Step) -> usize {
    let cards: Vec<&Range<usize>> = rows
        .iter()
        .filter_map(|row| match row {
            GridRow::Cards(cards) => Some(cards),
            GridRow::Day { .. } => None,
        })
        .collect();
    let last = cards.last().map_or(0, |cards| cards.end - 1);
    let row = cards.iter().position(|cards| cards.contains(&index));
    let target = match step {
        Step::Left => return index.saturating_sub(1),
        Step::Right => return last.min(index + 1),
        Step::Up => row.and_then(|row| row.checked_sub(1)),
        Step::Down => row.map(|row| row + 1),
    };
    match (row, target.and_then(|target| cards.get(target))) {
        (Some(row), Some(target)) => (target.start + index - cards[row].start).min(target.end - 1),
        _ => index,
    }
}

#[cfg(test)]
mod tests {
    use palaclips_engine::library::ClipKind;
    use palaclips_engine::paths;
    use serde_json::Value;

    use super::*;
    use crate::testing::Scratch;

    const HOUR_MS: u64 = 3_600_000;
    const NOON_AFTER_SPRING_CHANGE: u64 = 1_774_778_400_000;

    fn clip(game: &str, name: &str, modified_ms: u64) -> Clip {
        Clip {
            path: format!("C:\\Clips\\{name}.mp4"),
            name: name.into(),
            game: game.into(),
            kind: ClipKind::Replay,
            modified_ms,
            size_bytes: 1,
            duration_secs: 30.0,
            fps: 60.0,
            tracks: Vec::new(),
            thumbnail: None,
            favorite: false,
        }
    }

    fn calendar(language: Language, now_ms: u64) -> Calendar {
        Calendar {
            language,
            zone: Zone::named("Romance Standard Time"),
            now_ms,
        }
    }

    fn expected() -> (Value, u64) {
        let expected: Value =
            serde_json::from_str(include_str!("../../fixtures/formats.json")).expect("formats");
        let now = expected["now"].as_u64().expect("now");
        (expected, now)
    }

    #[test]
    fn days_are_named_like_the_web_interface() {
        let (expected, now) = expected();
        for (language, name) in [(Language::Fr, "fr"), (Language::En, "en")] {
            let calendar = calendar(language, now);
            for case in expected[name]["days"].as_array().expect("days") {
                let shown = calendar.day_label(case[0].as_u64().expect("date"));
                assert_eq!(Value::from(shown), case[1], "{case}");
            }
        }
    }

    #[test]
    fn periods_start_at_midnight() {
        let (expected, now) = expected();
        let calendar = calendar(Language::Fr, now);
        let since = [Period::All, Period::Today, Period::Week, Period::Month]
            .map(|period| Value::from(calendar.since_ms(period)));
        let cases = expected["since"].as_array().expect("since");
        assert_eq!(cases.len(), since.len());
        for (case, since) in cases.iter().zip(since) {
            assert_eq!(case[1], since, "{case}");
        }
    }

    #[test]
    fn a_short_day_does_not_shift_yesterday_nor_the_week() {
        let monday = calendar(Language::En, NOON_AFTER_SPRING_CHANGE + 24 * HOUR_MS);
        let sunday_midnight = NOON_AFTER_SPRING_CHANGE - 11 * HOUR_MS;
        assert_eq!(monday.day_label(sunday_midnight), "Yesterday");
        assert_eq!(monday.day_label(sunday_midnight - 1), "Mar 28");
        assert_eq!(
            monday.since_ms(Period::Week),
            Some(sunday_midnight - 5 * 24 * HOUR_MS)
        );
    }

    #[test]
    fn a_clip_with_an_automatic_name_is_titled_by_its_game() {
        let title = |game: &str, name: &str| clip_title(Language::Fr, &clip(game, name, 0));
        assert_eq!(
            title("Fortnite", "Fortnite_2026-12-19_14-05-09"),
            "Fortnite"
        );
        assert_eq!(
            title("Fortnite", "Fortnite_2026-12-19_14-05-09_replay"),
            "Fortnite"
        );
        assert_eq!(title("A_B", "A_B_2026-12-19_14-05-09_replay_12"), "A_B");
        assert_eq!(
            title("", "_2026-12-19_14-05-09"),
            text(Language::Fr, "clips.fallbackName")
        );
    }

    #[test]
    fn the_names_given_by_the_engine_are_automatic() {
        let dir = Scratch::new("automatic-names");
        let stamp = paths::local_timestamp();
        std::fs::create_dir(dir.join("A_B")).expect("folder");
        for _ in 0..2 {
            for path in [
                paths::replay_clip_path(&dir, "A_B", &stamp),
                paths::recording_path(&dir, "A_B", &stamp),
            ] {
                std::fs::write(&path, b"").expect("clip");
                let name = path.file_stem().expect("stem").to_string_lossy();
                assert!(auto_named(&clip("A_B", &name, 0)), "{name}");
            }
        }
    }

    #[test]
    fn a_renamed_clip_keeps_its_name() {
        for name in [
            "Victoire",
            "Valorant_2026-12-19_14-05-09",
            "Fortnite_2026-12-19_14-05",
            "Fortnite_2026-12-19_14-05-09_",
            "Fortnite_2026-12-19_14-05-09_final",
            "Fortnite_2026-12-19_14-05-0é",
        ] {
            assert_eq!(clip_title(Language::Fr, &clip("Fortnite", name, 0)), name);
        }
    }

    fn cards(rows: &[GridRow]) -> Vec<Range<usize>> {
        rows.iter()
            .filter_map(|row| match row {
                GridRow::Cards(cards) => Some(cards.clone()),
                GridRow::Day { .. } => None,
            })
            .collect()
    }

    #[test]
    fn clips_are_grouped_by_day_only_when_sorted_by_date() {
        let (_, now) = expected();
        let calendar = calendar(Language::En, now);
        let clips: Vec<Clip> = [0, 1, 2, 24, 25]
            .map(|hours| clip("", "a", now - hours * HOUR_MS))
            .into();
        let rows = grid_rows(&clips, 2, ClipSort::Newest, &calendar);
        let day = |label: &str, count| GridRow::Day {
            label: label.into(),
            count,
        };
        assert_eq!(
            rows,
            [
                day("Today", 3),
                GridRow::Cards(0..2),
                GridRow::Cards(2..3),
                day("Yesterday", 2),
                GridRow::Cards(3..5),
            ]
        );
        let rows = grid_rows(&clips, 2, ClipSort::Largest, &calendar);
        assert_eq!(cards(&rows), [0..2, 2..4, 4..5]);
        assert_eq!(rows.len(), 3);
        assert!(grid_rows(&[], 2, ClipSort::Newest, &calendar).is_empty());
    }

    #[test]
    fn arrows_move_through_rows_of_different_lengths() {
        let day = || GridRow::Day {
            label: String::new(),
            count: 0,
        };
        let rows = [
            day(),
            GridRow::Cards(0..3),
            GridRow::Cards(3..4),
            day(),
            GridRow::Cards(4..7),
        ];
        let moves = |index, step| neighbour(&rows, index, step);
        assert_eq!(moves(2, Step::Down), 3);
        assert_eq!(moves(3, Step::Down), 4);
        assert_eq!(moves(6, Step::Up), 3);
        assert_eq!(moves(3, Step::Up), 0);
        assert_eq!(moves(1, Step::Up), 1);
        assert_eq!(moves(5, Step::Down), 5);
        assert_eq!(moves(0, Step::Left), 0);
        assert_eq!(moves(2, Step::Right), 3);
        assert_eq!(moves(6, Step::Right), 6);
        assert_eq!(neighbour(&[], 0, Step::Right), 0);
    }
}

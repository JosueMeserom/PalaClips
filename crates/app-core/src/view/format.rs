use crate::i18n::{Language, phrase, text};
use crate::view::time::Zone;

const KIB: f64 = 1024.0;
const MIB: f64 = KIB * 1024.0;
const GIB: f64 = MIB * 1024.0;
const TIB: f64 = GIB * 1024.0;
pub(crate) const SILENT_DB: f64 = -60.0;
const MINUS_INFINITY: &str = "\u{2212}\u{221e}";

const MONTHS_FR: [&str; 12] = [
    "janv.", "févr.", "mars", "avr.", "mai", "juin", "juil.", "août", "sept.", "oct.", "nov.",
    "déc.",
];
const MONTHS_EN: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

pub fn clock(total_seconds: f64) -> String {
    let seconds = total_seconds.max(0.0) as u64;
    let (hours, minutes, rest) = (seconds / 3600, seconds % 3600 / 60, seconds % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{rest:02}")
    } else {
        format!("{minutes:02}:{rest:02}")
    }
}

pub fn precise_time(seconds: f64, fps: f64) -> String {
    let rate = if fps > 0.0 { fps } else { 60.0 };
    let seconds = seconds.max(0.0);
    let frames = (seconds.fract() * rate + 1e-6) as u64;
    let whole = seconds as u64;
    format!("{:02}:{:02}.{frames:02}", whole / 60, whole % 60)
}

pub fn number(language: Language, value: f64, max_decimals: usize) -> String {
    if !value.is_finite() {
        return value.to_string();
    }
    let (group, point) = match language {
        Language::Fr => ('\u{202f}', ','),
        Language::En => (',', '.'),
    };
    let (whole, decimals) = rounded_digits(value.abs(), max_decimals);
    let mut shown = String::new();
    if value.is_sign_negative() {
        shown.push('-');
    }
    for (place, digit) in whole.chars().enumerate() {
        if place > 0 && (whole.len() - place).is_multiple_of(3) {
            shown.push(group);
        }
        shown.push(digit);
    }
    if !decimals.is_empty() {
        shown.push(point);
        shown.push_str(&decimals);
    }
    shown
}

fn rounded_digits(value: f64, max_decimals: usize) -> (String, String) {
    let exact = value.to_string();
    let (whole, decimals) = exact.split_once('.').unwrap_or((&exact, ""));
    let kept = decimals.len().min(max_decimals);
    let rounds_up = decimals
        .as_bytes()
        .get(kept)
        .is_some_and(|digit| *digit >= b'5');
    let mut digits = format!("0{whole}{}", &decimals[..kept]).into_bytes();
    if rounds_up {
        for digit in digits.iter_mut().rev() {
            if *digit < b'9' {
                *digit += 1;
                break;
            }
            *digit = b'0';
        }
    }
    let digits: String = digits.into_iter().map(char::from).collect();
    let (whole, decimals) = digits.split_at(digits.len() - kept);
    let whole = whole.trim_start_matches('0');
    (
        if whole.is_empty() { "0" } else { whole }.to_owned(),
        decimals.trim_end_matches('0').to_owned(),
    )
}

pub fn bytes(language: Language, value: u64, megabyte_decimals: usize) -> String {
    let value = value as f64;
    let (key, unit, decimals) = if value >= TIB {
        ("units.tb", TIB, 1)
    } else if value >= GIB {
        ("units.gb", GIB, 1)
    } else if value >= MIB {
        ("units.mb", MIB, megabyte_decimals)
    } else {
        ("units.kb", KIB, 0)
    };
    let shown = number(language, value / unit, decimals);
    phrase(language, key, &[("value", shown.into())])
}

pub fn decibels(linear: f64) -> f64 {
    if linear > 0.0 {
        20.0 * linear.log10()
    } else {
        f64::NEG_INFINITY
    }
}

pub fn decibel_label(language: Language, db: f64) -> String {
    if !db.is_finite() || db <= SILENT_DB {
        return MINUS_INFINITY.to_owned();
    }
    let shown = number(language, db, 1).replace('-', "\u{2212}");
    phrase(language, "units.db", &[("value", shown.into())])
}

pub fn relative_time(language: Language, zone: &Zone, ms: u64, now_ms: u64) -> String {
    let elapsed_ms = now_ms.saturating_sub(ms);
    let minutes = (elapsed_ms + 30_000) / 60_000;
    let hours = (minutes + 30) / 60;
    if minutes < 1 {
        text(language, "time.now")
    } else if minutes < 60 {
        phrase(language, "time.minutesAgo", &[("count", minutes.into())])
    } else if hours < 24 {
        phrase(language, "time.hoursAgo", &[("count", hours.into())])
    } else {
        day_and_month(language, zone, ms)
    }
}

pub fn day_and_month(language: Language, zone: &Zone, ms: u64) -> String {
    let local = zone.local(ms);
    let month = usize::from(local.month.clamp(1, 12)) - 1;
    match language {
        Language::Fr => format!("{} {}", local.day, MONTHS_FR[month]),
        Language::En => format!("{} {}", MONTHS_EN[month], local.day),
    }
}

pub fn time_of_day(language: Language, zone: &Zone, ms: u64) -> String {
    let local = zone.local(ms);
    match language {
        Language::Fr => format!("{:02}:{:02}", local.hour, local.minute),
        Language::En => {
            let half = if local.hour < 12 { "AM" } else { "PM" };
            let hour = (local.hour + 11) % 12 + 1;
            format!("{hour:02}:{:02} {half}", local.minute)
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;

    const LANGUAGES: [(Language, &str); 2] = [(Language::Fr, "fr"), (Language::En, "en")];

    fn expected() -> Value {
        serde_json::from_str(include_str!("../../fixtures/formats.json")).expect("formats")
    }

    fn check(cases: &Value, shown: impl Fn(&[Value]) -> String) {
        let cases = cases.as_array().expect("cases");
        assert!(!cases.is_empty());
        for case in cases {
            let case = case.as_array().expect("case");
            let (text, input) = case.split_last().expect("expected text");
            assert_eq!(Value::from(shown(input)), *text, "{input:?}");
        }
    }

    fn float(value: &Value) -> f64 {
        value.as_f64().expect("number")
    }

    fn integer(value: &Value) -> u64 {
        value.as_u64().expect("integer")
    }

    #[test]
    fn durations_are_shown_like_the_web_interface() {
        let expected = expected();
        check(&expected["clocks"], |input| clock(float(&input[0])));
        check(&expected["precise"], |input| {
            precise_time(float(&input[0]), float(&input[1]))
        });
    }

    #[test]
    fn numbers_and_sizes_follow_the_language() {
        let expected = expected();
        for (language, name) in LANGUAGES {
            let expected = &expected[name];
            check(&expected["numbers"], |input| {
                number(language, float(&input[0]), integer(&input[1]) as usize)
            });
            check(&expected["bytes"], |input| {
                bytes(language, integer(&input[0]), integer(&input[1]) as usize)
            });
        }
    }

    #[test]
    fn plurals_follow_the_language() {
        let expected = expected();
        for (language, name) in LANGUAGES {
            check(&expected[name]["plurals"], |input| {
                phrase(language, "time.minutesAgo", &[("count", input[0].clone())])
            });
        }
    }

    #[test]
    fn levels_are_shown_in_decibels_down_to_silence() {
        let expected = expected();
        for case in expected["decibels"].as_array().expect("decibels") {
            let shown = decibels(float(&case[0]));
            match case[1].as_f64() {
                Some(value) => assert!((shown - value).abs() < 1e-9, "{case}"),
                None => assert_eq!(shown, f64::NEG_INFINITY),
            }
        }
        for (language, name) in LANGUAGES {
            check(&expected[name]["decibel_labels"], |input| {
                decibel_label(language, decibels(float(&input[0])))
            });
        }
    }

    #[test]
    fn times_follow_the_language_and_the_zone() {
        let expected = expected();
        let paris = Zone::named("Romance Standard Time");
        let now = integer(&expected["now"]);
        for (language, name) in LANGUAGES {
            let expected = &expected[name];
            check(&expected["times"], |input| {
                time_of_day(language, &paris, integer(&input[0]))
            });
            check(&expected["relative"], |input| {
                relative_time(language, &paris, integer(&input[0]), now)
            });
        }
    }
}

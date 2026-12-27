//! Names from strangers, numbers and times as text.

use std::fmt::{self, Write as _};

const LONGEST: usize = 1024;

/// Writes a name without anything that moves the cursor, breaks a line or cannot be seen.
pub fn clean(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for letter in name.chars() {
        if out.len() >= LONGEST {
            out.push_str("...");
            break;
        }
        if letter == '\\' {
            out.push_str("\\\\");
        } else if hides(letter) {
            _ = write!(out, "\\u{{{:x}}}", u32::from(letter));
        } else {
            out.push(letter);
        }
    }
    out
}

fn hides(letter: char) -> bool {
    letter.is_control()
        || (letter.is_whitespace() && letter != ' ')
        || matches!(letter,
            '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{115f}' | '\u{1160}' | '\u{17b4}' | '\u{17b5}'
            | '\u{180b}'..='\u{180f}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}' | '\u{2800}' | '\u{3164}' | '\u{fe00}'..='\u{fe0f}'
            | '\u{feff}' | '\u{ffa0}' | '\u{fff0}'..='\u{fffb}' | '\u{1d173}'..='\u{1d17a}'
            | '\u{e0000}'..='\u{e0fff}')
}

/// A number with a comma between the thousands.
pub struct Number(pub u64);

impl fmt::Display for Number {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        let digits = self.0.to_string();
        let mut text = String::with_capacity(digits.len() + digits.len() / 3);
        for (index, digit) in digits.chars().enumerate() {
            if index > 0 && (digits.len() - index).is_multiple_of(3) {
                text.push(',');
            }
            text.push(digit);
        }
        out.pad_integral(true, "", &text)
    }
}

/// The length of a list as a number.
pub fn length(count: usize) -> u64 {
    u64::try_from(count).unwrap_or(u64::MAX)
}

/// A share of the table as the nearest whole percentage.
pub fn percent(part: u64, whole: u64) -> u64 {
    part.saturating_mul(100)
        .saturating_add(whole / 2)
        .checked_div(whole)
        .unwrap_or(0)
}

/// A count with its word, `1 process` or `2 processes`.
pub fn many(count: u64, one: &str, more: &str) -> String {
    let word = if count == 1 { one } else { more };
    format!("{} {word}", Number(count))
}

/// Milliseconds since 1970 as local time, for a clock that is `offset` seconds ahead of UTC.
///
/// Written out here because the system reads the time zone from a file, which fails in an emergency.
pub fn stamp(milliseconds: i64, offset: i64) -> String {
    let local = milliseconds.div_euclid(1000) + offset;
    let (days, time) = (local.div_euclid(86_400), local.rem_euclid(86_400));
    let shifted = days + 719_468;
    let era = shifted.div_euclid(146_097);
    let day_of_era = shifted.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let part = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * part + 2) / 5 + 1;
    let month = if part < 10 { part + 3 } else { part - 9 };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    let sign = if offset < 0 { '-' } else { '+' };
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:03}{sign}{:02}:{:02}",
        time / 3600,
        time / 60 % 60,
        time % 60,
        milliseconds.rem_euclid(1000),
        offset.abs() / 3600,
        offset.abs() / 60 % 60,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_cannot_act_on_the_terminal_or_the_log() {
        for (name, shown) in [
            ("node", "node"),
            (
                "Google Chrome Helper (Renderer)",
                "Google Chrome Helper (Renderer)",
            ),
            ("\u{e9}t\u{e9} \u{6587}", "\u{e9}t\u{e9} \u{6587}"),
            ("a\nb\r\tc", "a\\u{a}b\\u{d}\\u{9}c"),
            ("\u{1b}[2Jx\u{9b}1m", "\\u{1b}[2Jx\\u{9b}1m"),
            ("exe\u{202e}cod", "exe\\u{202e}cod"),
            (
                "a\u{200b}b\u{2028}c\u{a0}d",
                "a\\u{200b}b\\u{2028}c\\u{a0}d",
            ),
            ("back\\u{a}", "back\\\\u{a}"),
        ] {
            assert_eq!(clean(name), shown);
        }
        assert!(clean(&"x".repeat(9000)).len() < 1100);
    }

    #[test]
    fn numbers_are_grouped_and_aligned() {
        for (number, text) in [
            (0, "0"),
            (999, "999"),
            (1000, "1,000"),
            (491_520, "491,520"),
            (1_234_567, "1,234,567"),
        ] {
            assert_eq!(Number(number).to_string(), text);
        }
        assert_eq!(format!("{:>8}|", Number(1000)), "   1,000|");
        assert_eq!(percent(1, 0), 0);
        assert_eq!(percent(98_304, 491_520), 20);
        assert_eq!(percent(104_857, 524_288), 20);
        assert_eq!(many(1, "process", "processes"), "1 process");
        assert_eq!(many(1200, "process", "processes"), "1,200 processes");
    }

    #[test]
    fn time_is_that_of_the_system() {
        assert_eq!(stamp(0, 0), "1970-01-01T00:00:00.000+00:00");
        assert_eq!(stamp(951_782_400_007, 0), "2000-02-29T00:00:00.007+00:00");
        assert_eq!(
            stamp(1_798_380_300_000, 3600),
            "2026-12-27T15:05:00.000+01:00"
        );
        assert_eq!(stamp(0, -12_600), "1969-12-31T20:30:00.000-03:30");
        for seconds in [0_i64, 1_700_000_000, 1_709_208_000, 4_102_444_799] {
            let output = std::process::Command::new("/bin/date")
                .args([
                    "-u",
                    "-r",
                    &seconds.to_string(),
                    "+%Y-%m-%dT%H:%M:%S.000+00:00",
                ])
                .output()
                .unwrap();
            let expected = String::from_utf8(output.stdout).unwrap();
            assert_eq!(stamp(seconds * 1000, 0), expected.trim());
        }
    }
}

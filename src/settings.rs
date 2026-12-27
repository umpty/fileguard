//! The limits and the programs that are never ended, from a file and from options.

use std::fmt;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use thiserror::Error;

use crate::notice::Way;
use crate::system::Table;
use crate::text::{Number, clean};

const LARGEST: usize = 256 * 1024;

/// The file that `fileguard on` makes when there is none.
pub const EXAMPLE: &str = "\
# Limits are a share of all files that this Mac can have open, such as 20%,
# or a number, such as 98304. A change is picked up within ten seconds.

# Warn and write down who holds the files. auto is 20%, and on a Mac that can
# have few files open 12,000 or half of them.
warn = auto

# End the program that took them: off, or a limit.
end = off

# Leave a program alone that took fewer files than this.
least = 5%

# Show notifications: on, off, or the full path of a program that gets the title
# and the text as its two arguments. The log is always written.
notify = on

# Never end these. One a line: the name of a program or an application, or a path.
# never = postgres
# never = Docker
# never = /usr/local/bin
";

#[derive(Debug, Error)]
pub enum Problem {
    #[error("cannot read {}: {cause}", clean(&.path.to_string_lossy()))]
    Unreadable {
        path: PathBuf,
        cause: std::io::Error,
    },
    #[error("{} is larger than 256 KB", clean(&.0.to_string_lossy()))]
    TooLarge(PathBuf),
    #[error("line {line}: {wrong}")]
    Line { line: usize, wrong: String },
    #[error("{0}")]
    Limits(String),
}

/// A share of the table in thousandths of a percent, or a number of files.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Limit {
    Share(u32),
    Files(u64),
}

impl Limit {
    pub const fn percent(percent: u32) -> Self {
        Self::Share(percent * 1000)
    }

    /// The number of files this means for a table of this size.
    pub fn of(self, limit: u64) -> u64 {
        match self {
            Self::Share(share) => {
                u64::try_from(u128::from(limit) * u128::from(share) / 100_000).unwrap_or(limit)
            }
            Self::Files(files) => files,
        }
    }
}

impl FromStr for Limit {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        let wrong = || {
            format!(
                "{:?} is not a share such as 20% or a number of files",
                clean(text)
            )
        };
        if let Some(share) = text.strip_suffix('%') {
            let share = share.trim_end();
            let (whole, part) = share.split_once('.').unwrap_or((share, "0"));
            let digits = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
            if !digits(whole) || !digits(part) || part.len() > 3 {
                return Err(wrong());
            }
            let whole: u32 = whole.parse().map_err(|_| wrong())?;
            let part: u32 = format!("{part:0<3}").parse().map_err(|_| wrong())?;
            let share = whole
                .checked_mul(1000)
                .and_then(|whole| whole.checked_add(part));
            return share
                .filter(|share| (1..=100_000).contains(share))
                .map(Self::Share)
                .ok_or_else(|| format!("{:?} is not between 0% and 100%", clean(text)));
        }
        let plain = text.replace(',', "");
        if !plain.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err(wrong());
        }
        match plain.parse() {
            Ok(0) | Err(_) => Err(wrong()),
            Ok(files) => Ok(Self::Files(files)),
        }
    }
}

impl fmt::Display for Limit {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Share(share) if share.is_multiple_of(1000) => write!(out, "{}%", share / 1000),
            Self::Share(share) => {
                let text = format!("{}.{:03}", share / 1000, share % 1000);
                write!(out, "{}%", text.trim_end_matches('0'))
            }
            Self::Files(files) => write!(out, "{}", Number(*files)),
        }
    }
}

const EVERYDAY: u64 = 12_000;

/// When to warn. A fifth of a small table is less than what an ordinary Mac has open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Warn {
    Auto,
    At(Limit),
}

impl Warn {
    pub fn of(self, limit: u64) -> u64 {
        match self {
            Self::Auto => (limit / 5).max(EVERYDAY.min(limit / 2)),
            Self::At(warn) => warn.of(limit),
        }
    }
}

impl FromStr for Warn {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        if text == "auto" {
            Ok(Self::Auto)
        } else {
            text.parse()
                .map(Self::At)
                .map_err(|wrong: String| format!("{wrong}, or auto"))
        }
    }
}

/// When to end a program. Off unless somebody turns it on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    Off,
    At(Limit),
}

impl End {
    pub fn of(self, limit: u64) -> Option<u64> {
        match self {
            Self::Off => None,
            Self::At(end) => Some(end.of(limit)),
        }
    }
}

impl FromStr for End {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        if text == "off" {
            Ok(Self::Off)
        } else {
            text.parse()
                .map(Self::At)
                .map_err(|wrong: String| format!("{wrong}, or off"))
        }
    }
}

impl fmt::Display for End {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Off => out.write_str("off"),
            Self::At(limit) => limit.fmt(out),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    pub warn: Warn,
    pub end: End,
    pub least: Limit,
    pub notify: Way,
    pub never: Vec<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            warn: Warn::Auto,
            end: End::Off,
            least: Limit::percent(5),
            notify: Way::Screen,
            never: Vec::new(),
        }
    }
}

/// What a file of settings says, as far as it can be understood.
#[derive(Debug, Default)]
pub struct Read {
    pub settings: Settings,
    /// Names what was left out because no setting is called that.
    pub unknown: Vec<String>,
    /// The first thing that is wrong. Then only `notify` is still used.
    pub problem: Option<Problem>,
}

impl Read {
    fn failed(problem: Problem) -> Self {
        Self {
            problem: Some(problem),
            ..Self::default()
        }
    }

    /// Reads a file of settings. A file that does not exist gives the defaults.
    pub fn file(path: &Path) -> Self {
        let unreadable = |cause| {
            Self::failed(Problem::Unreadable {
                path: path.to_path_buf(),
                cause,
            })
        };
        let size = match std::fs::metadata(path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Self::default(),
            Err(error) => return unreadable(error),
            Ok(found) if !found.is_file() => {
                return unreadable(std::io::Error::other("it is not a file"));
            }
            Ok(found) => found.len(),
        };
        if size > u64::try_from(LARGEST).unwrap_or(u64::MAX) {
            return Self::failed(Problem::TooLarge(path.to_path_buf()));
        }
        match std::fs::read_to_string(path) {
            Ok(text) => Self::text(&text),
            Err(error) => unreadable(error),
        }
    }

    /// Reads `name = value` lines.
    pub fn text(text: &str) -> Self {
        let mut read = Self::default();
        let mut seen = Vec::new();
        for (index, line) in text.trim_start_matches('\u{feff}').lines().enumerate() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if let Err(wrong) = read.line(line, &mut seen) {
                read.problem.get_or_insert(Problem::Line {
                    line: index + 1,
                    wrong,
                });
            }
        }
        read
    }

    fn line<'a>(&mut self, line: &'a str, seen: &mut Vec<&'a str>) -> Result<(), String> {
        let (name, value) = line
            .split_once('=')
            .map(|(name, value)| (name.trim(), value.trim()))
            .ok_or_else(|| format!("{:?} is not name = value", clean(line)))?;
        if value.is_empty() {
            return Err(format!("{} has no value", clean(name)));
        }
        if name != "never" && seen.contains(&name) {
            return Err(format!("{} is set twice", clean(name)));
        }
        seen.push(name);
        match name {
            "warn" => self.settings.warn = value.parse()?,
            "end" => self.settings.end = value.parse()?,
            "least" => self.settings.least = value.parse()?,
            "notify" => self.settings.notify = value.parse()?,
            "never" => self.settings.never.push(value.to_owned()),
            other => self
                .unknown
                .push(format!("there is no setting {}", clean(other))),
        }
        Ok(())
    }

    /// Adds what only shows on this system: limits that can never be reached.
    #[must_use]
    pub fn checked(mut self, table: Table) -> Self {
        if self.problem.is_none() {
            self.problem = self.settings.check(table).err();
        }
        self
    }

    /// What to guard with when something is wrong: the defaults, which end nothing.
    pub fn safe(&self) -> Settings {
        Settings {
            notify: self.settings.notify.clone(),
            ..Settings::default()
        }
    }
}

impl Settings {
    /// Refuses limits that can never be reached or are in the wrong order on this system.
    pub fn check(&self, table: Table) -> Result<(), Problem> {
        let (warn, most) = (self.warn.of(table.limit), table.limit);
        let wrong = |text: String| Err(Problem::Limits(text));
        if warn >= most {
            return wrong(format!(
                "warn at {} is never reached: this Mac can have {} files open",
                Number(warn),
                Number(most)
            ));
        }
        if let Some(end) = self.end.of(most) {
            if end >= most {
                return wrong(format!(
                    "end at {} is never reached: this Mac can have {} files open",
                    Number(end),
                    Number(most)
                ));
            }
            if end < warn {
                return wrong(format!(
                    "end at {} is below warn at {}",
                    Number(end),
                    Number(warn)
                ));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    const TABLE: Table = Table {
        open: 0,
        limit: 491_520,
    };

    fn wrong(text: &str) -> String {
        Read::text(text).problem.unwrap().to_string()
    }

    #[test]
    fn the_example_holds_the_defaults() {
        let read = Read::text(EXAMPLE);
        assert_eq!(read.settings, Settings::default());
        assert!(read.problem.is_none() && read.unknown.is_empty());
        let on = EXAMPLE.replace("# never", "never");
        let never = Read::text(&on).settings.never;
        assert_eq!(never, ["postgres", "Docker", "/usr/local/bin"]);
    }

    #[test]
    fn limits_are_shares_or_numbers() {
        for (text, files, shown) in [
            ("20%", 98_304, "20%"),
            ("0.5 %", 2457, "0.5%"),
            ("12.125%", 59_596, "12.125%"),
            ("10000", 10_000, "10,000"),
            ("10,000", 10_000, "10,000"),
        ] {
            let limit: Limit = text.parse().unwrap();
            assert_eq!(limit.of(491_520), files, "{text}");
            assert_eq!(limit.to_string(), shown);
        }
        for text in [
            "",
            "%",
            "0",
            "0%",
            "-1",
            "101%",
            "1.%",
            ".5%",
            "1.2345%",
            "20 percent",
            "1e3",
            "+5",
            "99999999999999999999",
            "9999999999%",
            "off",
        ] {
            assert!(text.parse::<Limit>().is_err(), "{text}");
        }
        for (limit, warn) in [
            (491_520, 98_304),
            (122_880, 24_576),
            (30_720, 12_000),
            (12_288, 6144),
        ] {
            assert_eq!("auto".parse(), Ok(Warn::Auto));
            assert_eq!(Warn::Auto.of(limit), warn);
        }
        assert!("x".parse::<Warn>().unwrap_err().ends_with("or auto"));
        assert_eq!("off".parse(), Ok(End::Off));
        assert_eq!("40%".parse(), Ok(End::At(Limit::percent(40))));
        assert!("on".parse::<End>().unwrap_err().ends_with("or off"));
    }

    #[test]
    fn a_wrong_line_is_named() {
        for (text, message) in [
            ("\nwarn", "line 2: \"warn\" is not name = value"),
            (
                "warn = x",
                "line 1: \"x\" is not a share such as 20% or a number of files, or auto",
            ),
            ("warn =", "line 1: warn has no value"),
            (
                "notify = yes",
                "line 1: \"yes\" is not on, off or the full path of a program",
            ),
            ("warn = 1%\nwarn = 2%", "line 2: warn is set twice"),
            (
                "end = maybe",
                "line 1: \"maybe\" is not a share such as 20% or a number of files, or off",
            ),
        ] {
            assert_eq!(wrong(text), message);
        }
        let read = Read::text("wran\u{1b} = 1%\nnever = a = b\n");
        assert_eq!(read.unknown, ["there is no setting wran\\u{1b}"]);
        assert_eq!(read.settings.never, ["a = b"]);
    }

    #[test]
    fn limits_have_to_be_reachable_and_in_order() {
        let check = |text| {
            Read::text(text)
                .checked(TABLE)
                .problem
                .map_or(Ok(()), Err::<(), _>)
        };
        assert!(check("").is_ok());
        assert!(check("end = 40%").is_ok());
        assert!(check("warn = 40%\nend = 40%").is_ok());
        for (text, part) in [
            ("warn = 100%", "warn at 491,520 is never reached"),
            ("end = 600000", "end at 600,000 is never reached"),
            ("end = 10%", "end at 49,152 is below warn at 98,304"),
        ] {
            assert!(check(text).unwrap_err().to_string().contains(part));
        }
    }

    #[test]
    fn wrong_settings_end_nothing_and_still_say_where_to_tell_it() {
        for text in [
            "notify = off\nend = 40%\nwarn = x",
            "warn = x\nend = 40%\nnotify = off",
        ] {
            let safe = Read::text(text).safe();
            assert_eq!((safe.end, safe.notify), (End::Off, Way::Nowhere));
        }
    }

    #[test]
    fn a_file_is_read_or_named() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("settings");
        assert_eq!(Read::file(&path).settings, Settings::default());
        std::fs::write(&path, "warn = 30%\n").unwrap();
        assert_eq!(
            Read::file(&path).settings.warn,
            Warn::At(Limit::percent(30))
        );
        std::fs::write(&path, "#".repeat(LARGEST + 1)).unwrap();
        assert!(matches!(
            Read::file(&path).problem,
            Some(Problem::TooLarge(_))
        ));
        std::fs::write(&path, [b'#', 0xff]).unwrap();
        for unreadable in [path.as_path(), directory.path(), &path.join("below")] {
            let problem = Read::file(unreadable).problem.unwrap().to_string();
            assert!(problem.starts_with("cannot read "), "{problem}");
        }
    }

    proptest! {
        #[test]
        fn any_text_is_read_or_refused(text in "\\PC{0,20}(\n(warn|end|never|x) ?=\\PC{0,12}){0,4}") {
            let read = Read::text(&text).checked(TABLE);
            if read.problem.is_none() {
                prop_assert!(read.settings.warn.of(TABLE.limit) < TABLE.limit);
            }
            prop_assert_eq!(read.safe().end, End::Off);
        }
    }
}

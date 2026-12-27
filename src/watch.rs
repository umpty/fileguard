//! The guard as a program that keeps running: looks, writes, sleeps.

use std::ffi::OsString;
use std::fs::Metadata;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use thiserror::Error;

use crate::guard::{Guard, Outcome};
use crate::journal::{self, Journal};
use crate::kernel::{Mac, catch_stop, offset, stop_signal};
use crate::notice::{About, Notice, Notices, Way};
use crate::settings::{Problem as Wrong, Read, Settings};
use crate::system::{System, Table};
use crate::text::{Number, clean, stamp};

const HOUSEKEEPING: Duration = Duration::from_secs(10);

#[derive(Debug, Error)]
pub enum Problem {
    #[error(transparent)]
    Journal(#[from] journal::Problem),
    #[error("cannot read the table of open files: {0}")]
    Table(io::Error),
    #[error("cannot write: {0}")]
    Output(io::Error),
    #[error("cannot start: {0}")]
    Start(io::Error),
}

/// What to watch with.
pub struct Order {
    pub settings: Settings,
    /// The file the settings came from. The guard starts again when it changes.
    pub source: PathBuf,
    /// What was left out of the settings, for the log.
    pub unknown: Vec<String>,
    /// Why the settings are not used at all.
    pub problem: Option<Wrong>,
    /// The file that remembers which notifications were shown.
    pub shown: Option<PathBuf>,
    /// The application that notifications come from.
    pub application: Option<PathBuf>,
}

/// Watches until a signal asks to stop, and returns that signal.
pub fn watch(order: Order, journal: Journal) -> Result<u8, Problem> {
    catch_stop();
    let mut mac = Mac::new().map_err(Problem::Start)?;
    let table = mac.table().map_err(Problem::Table)?;
    let mut watcher = Watcher::new(&order, journal)?;
    watcher.greet(&order, table)?;
    let mut guard = Guard::new(order.settings, std::process::id().cast_signed());
    let start = Instant::now();
    loop {
        if let Some(signal) = stop_signal() {
            watcher.write(&format!("stopped by signal {signal}"))?;
            return Ok(signal);
        }
        let clock = watcher.clock.now();
        match guard.look(&mut mac, start.elapsed(), &clock[11..16]) {
            Ok(outcome) => {
                let wait = outcome.wait;
                watcher.take(outcome, start.elapsed())?;
                std::thread::sleep(wait);
            }
            Err(error) => {
                watcher.unreadable(error)?;
                std::thread::sleep(Duration::from_secs(1));
            }
        }
    }
}

/// Everything around the guard: the log, the notifications and the files it runs from.
struct Watcher {
    journal: Journal,
    lost: usize,
    clock: Clock,
    notices: Option<Notices>,
    pending: Option<Notice>,
    own: Own,
    source: String,
    kept: Duration,
    calm: bool,
    unreadable: bool,
}

impl Watcher {
    fn new(order: &Order, journal: Journal) -> Result<Self, Problem> {
        let notices = match &order.settings.notify {
            Way::Nowhere => None,
            way => Some(
                Notices::start(way.clone(), order.application.clone(), order.shown.clone())
                    .map_err(Problem::Start)?,
            ),
        };
        Ok(Self {
            journal,
            lost: 0,
            clock: Clock::new(),
            notices,
            pending: None,
            own: Own::new(&order.source),
            source: clean(&order.source.to_string_lossy()),
            kept: Duration::ZERO,
            calm: false,
            unreadable: false,
        })
    }

    fn greet(&mut self, order: &Order, table: Table) -> Result<(), Problem> {
        let end = order.settings.end.of(table.limit);
        self.write(&format!(
            "fileguard {} watches as process {}: {} of {} files are open, warn at {}, end programs at {}",
            env!("CARGO_PKG_VERSION"),
            std::process::id(),
            Number(table.open),
            Number(table.limit),
            Number(order.settings.warn.of(table.limit)),
            end.map_or_else(|| "off".into(), |end| Number(end).to_string())
        ))?;
        for unknown in &order.unknown {
            self.write(&format!("{}: {unknown}", self.source))?;
        }
        if let Some(problem) = &order.problem {
            self.write(&format!(
                "the settings are wrong, so nothing is ended: {}: {problem}",
                self.source
            ))?;
            self.pending = Some(wrong(problem, "Nothing is ended. See fileguard status."));
        } else if let Some(notices) = &self.notices {
            notices.over(About::Settings);
        }
        Ok(())
    }

    /// Writes down and shows what came out of a look.
    fn take(&mut self, outcome: Outcome, now: Duration) -> Result<(), Problem> {
        for line in &outcome.lines {
            self.write(line)?;
        }
        if outcome.notice.is_some() {
            self.pending = outcome.notice;
        }
        if let Some(notices) = &self.notices {
            if outcome.calm && !self.calm {
                notices.over(About::Table);
            }
            if outcome.room
                && let Some(notice) = self.pending.take()
            {
                notices.send(notice);
            }
            if let Some(failure) = notices.failure() {
                self.write(&format!("a notification could not be shown: {failure}"))?;
            }
        }
        self.unreadable = false;
        self.calm = outcome.calm;
        if outcome.calm && now.saturating_sub(self.kept) >= HOUSEKEEPING {
            self.kept = now;
            self.keep_house()?;
        }
        Ok(())
    }

    fn unreadable(&mut self, error: io::Error) -> Result<(), Problem> {
        if !std::mem::replace(&mut self.unreadable, true) {
            self.write(&Problem::Table(error).to_string())?;
        }
        Ok(())
    }

    /// Does what needs to open files, while there is room for it.
    fn keep_house(&mut self) -> Result<(), Problem> {
        self.clock.adjust();
        let Journal::Log(log) = &mut self.journal else {
            return Ok(());
        };
        if let Err(error) = log.refresh() {
            self.write(&error.to_string())?;
        }
        match self.own.changed() {
            Some(Change::Wrong(problem)) => {
                self.write(&format!(
                    "the changed settings are not used: {}: {problem}",
                    self.source
                ))?;
                self.pending = Some(wrong(
                    &problem,
                    "The old ones stay in use. See fileguard status.",
                ));
            }
            Some(Change::Failed(error)) => {
                self.write(&format!("could not start again after a change: {error}"))?;
            }
            None => {}
        }
        Ok(())
    }

    /// Writes an entry. A log that cannot be written does not stop the guard, a closed output does.
    fn write(&mut self, line: &str) -> Result<(), Problem> {
        let now = self.clock.now();
        let mut text = if line.starts_with(' ') {
            format!("{line}\n")
        } else {
            format!("{now} {line}\n")
        };
        if self.lost > 0 {
            text = format!("{now} {} lines could not be written\n{text}", self.lost);
        }
        match self.journal.write(&text) {
            Ok(()) => self.lost = 0,
            Err(error) if matches!(self.journal, Journal::Output(_)) => {
                return Err(Problem::Output(error));
            }
            Err(_) => self.lost += 1,
        }
        Ok(())
    }
}

fn wrong(problem: &Wrong, text: &str) -> Notice {
    Notice {
        about: About::Settings,
        key: problem.to_string(),
        title: "Settings are wrong".into(),
        text: text.into(),
    }
}

/// The time of day. The time zone is read while files can be opened, and remembered.
struct Clock {
    offset: i64,
}

impl Clock {
    fn new() -> Self {
        let mut clock = Self { offset: 0 };
        clock.adjust();
        clock
    }

    fn milliseconds() -> i64 {
        let passed = SystemTime::now().duration_since(UNIX_EPOCH);
        passed.map_or(0, |passed| {
            i64::try_from(passed.as_millis()).unwrap_or(i64::MAX)
        })
    }

    fn adjust(&mut self) {
        self.offset = offset(Self::milliseconds() / 1000);
    }

    fn now(&self) -> String {
        stamp(Self::milliseconds(), self.offset)
    }
}

type Identity = Option<(u64, u64, i64, i64)>;

/// The files this program runs from. When one is replaced, by an update or an editor, the program
/// starts again in the same process.
struct Own {
    program: Option<PathBuf>,
    settings: PathBuf,
    seen: (Identity, Identity),
}

impl Own {
    fn new(settings: &Path) -> Self {
        let program = std::env::current_exe().ok();
        Self {
            seen: (program.as_deref().and_then(identity), identity(settings)),
            program,
            settings: settings.to_path_buf(),
        }
    }

    /// Starts again after a change, and returns only when it did not. Settings that are wrong are
    /// not taken over: the guard goes on with those it has.
    fn changed(&mut self) -> Option<Change> {
        let program = self.program.clone()?;
        let now = (identity(&program), identity(&self.settings));
        if now == self.seen || now.0.is_none() {
            return None;
        }
        self.seen = now;
        let table = Mac::new().and_then(|mut mac| mac.table()).ok()?;
        if let Some(problem) = Read::file(&self.settings).checked(table).problem {
            return Some(Change::Wrong(problem));
        }
        let arguments: Vec<OsString> = std::env::args_os().skip(1).collect();
        Some(Change::Failed(
            Command::new(&program).args(arguments).exec(),
        ))
    }
}

enum Change {
    Wrong(Wrong),
    Failed(io::Error),
}

fn identity(path: &Path) -> Identity {
    let of = |found: Metadata| (found.ino(), found.size(), found.mtime(), found.mtime_nsec());
    std::fs::metadata(path).ok().map(of)
}

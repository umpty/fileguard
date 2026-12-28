//! The guard as a program that keeps running: looks, writes, sleeps.

use std::ffi::OsString;
use std::fs::Metadata;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::guard::{Guard, Outcome};
use crate::journal::{self, Journal, replace};
use crate::kernel::{Mac, catch_stop, offset, stop_signal};
use crate::notice::{About, Notice, Notices};
use crate::settings::{Limits, Loaded, Options, Problem as Wrong, Settings};
use crate::system::{System, Table, Target};
use crate::text::{Number, clean, length, many, stamp};

/// A build for tests stops with the process that this names.
const TEST: &str = "FILEGUARD_TEST";
const HOUSEKEEPING: Duration = Duration::from_secs(2);
/// Files that have to be free before the guard opens one of its own.
const SPARE: u64 = 500;
/// After a login the programs on the list still have to start.
const TIME_TO_LOG_IN: Duration = Duration::from_secs(600);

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
    pub loaded: Loaded,
    /// The file the settings came from. It is read again when it changes.
    pub source: PathBuf,
    /// What was given as options, and wins over the file.
    pub options: Options,
    pub home: Option<PathBuf>,
    /// The log, when it is written to a file. What the guard uses and has shown is kept next to it.
    pub log: Option<PathBuf>,
    /// The application that notifications come from.
    pub application: Option<PathBuf>,
}

/// What a running guard uses, for `fileguard status`.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Using {
    pub pid: i32,
    pub warn: u64,
    pub end: Option<u64>,
    pub least: u64,
    pub never: Vec<String>,
}

impl Using {
    fn place(log: &Path) -> PathBuf {
        log.with_file_name("using")
    }

    /// Reads what the guard with this log uses, when it is still that process.
    pub fn read(log: &Path, pid: i32) -> Option<Self> {
        let text = std::fs::read(Self::place(log)).ok()?;
        serde_json::from_slice(&text)
            .ok()
            .filter(|using: &Self| using.pid == pid)
    }
}

/// Watches until a signal asks to stop, and returns that signal.
pub fn watch(order: Order, journal: Journal) -> Result<u8, Problem> {
    catch_stop();
    let mut mac = Mac::new().map_err(Problem::Start)?;
    let table = mac.table().map_err(Problem::Table)?;
    let mut watcher = Watcher::new(&order, journal)?;
    let mut guard = watcher.greet(order.loaded, table)?;
    let test = test(&mut mac);
    let start = Instant::now();
    loop {
        if test.is_some_and(|test| test.is_none_or(|test| !mac.is_running(test))) {
            watcher.write("stopped: the test is gone")?;
            return Ok(0);
        }
        if let Some(signal) = stop_signal() {
            watcher.write(&format!("stopped by signal {signal}"))?;
            return Ok(signal);
        }
        let clock = watcher.clock.now();
        match guard.look(&mut mac, start.elapsed(), &clock[11..16]) {
            Ok(outcome) => {
                let wait = outcome.wait;
                watcher.take(outcome, start.elapsed(), &mut guard)?;
                watcher.compare(&mut guard, &mut mac, start.elapsed())?;
                std::thread::sleep(wait);
            }
            Err(error) => {
                watcher.unreadable(error)?;
                std::thread::sleep(Duration::from_secs(1));
            }
        }
    }
}

/// The test that this guard belongs to: none, one that is gone already, or one that runs.
#[expect(clippy::option_option, reason = "these are three different answers")]
fn test(mac: &mut Mac) -> Option<Option<Target>> {
    let name = std::env::var(TEST)
        .ok()
        .filter(|_| cfg!(debug_assertions))?;
    let pid: Option<i32> = name.parse().ok();
    let mut processes = mac.processes().into_iter();
    let found = processes.find(|process| Some(process.pid) == pid);
    Some(found.and_then(|process| process.target()))
}

/// Everything around the guard: the log, the notifications and the files it runs from.
struct Watcher {
    journal: Journal,
    lost: usize,
    clock: Clock,
    notices: Notices,
    /// What waits for room, one for each subject.
    pending: [Option<Notice>; 2],
    /// When the entries of the list are compared with what runs.
    compare_at: Option<Duration>,
    own: Own,
    source: PathBuf,
    options: Options,
    home: Option<PathBuf>,
    log: Option<PathBuf>,
    kept: Duration,
    calm: bool,
    unreadable: bool,
}

impl Watcher {
    fn new(order: &Order, journal: Journal) -> Result<Self, Problem> {
        let shown = order.log.as_ref().map(|log| log.with_file_name("shown"));
        let way = order.loaded.settings.notify.clone();
        let compare_at = match &journal {
            Journal::Log(_) => TIME_TO_LOG_IN,
            Journal::Output(_) => Duration::ZERO,
        };
        Ok(Self {
            journal,
            lost: 0,
            clock: Clock::new(),
            notices: Notices::start(way, order.application.clone(), shown)
                .map_err(Problem::Start)?,
            pending: [None, None],
            compare_at: Some(compare_at),
            own: Own::new(&order.source),
            source: order.source.clone(),
            options: order.options.clone(),
            home: order.home.clone(),
            log: order.log.clone(),
            kept: Duration::ZERO,
            calm: false,
            unreadable: false,
        })
    }

    fn greet(&mut self, loaded: Loaded, table: Table) -> Result<Guard, Problem> {
        let pid = std::process::id();
        self.write(&format!(
            "fileguard {} watches as process {pid}: {} of {} files are open, {}",
            env!("CARGO_PKG_VERSION"),
            Number(table.open),
            Number(table.limit),
            limits(&loaded, table)
        ))?;
        self.remark(&loaded)?;
        self.tell(&loaded.settings, table)?;
        if let Some(problem) = &loaded.problem {
            self.write(&format!(
                "the settings are wrong, so nothing is ended: {}: {problem}",
                clean(&self.source.to_string_lossy())
            ))?;
            self.pending[About::Settings as usize] = Some(wrong(problem));
        } else {
            self.notices.over(About::Settings);
        }
        Ok(Guard::new(loaded.settings, loaded.never, pid.cast_signed()))
    }

    fn remark(&mut self, loaded: &Loaded) -> Result<(), Problem> {
        for remark in &loaded.remarks {
            let source = clean(&self.source.to_string_lossy());
            self.write(&format!("{source}: {remark}"))?;
        }
        Ok(())
    }

    /// Leaves for `fileguard status` what is in use now.
    fn tell(&mut self, settings: &Settings, table: Table) -> Result<(), Problem> {
        let Some(log) = &self.log else {
            return Ok(());
        };
        let Limits { warn, end, least } = settings.limits(table.limit);
        let using = Using {
            pid: std::process::id().cast_signed(),
            warn,
            end,
            least,
            never: settings.never.clone(),
        };
        let written = serde_json::to_vec(&using)
            .map_err(io::Error::from)
            .and_then(|text| replace(&Using::place(log), &text));
        if let Err(error) = written {
            self.write(&format!("cannot leave the settings for status: {error}"))?;
        }
        Ok(())
    }

    /// Writes down and shows what came out of a look.
    fn take(&mut self, outcome: Outcome, now: Duration, guard: &mut Guard) -> Result<(), Problem> {
        for line in &outcome.lines {
            self.write(line)?;
        }
        if outcome.notice.is_some() {
            self.pending[About::Table as usize] = outcome.notice;
        }
        if outcome.calm && !self.calm {
            self.notices.over(About::Table);
        }
        if outcome.room {
            for notice in self.pending.iter_mut().filter_map(Option::take) {
                self.notices.send(notice);
            }
        }
        if let Some(failure) = self.notices.failure() {
            self.write(&format!("a notification could not be shown: {failure}"))?;
        }
        self.unreadable = false;
        self.calm = outcome.calm;
        if outcome.free >= SPARE && now.saturating_sub(self.kept) >= HOUSEKEEPING {
            self.kept = now;
            self.keep_house(guard)?;
        }
        Ok(())
    }

    /// Names once what the list means nothing with, which can be a mistake in a name.
    fn compare(&mut self, guard: &mut Guard, mac: &mut Mac, now: Duration) -> Result<(), Problem> {
        if self.compare_at.take_if(|at| now >= *at).is_none() {
            return Ok(());
        }
        for entry in guard.idle_entries(mac) {
            self.write(&format!(
                "never = {} means no program that runs now",
                clean(&entry)
            ))?;
        }
        Ok(())
    }

    fn unreadable(&mut self, error: io::Error) -> Result<(), Problem> {
        if !std::mem::replace(&mut self.unreadable, true) {
            self.write(&Problem::Table(error).to_string())?;
        }
        Ok(())
    }

    /// Does what needs to open files, while there is room for it, also during an alarm.
    fn keep_house(&mut self, guard: &mut Guard) -> Result<(), Problem> {
        self.clock.adjust();
        guard.refresh();
        if let Journal::Log(log) = &mut self.journal
            && let Err(error) = log.refresh()
        {
            self.write(&error.to_string())?;
        }
        if let Some(seen) = self.own.settings_changed() {
            self.load(guard, seen)?;
        }
        // A new program starts without the notes of the last hour, so that waits until all is calm.
        if self.calm
            && matches!(self.journal, Journal::Log(_))
            && let Some(error) = self.own.start_again()
        {
            self.write(&format!("could not start the new version: {error}"))?;
        }
        Ok(())
    }

    /// Takes over changed settings in place. When something is wrong with them the other settings
    /// stay as they were, and nothing is ended until that is repaired.
    fn load(&mut self, guard: &mut Guard, seen: Identity) -> Result<(), Problem> {
        let Ok(table) = crate::kernel::table() else {
            return Ok(());
        };
        let loaded = Loaded::from(&self.source, &self.options, table, self.home.as_deref());
        if loaded.problem.as_ref().is_some_and(Wrong::is_passing) {
            return Ok(());
        }
        self.own.settings_seen = seen;
        if let Some(problem) = &loaded.problem {
            guard.stop_ending();
            self.tell(guard.settings(), table)?;
            self.write(&format!(
                "the changed settings are wrong, so nothing is ended: {}: {problem}",
                clean(&self.source.to_string_lossy())
            ))?;
            self.pending[About::Settings as usize] = Some(wrong(problem));
            return Ok(());
        }
        self.write(&format!("the settings changed: {}", limits(&loaded, table)))?;
        self.remark(&loaded)?;
        self.notices.over(About::Settings);
        self.notices.set(loaded.settings.notify.clone());
        self.tell(&loaded.settings, table)?;
        guard.set(loaded.settings, loaded.never);
        self.compare_at = Some(Duration::ZERO);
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

fn limits(loaded: &Loaded, table: Table) -> String {
    let Limits { warn, end, .. } = loaded.settings.limits(table.limit);
    let end = end.map_or_else(|| "off".into(), |end| Number(end).to_string());
    let never = match loaded.settings.never.len() {
        0 => String::new(),
        count => format!(", {} on the list", many(length(count), "entry", "entries")),
    };
    format!("warn at {}, end programs at {end}{never}", Number(warn))
}

fn wrong(problem: &Wrong) -> Notice {
    Notice {
        about: About::Settings,
        key: problem.to_string(),
        title: "Settings are wrong".into(),
        text: "Nothing is ended. See fileguard status.".into(),
        loud: false,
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

/// The files this program runs from.
struct Own {
    program: Option<PathBuf>,
    program_seen: Identity,
    settings: PathBuf,
    settings_seen: Identity,
}

impl Own {
    fn new(settings: &Path) -> Self {
        let program = std::env::current_exe().ok();
        Self {
            program_seen: program.as_deref().and_then(identity),
            program,
            settings_seen: identity(settings),
            settings: settings.to_path_buf(),
        }
    }

    fn settings_changed(&self) -> Option<Identity> {
        Some(identity(&self.settings)).filter(|now| *now != self.settings_seen)
    }

    /// Starts again in the same process when an update replaced the program. Returns only when
    /// there was none or when that failed.
    fn start_again(&mut self) -> Option<io::Error> {
        let program = self.program.as_deref()?;
        let now = identity(program);
        if now == self.program_seen || now.is_none() {
            return None;
        }
        self.program_seen = now;
        let arguments: Vec<OsString> = std::env::args_os().skip(1).collect();
        Some(Command::new(program).args(arguments).exec())
    }
}

fn identity(path: &Path) -> Identity {
    let of = |found: Metadata| (found.ino(), found.size(), found.mtime(), found.mtime_nsec());
    std::fs::metadata(path).ok().map(of)
}

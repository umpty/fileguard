//! Notifications. Showing one starts a program, which can take long or fail, so it happens in a
//! thread of its own and the guard never waits for it.

use std::io;
use std::os::unix::fs::MetadataExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use crate::app;
use crate::journal::replace;

/// The exit code of `fileguard notice` when the user turned notifications off.
pub const FORBIDDEN: u8 = 4;
/// The exit code of `fileguard notice` when the user has not answered yet.
pub const UNDECIDED: u8 = 3;

const LONGEST: Duration = Duration::from_secs(15);
const APART: Duration = Duration::from_secs(10);
const SCRIPT: &str = "on run argv
display notification (item 2 of argv) with title (item 1 of argv)
end run";
const LOUD_SCRIPT: &str = "on run argv
display notification (item 2 of argv) with title (item 1 of argv) sound name \"Sosumi\"
end run";

/// What a notification is about. The same one is not shown twice until that is over.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum About {
    Settings,
    Table,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notice {
    pub about: About,
    /// The same for the same problem, also after the guard started again.
    pub key: String,
    pub title: String,
    pub text: String,
    /// With a sound, because there is hardly any time left.
    pub loud: bool,
}

/// Where notifications go.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Way {
    #[default]
    Screen,
    Nowhere,
    /// A program that gets the title and the text as its two arguments.
    Program(PathBuf),
}

impl std::str::FromStr for Way {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        match text {
            "on" => Ok(Self::Screen),
            "off" => Ok(Self::Nowhere),
            path if path.starts_with('/') => Ok(Self::Program(path.into())),
            other => Err(format!(
                "{:?} is not on, off or the full path of a program",
                crate::text::clean(other)
            )),
        }
    }
}

impl Way {
    fn show(&self, notice: &Notice, application: Option<&Path>) -> io::Result<()> {
        let words = [&notice.title, &notice.text];
        match self {
            Self::Nowhere => Ok(()),
            Self::Program(program) => finish(Command::new(program).args(words), LONGEST),
            Self::Screen if cfg!(debug_assertions) => {
                Err(io::Error::other("this is a build for tests"))
            }
            Self::Screen => {
                let (me, screen) = (crate::kernel::effective_user(), screen_user());
                if let Some(application) = application.filter(|path| app::is_ready(path)) {
                    let mut own = as_screen_user(&app::program(application), me, screen)?;
                    own.args(["notice", "--wait", "10"]);
                    if notice.loud {
                        own.arg("--loud");
                    }
                    own.args(words);
                    match run(&mut own, LONGEST) {
                        Ok(status) if status.success() => return Ok(()),
                        Ok(status) if status.code() == Some(FORBIDDEN.into()) => {
                            return Err(io::Error::other(
                                "they are turned off for fileguard in System Settings",
                            ));
                        }
                        _ => {}
                    }
                }
                let mut script = as_screen_user(Path::new("/usr/bin/osascript"), me, screen)?;
                let text = if notice.loud { LOUD_SCRIPT } else { SCRIPT };
                finish(script.args(["-e", text, "--"]).args(words), LONGEST)
            }
        }
    }
}

#[derive(Default)]
struct Slot {
    way: Way,
    /// One place for each subject, so that one never replaces the other.
    next: [Option<Notice>; 2],
    over: [bool; 2],
    failed: Option<String>,
}

/// Hands notices to the thread that shows them. A newer one replaces one about the same subject
/// that still waits.
pub struct Notices {
    slot: Arc<(Mutex<Slot>, Condvar)>,
}

fn open(slot: &Mutex<Slot>) -> MutexGuard<'_, Slot> {
    slot.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Notices {
    /// `application` is the one that [`crate::app`] made, and `memory` the file that remembers what
    /// was shown.
    pub fn start(
        way: Way,
        application: Option<PathBuf>,
        memory: Option<PathBuf>,
    ) -> io::Result<Self> {
        let show = move |way: &Way, notice: &Notice| way.show(notice, application.as_deref());
        let notices = Self::with(show, memory, APART)?;
        notices.set(way);
        Ok(notices)
    }

    fn with(
        show: impl Fn(&Way, &Notice) -> io::Result<()> + Send + 'static,
        memory: Option<PathBuf>,
        apart: Duration,
    ) -> io::Result<Self> {
        let slot = Arc::new((Mutex::new(Slot::default()), Condvar::new()));
        let theirs = Arc::clone(&slot);
        std::thread::Builder::new()
            .name("notices".into())
            .spawn(move || {
                let mut memory = Memory::read(memory);
                let mut earliest = [Instant::now(); 2];
                loop {
                    let notice = next(&theirs, &mut memory, earliest);
                    if memory.knows(&notice) {
                        continue;
                    }
                    earliest[notice.about as usize] = Instant::now() + apart;
                    let way = open(&theirs.0).way.clone();
                    let result = show(&way, &notice).and_then(|()| memory.remember(notice));
                    if let Err(error) = result {
                        open(&theirs.0).failed = Some(error.to_string());
                    }
                }
            })?;
        Ok(Self { slot })
    }

    /// Shows the next ones in another way.
    pub fn set(&self, way: Way) {
        open(&self.slot.0).way = way;
    }

    pub fn send(&self, notice: Notice) {
        let about = notice.about as usize;
        open(&self.slot.0).next[about] = Some(notice);
        self.slot.1.notify_one();
    }

    /// The problem is over: when it comes back it is shown again.
    pub fn over(&self, about: About) {
        open(&self.slot.0).over[about as usize] = true;
        self.slot.1.notify_one();
    }

    /// Why the last one could not be shown, told once.
    pub fn failure(&self) -> Option<String> {
        let slot = self.slot.0.try_lock();
        slot.ok().and_then(|mut slot| slot.failed.take())
    }
}

/// Waits for the next notice, and for each subject not less than until its earliest moment.
fn next(shared: &(Mutex<Slot>, Condvar), memory: &mut Memory, earliest: [Instant; 2]) -> Notice {
    let (slot, changed) = shared;
    let mut held = open(slot);
    loop {
        for about in [About::Settings, About::Table] {
            if std::mem::take(&mut held.over[about as usize]) {
                memory.forget(about);
            }
        }
        let now = Instant::now();
        let mut wait: Option<Duration> = None;
        for (place, earliest) in held.next.iter_mut().zip(earliest) {
            if place.is_some() {
                let left = earliest.saturating_duration_since(now);
                if left.is_zero()
                    && let Some(notice) = place.take()
                {
                    return notice;
                }
                wait = Some(wait.map_or(left, |wait| wait.min(left)));
            }
        }
        held = match wait {
            None => changed.wait(held).unwrap_or_else(PoisonError::into_inner),
            Some(wait) => {
                let result = changed.wait_timeout(held, wait);
                result.unwrap_or_else(PoisonError::into_inner).0
            }
        };
    }
}

/// The keys of what was shown last, kept in a file so that a new start does not repeat it.
struct Memory {
    file: Option<PathBuf>,
    keys: [String; 2],
}

impl Memory {
    fn read(file: Option<PathBuf>) -> Self {
        let text = file.as_deref().and_then(|file| std::fs::read(file).ok());
        Self {
            keys: text
                .and_then(|text| serde_json::from_slice(&text).ok())
                .unwrap_or_default(),
            file,
        }
    }

    fn knows(&self, notice: &Notice) -> bool {
        self.keys[notice.about as usize] == notice.key
    }

    fn remember(&mut self, notice: Notice) -> io::Result<()> {
        self.keys[notice.about as usize] = notice.key;
        self.write()
    }

    fn forget(&mut self, about: About) {
        if !std::mem::take(&mut self.keys[about as usize]).is_empty() {
            // The next notice is written again, and an old key only keeps one from being repeated.
            _ = self.write();
        }
    }

    fn write(&self) -> io::Result<()> {
        match &self.file {
            Some(file) => replace(file, &serde_json::to_vec(&self.keys)?),
            None => Ok(()),
        }
    }
}

fn screen_user() -> u32 {
    std::fs::metadata("/dev/console").map_or(0, |console| console.uid())
}

/// Shows that the guard is on, which is also when macOS asks whether fileguard may show anything.
/// Returns at once: the answer can take a while.
pub fn introduce(application: &Path, title: &str, text: &str) -> io::Result<()> {
    if cfg!(debug_assertions) {
        return Ok(());
    }
    let me = crate::kernel::effective_user();
    as_screen_user(&app::program(application), me, screen_user())?
        .args(["notice", "--wait", "120", title, text])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .map(|_| ())
}

/// Tells why macOS does not show the notifications of fileguard, or nothing when it does or when
/// that cannot be told.
pub fn objection(application: &Path) -> Option<&'static str> {
    if cfg!(debug_assertions) || !app::is_ready(application) {
        return None;
    }
    let me = crate::kernel::effective_user();
    let mut ask = as_screen_user(&app::program(application), me, screen_user()).ok()?;
    let status = run(ask.args(["notice", "--check"]), LONGEST).ok()?;
    (status.code() == Some(FORBIDDEN.into()) || status.code() == Some(UNDECIDED.into())).then_some(
        "macOS does not show notifications of fileguard: allow them in System Settings, Notifications",
    )
}

/// Starts a program as the user at the screen, also when the administrator asks.
fn as_screen_user(program: &Path, me: u32, screen: u32) -> io::Result<Command> {
    if me != 0 {
        return Ok(Command::new(program));
    }
    if screen == 0 {
        return Err(io::Error::other("nobody is logged in at the screen"));
    }
    let mut command = Command::new("/bin/launchctl");
    command.args(["asuser", &screen.to_string(), "/usr/bin/sudo", "-n", "-u"]);
    command.arg(format!("#{screen}")).arg(program);
    Ok(command)
}

fn finish(command: &mut Command, longest: Duration) -> io::Result<()> {
    let status = run(command, longest)?;
    if status.success() {
        return Ok(());
    }
    let program = crate::text::clean(&command.get_program().to_string_lossy());
    Err(io::Error::other(format!("{program} stopped with {status}")))
}

fn run(command: &mut Command, longest: Duration) -> io::Result<ExitStatus> {
    let program = crate::text::clean(&command.get_program().to_string_lossy());
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| io::Error::new(error.kind(), format!("{program}: {error}")))?;
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(status);
        }
        if start.elapsed() > longest {
            child.kill()?;
            child.wait()?;
            return Err(io::Error::other(format!("{program} did not end")));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::{Receiver, channel};

    use super::*;

    fn notice(about: About, key: &str) -> Notice {
        Notice {
            about,
            key: key.into(),
            title: format!("title {key}"),
            text: "text".into(),
            loud: false,
        }
    }

    fn table(key: &str) -> Notice {
        notice(About::Table, key)
    }

    fn recorder(memory: Option<PathBuf>, apart: Duration) -> (Notices, Receiver<String>) {
        let (sender, shown) = channel();
        let show = move |_: &Way, notice: &Notice| {
            sender.send(notice.key.clone()).map_err(io::Error::other)
        };
        (Notices::with(show, memory, apart).unwrap(), shown)
    }

    #[test]
    fn never_waits_and_keeps_only_the_newest() {
        let (shown, seen) = channel();
        let (go, gate) = channel::<()>();
        let show = move |_: &Way, notice: &Notice| {
            shown.send(notice.key.clone()).unwrap();
            gate.recv().map_err(io::Error::other)
        };
        let notices = Notices::with(show, None, Duration::ZERO).unwrap();
        notices.send(table("one"));
        assert_eq!(seen.recv().unwrap(), "one");
        let start = Instant::now();
        for number in 0..1000 {
            notices.send(table(&number.to_string()));
        }
        assert!(start.elapsed() < Duration::from_secs(5));
        assert_eq!(notices.failure(), None);
        go.send(()).unwrap();
        assert_eq!(seen.recv().unwrap(), "999");
        drop(go);
        while notices.failure().is_none() {
            std::thread::yield_now();
        }
    }

    #[test]
    fn one_problem_is_shown_once_also_after_a_new_start() {
        let directory = tempfile::tempdir().unwrap();
        let memory = Some(directory.path().join("shown"));
        let settings = |key| notice(About::Settings, key);
        for start in 0..3 {
            let (notices, shown) = recorder(memory.clone(), Duration::ZERO);
            notices.send(settings("line 1"));
            if start == 0 {
                assert_eq!(shown.recv().unwrap(), "line 1");
            } else {
                let again = shown.recv_timeout(Duration::from_millis(300));
                assert!(again.is_err(), "shown again at start {start}");
            }
            notices.send(table(&format!("start {start}")));
            assert_eq!(shown.recv().unwrap(), format!("start {start}"));
        }
        let (notices, shown) = recorder(memory.clone(), Duration::ZERO);
        notices.send(settings("line 2"));
        assert_eq!(shown.recv().unwrap(), "line 2");
        notices.over(About::Settings);
        notices.send(settings("line 2"));
        assert_eq!(shown.recv().unwrap(), "line 2");
        notices.over(About::Settings);
        notices.send(table("start 2"));
        notices.over(About::Table);
        notices.send(table("start 2"));
        assert_eq!(shown.recv().unwrap(), "start 2");
    }

    #[test]
    fn one_subject_never_replaces_the_other() {
        let (go, gate) = channel::<()>();
        let (sender, shown) = channel();
        let show = move |_: &Way, notice: &Notice| {
            sender.send(notice.key.clone()).unwrap();
            gate.recv().map_err(io::Error::other)
        };
        let notices = Notices::with(show, None, Duration::ZERO).unwrap();
        notices.send(table("first"));
        assert_eq!(shown.recv().unwrap(), "first");
        notices.send(notice(About::Settings, "line 1"));
        notices.send(table("second"));
        notices.send(table("third"));
        go.send(()).unwrap();
        assert_eq!(shown.recv().unwrap(), "line 1");
        go.send(()).unwrap();
        assert_eq!(shown.recv().unwrap(), "third");
    }

    #[test]
    fn they_do_not_follow_each_other_closely() {
        let (notices, shown) = recorder(None, Duration::from_secs(3600));
        notices.send(table("first"));
        assert_eq!(shown.recv().unwrap(), "first");
        notices.send(table("second"));
        assert!(shown.recv_timeout(Duration::from_millis(300)).is_err());
        notices.send(notice(About::Settings, "line 1"));
        assert_eq!(
            shown.recv_timeout(Duration::from_secs(60)).unwrap(),
            "line 1",
            "another subject does not wait"
        );
    }

    #[test]
    fn a_program_gets_the_title_and_the_text() {
        let directory = tempfile::tempdir().unwrap();
        let program = directory.path().join("stand-in");
        let script = "#!/bin/sh\nprintf '%s|' \"$#\" \"$@\" > \"$0.said\"\n";
        std::fs::write(&program, script).unwrap();
        let mode = std::os::unix::fs::PermissionsExt::from_mode(0o755);
        std::fs::set_permissions(&program, mode).unwrap();
        let way: Way = program.to_str().unwrap().parse().unwrap();
        way.show(&table("a \"b\" $(c)"), None).unwrap();
        let said = std::fs::read_to_string(program.with_extension("said")).unwrap();
        assert_eq!(said, "2|title a \"b\" $(c)|text|");
        assert_eq!("on".parse(), Ok(Way::Screen));
        assert!("stand-in".parse::<Way>().is_err());
        assert!(Way::Nowhere.show(&table("x"), None).is_ok());
        let refused = Way::Screen.show(&table("x"), None).unwrap_err();
        assert!(refused.to_string().contains("build for tests"));
    }

    #[test]
    fn an_administrator_shows_it_to_the_user_at_the_screen() {
        let words = |command: Command| -> Vec<String> {
            std::iter::once(command.get_program())
                .chain(command.get_args())
                .map(|word| word.to_string_lossy().into_owned())
                .collect()
        };
        let program = Path::new("/a/fileguard");
        let mine = words(as_screen_user(program, 501, 501).unwrap());
        assert_eq!(mine, ["/a/fileguard"]);
        let root = words(as_screen_user(program, 0, 502).unwrap());
        assert_eq!(
            root,
            [
                "/bin/launchctl",
                "asuser",
                "502",
                "/usr/bin/sudo",
                "-n",
                "-u",
                "#502",
                "/a/fileguard"
            ]
        );
        assert!(as_screen_user(program, 0, 0).is_err());
    }

    #[test]
    fn a_program_that_fails_or_hangs_is_an_error() {
        let long = Duration::from_secs(60);
        assert!(finish(&mut Command::new("/usr/bin/true"), long).is_ok());
        assert!(finish(&mut Command::new("/usr/bin/false"), long).is_err());
        assert!(finish(&mut Command::new("/nowhere"), long).is_err());
        let hanging = finish(Command::new("/bin/sleep").arg("60"), Duration::ZERO);
        assert!(hanging.unwrap_err().to_string().contains("did not end"));
    }
}

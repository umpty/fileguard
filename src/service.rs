//! Starting the guard by itself: turning it on and off, and how it is doing.

use std::fmt::Write as _;
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, Write as _};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use thiserror::Error;

use crate::app::{self, IDENTIFIER as LABEL};
use crate::kernel::{Mac, holder};
use crate::settings::EXAMPLE;
use crate::system::{Signal, System};
use crate::text::clean;

const LONGEST: Duration = Duration::from_secs(20);
const A_MOMENT: Duration = Duration::from_secs(3);

#[derive(Debug, Error)]
pub enum Problem {
    #[error("cannot {what} {}: {cause}", clean(&.path.to_string_lossy()))]
    File {
        what: &'static str,
        path: PathBuf,
        cause: io::Error,
    },
    #[error("launchctl {what} failed: {said}")]
    Launch { what: &'static str, said: String },
    #[error("the guard did not start. {} may tell why", clean(&.0.to_string_lossy()))]
    Silent(PathBuf),
    #[error("the guard is still running as process {0}")]
    Remains(i32),
    #[error("{} can be changed by others than the administrator, so no program is run from there", clean(&.0.to_string_lossy()))]
    Foreign(PathBuf),
    #[error("the home directory is not known: HOME is not set to a full path")]
    Homeless,
}

/// Where the guard of one user, or of the administrator, keeps its things.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    pub user: u32,
    pub launchctl: PathBuf,
    pub agent: PathBuf,
    pub settings: PathBuf,
    pub log: PathBuf,
    /// The application that notifications come from.
    pub application: PathBuf,
    /// The administrator runs a copy that no other user can change.
    pub copy: Option<PathBuf>,
}

impl Place {
    /// The place for this user. `variable` reads the environment.
    pub fn of(
        user: u32,
        variable: impl Fn(&str) -> Option<std::ffi::OsString>,
    ) -> Result<Self, Problem> {
        if user == 0 {
            return Ok(Self::administrator(Path::new("/")));
        }
        let directory = |name: &str| {
            variable(name)
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
        };
        let home = directory("HOME").ok_or(Problem::Homeless)?;
        let library = home.join("Library");
        Ok(Self {
            user,
            launchctl: "/bin/launchctl".into(),
            agent: library.join(format!("LaunchAgents/{LABEL}.plist")),
            settings: directory("XDG_CONFIG_HOME")
                .unwrap_or_else(|| library.join("Application Support"))
                .join("fileguard/settings"),
            log: directory("XDG_STATE_HOME")
                .unwrap_or_else(|| library.join("Logs"))
                .join("fileguard/guard.log"),
            application: library.join("Application Support/fileguard/fileguard.app"),
            copy: None,
        })
    }

    fn administrator(root: &Path) -> Self {
        let library = root.join("Library");
        let own = library.join("Application Support/fileguard");
        Self {
            user: 0,
            launchctl: "/bin/launchctl".into(),
            agent: library.join(format!("LaunchDaemons/{LABEL}.plist")),
            settings: own.join("settings"),
            log: library.join("Logs/fileguard/guard.log"),
            application: own.join("fileguard.app"),
            copy: Some(own.join("fileguard")),
        }
    }

    fn domain(&self) -> String {
        if self.user == 0 {
            "system".into()
        } else {
            format!("gui/{}", self.user)
        }
    }

    fn service(&self) -> String {
        format!("{}/{LABEL}", self.domain())
    }

    fn agent_text(&self, program: &Path) -> String {
        let words = [
            program.to_string_lossy(),
            "watch".into(),
            "--settings".into(),
            self.settings.to_string_lossy(),
            "--log".into(),
            self.log.to_string_lossy(),
        ];
        let words = words.iter().fold(String::new(), |mut text, word| {
            _ = writeln!(text, "\t\t<string>{}</string>", escape(word));
            text
        });
        format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>
<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">
<plist version=\"1.0\">
<dict>
\t<key>Label</key>
\t<string>{LABEL}</string>
\t<key>ProgramArguments</key>
\t<array>
{words}\t</array>
\t<key>RunAtLoad</key>
\t<true/>
\t<key>KeepAlive</key>
\t<true/>
\t<key>ProcessType</key>
\t<string>Interactive</string>
</dict>
</plist>
"
        )
    }

    /// The process that guards from here, if one does.
    pub fn running(&self) -> io::Result<Option<i32>> {
        match File::open(&self.log) {
            Ok(log) => Ok(holder(&log)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// The same, and looks for a moment longer when the guard is meant to be on: it lets go of its
    /// log for an instant when it goes on with a new version.
    pub fn running_now(&self) -> io::Result<Option<i32>> {
        let start = Instant::now();
        loop {
            let found = self.running()?;
            if found.is_some() || !self.agent.exists() || start.elapsed() > A_MOMENT {
                return Ok(found);
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Turns the guard on, or on again with the present program, and returns its process.
    pub fn turn_on(&self, program: &Path) -> Result<i32, Problem> {
        let program = match &self.copy {
            Some(copy) => {
                self.copy_program(program, copy)?;
                copy
            }
            None => program,
        };
        if !self.settings.exists() {
            write(&self.settings, EXAMPLE.as_bytes(), 0o644)?;
        }
        write(&self.agent, self.agent_text(program).as_bytes(), 0o644)?;
        self.stop()?;
        self.launchctl("enable", &[&self.service()])?;
        self.launchctl(
            "bootstrap",
            &[&self.domain(), &self.agent.to_string_lossy()],
        )?;
        let start = Instant::now();
        while start.elapsed() < LONGEST {
            if let Ok(Some(pid)) = self.running() {
                return Ok(pid);
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        Err(Problem::Silent(self.log.clone()))
    }

    /// Turns the guard off. Settings and log stay. Tells whether it was on.
    pub fn turn_off(&self) -> Result<bool, Problem> {
        let was = self.agent.exists() | self.stop()?;
        let problem = |path: &Path, cause| Problem::File {
            what: "remove",
            path: path.to_path_buf(),
            cause,
        };
        match fs::remove_file(&self.agent) {
            Err(cause) if cause.kind() != io::ErrorKind::NotFound => {
                return Err(problem(&self.agent, cause));
            }
            _ => {}
        }
        self.stop_notices();
        if let Some(copy) = &self.copy {
            match fs::remove_file(copy) {
                Err(cause) if cause.kind() != io::ErrorKind::NotFound => {
                    return Err(problem(copy, cause));
                }
                _ => {}
            }
        }
        app::remove(&self.application).map_err(|cause| problem(&self.application, cause))?;
        Ok(was)
    }

    /// Ends what still waits for the answer of the user to the question of macOS.
    fn stop_notices(&self) {
        let program = app::program(&self.application);
        let (Ok(program), Ok(mut mac)) = (fs::canonicalize(program), Mac::new()) else {
            return;
        };
        for process in mac.processes() {
            if mac.path(process.pid).as_deref() == Some(&program)
                && let Some(target) = process.target()
            {
                // When it just ended by itself there is nothing left to do.
                _ = mac.signal(target, Signal::Ask);
            }
        }
    }

    /// Stops the service and waits until it is gone. Tells whether it was there.
    fn stop(&self) -> Result<bool, Problem> {
        if self.launchctl("print", &[&self.service()]).is_err() {
            return Ok(false);
        }
        self.launchctl("bootout", &[&self.service()])?;
        let start = Instant::now();
        while self.launchctl("print", &[&self.service()]).is_ok() {
            if start.elapsed() > LONGEST {
                return match self.running() {
                    Ok(Some(pid)) => Err(Problem::Remains(pid)),
                    _ => Err(Problem::Launch {
                        what: "bootout",
                        said: "the service is still there".into(),
                    }),
                };
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        Ok(true)
    }

    fn launchctl(&self, what: &'static str, arguments: &[&str]) -> Result<(), Problem> {
        let output = Command::new(&self.launchctl)
            .arg(what)
            .args(arguments)
            .output()
            .map_err(|cause| Problem::File {
                what: "run",
                path: self.launchctl.clone(),
                cause,
            })?;
        if output.status.success() {
            return Ok(());
        }
        let said = String::from_utf8_lossy(&output.stderr);
        Err(Problem::Launch {
            what,
            said: clean(said.lines().next().unwrap_or("it gave no reason")),
        })
    }

    fn copy_program(&self, program: &Path, copy: &Path) -> Result<(), Problem> {
        let directory = copy.parent().unwrap_or(copy);
        make_directory(directory)?;
        let owner = fs::metadata(directory).map_err(|cause| Problem::File {
            what: "read",
            path: directory.to_path_buf(),
            cause,
        })?;
        if owner.uid() != self.user || owner.mode() & 0o022 != 0 {
            return Err(Problem::Foreign(directory.to_path_buf()));
        }
        let bytes = fs::read(program).map_err(|cause| Problem::File {
            what: "read",
            path: program.to_path_buf(),
            cause,
        })?;
        write(copy, &bytes, 0o755)
    }
}

/// The administrator's guard, as far as another user can tell.
pub fn has_administrator() -> bool {
    Place::administrator(Path::new("/")).agent.exists()
}

fn make_directory(directory: &Path) -> Result<(), Problem> {
    DirBuilder::new()
        .recursive(true)
        .mode(0o755)
        .create(directory)
        .map_err(|cause| Problem::File {
            what: "make",
            path: directory.to_path_buf(),
            cause,
        })
}

/// Writes a whole file under another name and puts it in place, so that nobody sees half of it.
fn write(path: &Path, content: &[u8], mode: u32) -> Result<(), Problem> {
    let problem = |cause| Problem::File {
        what: "write",
        path: path.to_path_buf(),
        cause,
    };
    if let Some(directory) = path.parent() {
        make_directory(directory)?;
    }
    let mut name = path.as_os_str().to_owned();
    name.push(format!(".{}", std::process::id()));
    let temporary = PathBuf::from(name);
    let result = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(mode)
        .open(&temporary)
        .and_then(|mut file| {
            file.write_all(content)?;
            file.set_permissions(fs::Permissions::from_mode(mode))?;
            file.sync_all()?;
            fs::rename(&temporary, path)
        });
    if result.is_err() {
        _ = fs::remove_file(&temporary);
    }
    result.map_err(problem)
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;

    use super::*;

    fn place(user: u32, variables: &[(&str, &str)]) -> Result<Place, Problem> {
        Place::of(user, |name| {
            let found = variables.iter().find(|(known, _)| *known == name);
            found.map(|(_, value)| OsString::from(value))
        })
    }

    #[test]
    fn everything_has_its_usual_place() {
        let mine = place(501, &[("HOME", "/Users/a")]).unwrap();
        assert_eq!(
            [&mine.agent, &mine.settings, &mine.log],
            [
                Path::new("/Users/a/Library/LaunchAgents/io.github.umpty.fileguard.plist"),
                Path::new("/Users/a/Library/Application Support/fileguard/settings"),
                Path::new("/Users/a/Library/Logs/fileguard/guard.log"),
            ]
        );
        assert_eq!(mine.service(), "gui/501/io.github.umpty.fileguard");
        let variables = [
            ("HOME", "/Users/a"),
            ("XDG_CONFIG_HOME", "/c"),
            ("XDG_STATE_HOME", "relative"),
        ];
        let moved = place(501, &variables).unwrap();
        assert_eq!(moved.settings, Path::new("/c/fileguard/settings"));
        assert_eq!(moved.log, mine.log);
        assert!(matches!(place(501, &[]), Err(Problem::Homeless)));

        let root = place(0, &[("HOME", "/Users/a"), ("XDG_CONFIG_HOME", "/c")]).unwrap();
        assert_eq!(root.service(), "system/io.github.umpty.fileguard");
        for path in [&root.agent, &root.settings, &root.log] {
            assert!(path.starts_with("/Library"), "{}", path.display());
        }
        assert!(root.copy.unwrap().starts_with("/Library"));
    }

    #[test]
    fn the_agent_is_a_valid_list_with_the_exact_words() {
        let mut place = place(501, &[("HOME", "/Users/a&b <c>")]).unwrap();
        let directory = tempfile::tempdir().unwrap();
        place.agent = directory.path().join("agent.plist");
        write(
            &place.agent,
            place.agent_text(Path::new("/bin/x \"y\"")).as_bytes(),
            0o644,
        )
        .unwrap();
        let output = Command::new("/usr/bin/plutil")
            .args(["-extract", "ProgramArguments", "json", "-o", "-"])
            .arg(&place.agent)
            .output()
            .unwrap();
        let words: Vec<String> = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(
            words,
            [
                "/bin/x \"y\"",
                "watch",
                "--settings",
                "/Users/a&b <c>/Library/Application Support/fileguard/settings",
                "--log",
                "/Users/a&b <c>/Library/Logs/fileguard/guard.log"
            ]
        );
    }
}

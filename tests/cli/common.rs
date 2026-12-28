use std::fs::Permissions;
use std::io::{BufRead, BufReader};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

pub(crate) const PROGRAM: &str = env!("CARGO_BIN_EXE_fileguard");
const PATIENCE: Duration = Duration::from_secs(120);

/// The program with a home directory of its own, so that a test never changes the real one.
pub(crate) fn program_at(home: &Path) -> Command {
    let mut program = Command::new(PROGRAM);
    program
        .env("HOME", home)
        .env_remove("XDG_CONFIG_HOME")
        .env_remove("XDG_STATE_HOME")
        .env("FILEGUARD_TEST", std::process::id().to_string());
    program
}

const ALLOW: &str = "FILEGUARD_TESTS_MAY_END";

/// A guard that ends programs could end one of yours when a test goes wrong.
pub(crate) fn may_end(is_virtual: bool, allowed: Option<&str>) -> Result<(), String> {
    if is_virtual || allowed == Some("1") {
        return Ok(());
    }
    Err(format!(
        "this test starts a guard that ends programs, so it only runs in a virtual Mac, or anywhere with {ALLOW}=1"
    ))
}

fn is_virtual() -> bool {
    let output = Command::new("/usr/sbin/sysctl")
        .args(["-n", "kern.hv_vmm_present"])
        .output();
    output.is_ok_and(|output| output.stdout.trim_ascii() == b"1")
}

/// Whether these options or settings turn ending on.
pub(crate) fn turns_ending_on(settings: &str, arguments: &[&str]) -> bool {
    let is_set = |line: &str| {
        line.split_once('=')
            .is_some_and(|(name, value)| name.trim() == "end" && value.trim() != "off")
    };
    settings.lines().any(is_set) || arguments.iter().any(|word| word.starts_with("--end"))
}

pub(crate) fn fileguard(arguments: &[&str]) -> Output {
    program_at(Path::new(env!("CARGO_TARGET_TMPDIR")))
        .args(arguments)
        .output()
        .unwrap()
}

pub(crate) fn text(bytes: &[u8]) -> String {
    String::from_utf8(bytes.to_vec()).unwrap()
}

pub(crate) fn open_now() -> u64 {
    let output = fileguard(&["list", "--json", "--top", "0"]);
    let json: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    json["open"].as_u64().unwrap()
}

/// Whether a process has at least this many files open.
pub(crate) fn holds(pid: u32, files: u64) -> bool {
    let output = fileguard(&["--json", "--all"]);
    let json: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let mut processes = json["processes"].as_array().unwrap().iter();
    processes.any(|process| process["pid"] == pid && process["files"].as_u64() >= Some(files))
}

pub(crate) fn wait_for(what: &str, mut condition: impl FnMut() -> bool) {
    let start = Instant::now();
    while !condition() {
        assert!(start.elapsed() < PATIENCE, "never happened: {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// A process that is stopped when the test ends.
pub(crate) struct Running(Child, Option<PathBuf>);

impl Drop for Running {
    fn drop(&mut self) {
        if self.1.is_some() {
            let group = format!("-{}", self.pid());
            let kill = Command::new("/bin/kill")
                .args(["-9", "--", &group])
                .output();
            assert!(kill.is_ok());
        }
        _ = self.0.kill();
        _ = self.0.wait();
        if let Some(program) = &self.1 {
            _ = std::fs::remove_file(program);
        }
    }
}

impl Running {
    pub(crate) fn pid(&self) -> u32 {
        self.0.id()
    }

    /// The file of the program that runs.
    pub(crate) fn file(&self) -> &Path {
        self.1.as_deref().unwrap()
    }

    pub(crate) fn is_gone(&mut self) -> bool {
        self.0.try_wait().unwrap().is_some()
    }

    pub(crate) fn stop(&mut self) -> Option<i32> {
        let pid = self.pid().to_string();
        assert!(
            Command::new("/bin/kill")
                .arg(pid)
                .status()
                .unwrap()
                .success()
        );
        self.0.wait().unwrap().code()
    }
}

/// A guard with low limits, whose output is read line by line.
pub(crate) struct Watch {
    pub(crate) process: Running,
    lines: Receiver<String>,
    pub(crate) said: String,
}

impl Watch {
    /// Notifications go to a stand-in next to the settings, never to the screen.
    pub(crate) fn start(settings: &Path, arguments: &[&str]) -> Self {
        let text = std::fs::read_to_string(settings).unwrap_or_default();
        if turns_ending_on(&text, arguments) {
            let allowed = std::env::var(ALLOW).ok();
            may_end(is_virtual(), allowed.as_deref()).unwrap();
        }
        const {
            assert!(
                cfg!(debug_assertions),
                "only a build for tests stops with its test"
            );
        };
        let stand_in = settings.with_file_name("stand-in");
        let script = "#!/bin/sh\necho \"$1 / $2\" >> \"$0.said\"\n";
        std::fs::write(&stand_in, script).unwrap();
        std::fs::set_permissions(&stand_in, Permissions::from_mode(0o755)).unwrap();
        let mut child = program_at(settings.parent().unwrap())
            .args(["watch", "--notify"])
            .arg(&stand_in)
            .arg("--settings")
            .arg(settings)
            .args(arguments)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let output = BufReader::new(child.stdout.take().unwrap());
        let (sender, lines) = channel();
        std::thread::spawn(move || {
            for line in output.lines().map_while(Result::ok) {
                _ = sender.send(line);
            }
        });
        Self {
            process: Running(child, None),
            lines,
            said: String::new(),
        }
    }

    pub(crate) fn wait_for(&mut self, part: &str) {
        let start = Instant::now();
        while !self.said.contains(part) {
            assert!(start.elapsed() < PATIENCE, "no {part:?} in:\n{}", self.said);
            if let Ok(line) = self.lines.recv_timeout(Duration::from_millis(100)) {
                self.said.push_str(&line);
                self.said.push('\n');
            }
        }
    }
}

/// What the stand-in was asked to show.
pub(crate) fn shown(settings: &Path) -> String {
    std::fs::read_to_string(settings.with_file_name("stand-in.said")).unwrap_or_default()
}

/// Starts a program of this name that opens files and holds them, in a process group of its own.
/// `before` is shell code that runs first, such as `trap '' TERM`, and `files` is for `RUNAWAY`.
pub(crate) fn runaway(name: &str, before: &str, files: &str) -> Running {
    let original = std::env::current_exe().unwrap();
    let own = original.with_file_name(format!("{name}-{}", std::process::id()));
    std::fs::copy(&original, &own).unwrap();
    let child = Command::new("/bin/sh")
        .args([
            "-c",
            &format!("ulimit -n 8000; {before}\nexec \"$0\" \"$@\""),
        ])
        .arg(&own)
        .args(["--exact", "open_files", "--ignored"])
        .env("RUNAWAY", files)
        .env("RUNAWAY_PARENT", std::process::id().to_string())
        .stdout(Stdio::null())
        .process_group(0)
        .spawn()
        .unwrap();
    Running(child, Some(own))
}

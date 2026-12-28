//! `on` and `off` themselves reach the service of the user who runs the tests, so here they only
//! run dry. `live/service.sh` runs them for real.

use std::path::Path;
use std::process::{Command, Output};

use serde_json::Value;

use crate::common::{PROGRAM, Watch, text};

const HOME: &str = "Library/Application Support/fileguard";

fn at_home(home: &Path, arguments: &[&str]) -> Output {
    Command::new(PROGRAM)
        .args(arguments)
        .env("HOME", home)
        .env_remove("XDG_CONFIG_HOME")
        .env_remove("XDG_STATE_HOME")
        .output()
        .unwrap()
}

#[test]
fn tells_that_the_guard_is_off() {
    let home = tempfile::tempdir().unwrap();
    let output = at_home(home.path(), &["status"]);
    assert_eq!(output.status.code(), Some(1));
    let said = text(&output.stdout);
    for part in [
        "guard        off\n",
        "ends from    off\n",
        "fileguard on starts it",
    ] {
        assert!(said.contains(part), "{said}");
    }
    assert_eq!(std::fs::read_dir(home.path()).unwrap().count(), 0);
}

#[test]
fn tells_the_limits_and_what_is_wrong() {
    let home = tempfile::tempdir().unwrap();
    let own = home.path().join(HOME);
    std::fs::create_dir_all(&own).unwrap();
    let settings = own.join("settings");
    std::fs::write(
        &settings,
        "notify = off\nend = 90%\nnever = launchd\nnever = nobody here\n",
    )
    .unwrap();
    let log = home.path().join("Library/Logs/fileguard/guard.log");
    let guard = Watch::start(&settings, &["--log", log.to_str().unwrap()]);

    let mut output = at_home(home.path(), &["status"]);
    crate::common::wait_for("the guard runs", || {
        output = at_home(home.path(), &["status"]);
        output.status.success()
    });
    let said = text(&output.stdout);
    let running = format!("guard        on, process {}\n", guard.process.pid());
    assert!(said.contains(&running), "{said}");
    assert!(
        said.contains(" (90%)\n")
            && said.contains("never ends   nobody here, means nothing that runs now\n")
    );
    assert!(!said.contains("problem"));

    std::fs::write(&settings, "end = 1\nnotify = off\nwran = 2\n").unwrap();
    let mut json = Value::Null;
    crate::common::wait_for("the guard ends nothing any more", || {
        let output = at_home(home.path(), &["status", "--json"]);
        assert_eq!(output.status.code(), Some(1));
        json = serde_json::from_slice(&output.stdout).unwrap();
        json["end"] == Value::Null
    });
    assert_eq!(json["running"], true);
    assert_eq!(json["pid"], guard.process.pid());
    assert_eq!(json["end"], Value::Null);
    let problems = json["problems"].to_string();
    assert!(problems.contains("end at 1 is below warn at"), "{problems}");
}

#[test]
fn a_dry_run_changes_nothing() {
    let home = tempfile::tempdir().unwrap();
    for (command, part) in [("on", "would make "), ("off", "would stop the guard\n")] {
        let output = at_home(home.path(), &[command, "--dry-run"]);
        assert!(output.status.success());
        let said = text(&output.stdout);
        assert!(said.starts_with(part) && said.contains("io.github.umpty.fileguard.plist"));
    }
    assert_eq!(std::fs::read_dir(home.path()).unwrap().count(), 0);
    let homeless = at_home(Path::new(""), &["on", "--dry-run"]);
    assert_eq!(homeless.status.code(), Some(1));
    assert!(text(&homeless.stderr).contains("HOME is not set"));
}

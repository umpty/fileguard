use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, PoisonError};

use crate::common::{Watch, fileguard, open_now, runaway, shown, text, wait_for};

/// These tests change how many files are open, so they run one at a time.
fn alone() -> MutexGuard<'static, ()> {
    static ONE: Mutex<()> = Mutex::new(());
    ONE.lock().unwrap_or_else(PoisonError::into_inner)
}

struct Place {
    _directory: tempfile::TempDir,
    settings: PathBuf,
    log: PathBuf,
}

fn place(settings: &str) -> Place {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("settings");
    std::fs::write(&path, settings).unwrap();
    Place {
        settings: path,
        log: directory.path().join("logs/guard.log"),
        _directory: directory,
    }
}

/// Warn 2,000 files from here, and end 4,000 files from here.
fn limits() -> (String, String) {
    let open = open_now();
    ((open + 2000).to_string(), (open + 4000).to_string())
}

#[test]
fn warns_and_ends_nothing() {
    let _alone = alone();
    let place = place("");
    let (warn, _) = limits();
    let mut watch = Watch::start(&place.settings, &["--warn", &warn]);
    watch.wait_for("end programs at off");
    let mut culprit = runaway("greedy", "", "5500");
    watch.wait_for("files are open (");
    watch.wait_for(&format!("  {} greedy-", culprit.pid()));
    watch.wait_for("not counted: ");
    assert!(watch.said.contains("started by"), "{}", watch.said);
    assert!(watch.said.contains("has open /dev/null"), "{}", watch.said);
    std::thread::sleep(std::time::Duration::from_secs(1));
    assert!(!culprit.is_gone());
    wait_for("a notification", || {
        shown(&place.settings).contains(" opened ")
    });
    drop(culprit);
    watch.wait_for("calm again");
    assert_eq!(shown(&place.settings).lines().count(), 1);
    assert_eq!(watch.process.stop(), Some(143));
    watch.wait_for("stopped by signal 15");
}

#[test]
fn asks_the_culprit_to_end_and_nobody_else() {
    let _alone = alone();
    let place = place("");
    let (warn, end) = limits();
    let mut watch = Watch::start(
        &place.settings,
        &["--warn", &warn, "--end", &end, "--least", "1000"],
    );
    watch.wait_for("watches as process");
    let mut quiet = runaway("quiet", "", "900");
    let mut culprit = runaway("greedy", "", "5000");
    let pid = culprit.pid();
    watch.wait_for(&format!("asked to end: {pid} greedy-"));
    watch.wait_for(&format!("gone: {pid} greedy-"));
    wait_for("the culprit ends", || culprit.is_gone());
    assert!(!quiet.is_gone());
    assert!(!watch.said.contains("by force"), "{}", watch.said);
}

#[test]
fn ends_one_that_does_not_listen_by_force() {
    let _alone = alone();
    let place = place("");
    let (warn, end) = limits();
    let mut watch = Watch::start(
        &place.settings,
        &["--warn", &warn, "--end", &end, "--least", "1000"],
    );
    watch.wait_for("watches as process");
    let mut culprit = runaway("deaf", "trap '' TERM", "5000");
    let pid = culprit.pid();
    watch.wait_for(&format!("asked to end: {pid} deaf-"));
    watch.wait_for(&format!("ending by force: {pid} deaf-"));
    watch.wait_for(&format!("gone: {pid} deaf-"));
    assert!(culprit.is_gone() || culprit.stop().is_none());
}

#[test]
fn leaves_a_program_on_the_list_alone() {
    let _alone = alone();
    let place = place("");
    let (warn, end) = limits();
    let kept = format!("kept-{}", std::process::id());
    let mut watch = Watch::start(
        &place.settings,
        &[
            "--warn", &warn, "--end", &end, "--least", "1000", "--never", &kept,
        ],
    );
    watch.wait_for("watches as process");
    let mut culprit = runaway("kept", "", "5000");
    watch.wait_for("it is on the list of programs that are never ended");
    assert!(!culprit.is_gone());
    assert!(!watch.said.contains("asked to end"), "{}", watch.said);
}

#[test]
fn ends_a_group_that_did_it_together() {
    let _alone = alone();
    let place = place("");
    let (warn, end) = limits();
    let mut watch = Watch::start(
        &place.settings,
        &["--warn", &warn, "--end", &end, "--least", "1500"],
    );
    watch.wait_for("watches as process");
    let mut culprit = runaway("herd", "", "600 0 9");
    watch.wait_for("asked to end: ");
    watch.wait_for("of the same group");
    watch.wait_for("gone: ");
    wait_for("the first of the group ends", || culprit.is_gone());
    watch.wait_for("calm again");
}

#[test]
fn a_log_is_kept_by_one_guard_and_follows_the_settings() {
    let _alone = alone();
    let place = place("never = first\n");
    let log = place.log.to_str().unwrap();
    let read = || std::fs::read_to_string(&place.log).unwrap_or_default();
    let mut watch = Watch::start(&place.settings, &["--log", log]);
    wait_for("the guard starts", || read().contains("watches as process"));

    let settings = place.settings.to_str().unwrap();
    let second = fileguard(&["watch", "--settings", settings, "--log", log]);
    assert_eq!(second.status.code(), Some(1));
    let pid = watch.process.pid();
    let busy = format!("fileguard: another guard writes to {log}, process {pid}\n");
    assert_eq!(text(&second.stderr), busy);

    std::fs::write(&place.settings, "warn = nonsense\n").unwrap();
    wait_for("wrong settings are named", || {
        read().contains("settings are not used")
    });
    assert_eq!(read().matches("watches as process").count(), 1);
    std::fs::write(&place.settings, "warn = 12,345\nwrong = 1\n").unwrap();
    wait_for("the settings are taken over", || {
        read().contains("warn at 12,345")
    });
    assert!(read().contains("there is no setting wrong"));
    assert_eq!(read().matches(&format!("as process {pid}:")).count(), 2);
    assert_eq!(watch.process.stop(), Some(143));
    assert!(read().contains("stopped by signal 15"));
}

#[test]
fn wrong_settings_stop_a_terminal_but_not_the_service() {
    let place = place("end = 1%\n");
    let settings = place.settings.to_str().unwrap();
    let output = fileguard(&["watch", "--settings", settings]);
    assert_eq!(output.status.code(), Some(1));
    assert!(text(&output.stderr).contains("is below warn at"));

    let log = place.log.to_str().unwrap();
    let read = || std::fs::read_to_string(&place.log).unwrap_or_default();
    let shown = || shown(&place.settings);
    let line = "Settings are wrong / Nothing is ended. See fileguard status.\n";
    for start in 1..=3 {
        let mut watch = Watch::start(&place.settings, &["--log", log]);
        wait_for("the guard starts", || {
            read().matches("the settings are wrong").count() == start
        });
        wait_for("the problem is shown", || !shown().is_empty());
        std::thread::sleep(std::time::Duration::from_millis(600));
        assert_eq!(watch.process.stop(), Some(143));
        assert_eq!(shown(), line, "one problem is one notification");
    }
    assert!(read().contains("end programs at off"));
    std::fs::write(&place.settings, "end = 2%\n").unwrap();
    let _watch = Watch::start(&place.settings, &["--log", log]);
    wait_for("another problem is shown", || shown() == line.repeat(2));
}

#[test]
fn a_closed_output_ends_the_guard() {
    let place = place("");
    let output = std::process::Command::new("/bin/sh")
        .args([
            "-c",
            "\"$0\" watch --notify off --settings \"$1\" --warn 1 | head -n 1",
        ])
        .arg(crate::common::PROGRAM)
        .arg(&place.settings)
        .output()
        .unwrap();
    assert!(text(&output.stdout).contains("watches as process"));
    assert_eq!(text(&output.stderr), "");
}

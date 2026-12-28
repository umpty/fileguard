use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, PoisonError};

use crate::common::{
    Watch, fileguard, holds, may_end, open_now, program_at, runaway, shown, text, turns_ending_on,
    wait_for,
};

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

/// Warn 1,500 files from here, and end 3,500 files from here. The other programs of the machine come
/// and go meanwhile, so the culprits take a good deal more.
fn limits() -> (String, String) {
    let open = open_now();
    ((open + 1500).to_string(), (open + 3500).to_string())
}

#[test]
fn warns_and_ends_nothing() {
    let _alone = alone();
    let place = place("");
    let (warn, _) = limits();
    let mut watch = Watch::start(&place.settings, &["--warn", &warn, "--least", "300"]);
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
    let mut culprit = runaway("greedy", "", "5500");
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
    let mut culprit = runaway("deaf", "trap '' TERM", "5500");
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
    let mut culprit = runaway("kept", "", "5500");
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
        &["--warn", &warn, "--end", &end, "--least", "1000"],
    );
    watch.wait_for("watches as process");
    let _culprits = runaway("herd", "", "620 0 9");
    watch.wait_for("asked to end: ");
    watch.wait_for("of the same group");
    watch.wait_for("gone: ");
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
        read().contains("the changed settings are wrong, so nothing is ended")
    });
    assert_eq!(read().matches("watches as process").count(), 1);
    std::fs::write(
        &place.settings,
        "warn = 12,345\nwrong = 1\nnever = second\n",
    )
    .unwrap();
    wait_for("the settings are taken over", || {
        read().contains(
            "the settings changed: warn at 12,345, end programs at off, 1 entry on the list",
        )
    });
    assert!(read().contains("there is no setting wrong"));
    assert_eq!(read().matches("watches as process").count(), 1);
    assert_eq!(watch.process.stop(), Some(143));
    assert!(read().contains("stopped by signal 15"));
}

/// The change is made while the table is above the first limit, as a user does after a warning.
#[test]
fn a_program_that_comes_on_the_list_during_an_alarm_is_spared() {
    let _alone = alone();
    let (warn, end) = limits();
    let kept = format!("saved-{}", std::process::id());
    let on = format!("warn = {warn}\nend = {end}\nleast = 1000\n");
    let place = place(&on);
    let log = place.log.to_str().unwrap();
    let read = || std::fs::read_to_string(&place.log).unwrap_or_default();
    let _watch = Watch::start(&place.settings, &["--log", log]);
    wait_for("the guard starts", || read().contains("watches as process"));
    let mut culprit = runaway("saved", "", "5500 1500");
    wait_for("the warning", || read().contains("files are open ("));
    std::fs::write(&place.settings, format!("{on}never = {kept}\n")).unwrap();
    wait_for("the change", || read().contains("1 entry on the list"));
    wait_for("the limit", || {
        read().contains("it is on the list of programs")
    });
    assert!(!culprit.is_gone());
    assert!(!read().contains("asked to end"), "{}", read());
}

/// The one on the list takes the most, and another program some files as programs do.
#[test]
fn another_program_does_not_pay_for_one_on_the_list() {
    let _alone = alone();
    let (warn, end) = limits();
    let place = place("");
    let kept = format!("spared-{}", std::process::id());
    let mut arguments = vec!["--warn", &warn, "--end", &end, "--least", "800"];
    arguments.extend(["--never", &kept, "--never", "nobody"]);
    let mut watch = Watch::start(&place.settings, &arguments);
    watch.wait_for("never = nobody means no program that runs now");
    let mut innocent = runaway("editor", "", "1000");
    wait_for("the innocent one", || holds(innocent.pid(), 1000));
    let mut culprit = runaway("spared", "", "5500");
    watch.wait_for(&format!("nothing is ended: {} spared-", culprit.pid()));
    std::thread::sleep(std::time::Duration::from_secs(2));
    assert!(!innocent.is_gone() && !culprit.is_gone());
    assert!(!watch.said.contains("asked to end"), "{}", watch.said);
}

#[test]
fn an_entry_without_a_program_is_named_after_a_change_and_not_at_a_login() {
    let _alone = alone();
    let place = place("end = 90%\nnever = nobody\n");
    let log = place.log.to_str().unwrap();
    let read = || std::fs::read_to_string(&place.log).unwrap_or_default();
    let _watch = Watch::start(&place.settings, &["--log", log]);
    wait_for("the guard starts", || read().contains("watches as process"));
    std::thread::sleep(std::time::Duration::from_secs(1));
    assert!(!read().contains("means no program"), "{}", read());
    std::fs::write(&place.settings, "end = 90%\nnever = nobody else\n").unwrap();
    wait_for("the entry is named", || {
        read().contains("never = nobody else means no program that runs now")
    });
}

#[test]
fn a_mistake_during_an_alarm_ends_nothing() {
    let _alone = alone();
    let (warn, end) = limits();
    let on = format!("warn = {warn}\nend = {end}\nleast = 1000\n");
    let place = place(&on);
    let log = place.log.to_str().unwrap();
    let read = || std::fs::read_to_string(&place.log).unwrap_or_default();
    let _watch = Watch::start(&place.settings, &["--log", log]);
    wait_for("the guard starts", || read().contains("watches as process"));
    let mut culprit = runaway("typo", "", "5500 1500");
    wait_for("the warning", || read().contains("files are open ("));
    std::fs::write(&place.settings, format!("{on}Never = typo\n")).unwrap();
    wait_for("the mistake is told", || {
        shown(&place.settings).contains("Settings are wrong / Nothing is ended.")
    });
    std::thread::sleep(std::time::Duration::from_secs(4));
    assert!(!culprit.is_gone());
    assert!(!read().contains("asked to end"), "{}", read());
}

#[test]
fn a_log_that_is_removed_comes_back_during_an_alarm() {
    let _alone = alone();
    let (warn, _) = limits();
    let place = place(&format!("warn = {warn}\n"));
    let log = place.log.to_str().unwrap();
    let read = || std::fs::read_to_string(&place.log).unwrap_or_default();
    let _watch = Watch::start(&place.settings, &["--log", log]);
    wait_for("the guard starts", || read().contains("watches as process"));
    let _holder = runaway("logs", "", "3500");
    wait_for("the warning", || read().contains("files are open ("));
    std::fs::remove_file(&place.log).unwrap();
    wait_for("the log is back", || place.log.exists());
}

#[test]
fn a_program_that_was_large_already_is_not_blamed() {
    let _alone = alone();
    let mut steady = runaway("steady", "", "3000");
    wait_for("3,000 files", || holds(steady.pid(), 3000));
    let open = open_now();
    let place = place("");
    let (warn, end) = ((open - 1000).to_string(), (open + 2000).to_string());
    let arguments = ["--warn", &warn, "--end", &end, "--least", "1000"];
    let mut watch = Watch::start(&place.settings, &arguments);
    watch.wait_for("files are open (");
    let culprit = runaway("greedy", "", "4000");
    watch.wait_for(&format!("asked to end: {} ", culprit.pid()));
    watch.wait_for(&format!("gone: {} ", culprit.pid()));
    std::thread::sleep(std::time::Duration::from_secs(2));
    assert!(!steady.is_gone(), "{}", watch.said);
}

#[test]
fn a_program_whose_file_is_gone_is_spared() {
    let _alone = alone();
    let (warn, end) = limits();
    let place = place("");
    let arguments = ["--warn", &warn, "--end", &end, "--least", "1000"];
    let mut watch = Watch::start(&place.settings, &arguments);
    watch.wait_for("watches as process");
    let mut updated = runaway("updated", "", "5500 1500");
    wait_for("the first files", || holds(updated.pid(), 300));
    std::fs::remove_file(updated.file()).unwrap();
    watch.wait_for("and it could not be identified");
    assert!(!updated.is_gone());
    assert!(!watch.said.contains("asked to end"), "{}", watch.said);
}

#[test]
fn a_directory_of_links_means_the_programs_behind_them() {
    let _alone = alone();
    let (warn, end) = limits();
    let place = place("");
    let bin = place.settings.with_file_name("bin");
    std::fs::create_dir(&bin).unwrap();
    let mut linked = runaway("linked", "", "5500 1500");
    std::os::unix::fs::symlink(linked.file(), bin.join("db")).unwrap();
    let bin = bin.to_str().unwrap();
    let arguments = [
        "--warn", &warn, "--end", &end, "--least", "1000", "--never", bin,
    ];
    let mut watch = Watch::start(&place.settings, &arguments);
    watch.wait_for("and it is on the list");
    assert!(!linked.is_gone());
    assert!(!watch.said.contains("asked to end"), "{}", watch.said);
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
        .env("FILEGUARD_TEST", std::process::id().to_string())
        .output()
        .unwrap();
    assert!(text(&output.stdout).contains("watches as process"));
    assert_eq!(text(&output.stderr), "");
}

/// A test that is ended by force cannot stop what it started.
#[test]
fn a_guard_for_a_test_stops_when_the_test_is_gone() {
    let place = place("");
    let settings = place.settings.to_str().unwrap();
    let mut test = std::process::Command::new("/bin/sleep")
        .arg("60")
        .spawn()
        .unwrap();
    let mut guard = program_at(place.settings.parent().unwrap())
        .args(["watch", "--notify", "off", "--settings", settings])
        .env("FILEGUARD_TEST", test.id().to_string())
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    std::thread::sleep(std::time::Duration::from_secs(1));
    assert_eq!(guard.try_wait().unwrap(), None);
    test.kill().unwrap();
    test.wait().unwrap();
    wait_for("the guard stops", || guard.try_wait().unwrap().is_some());
}

#[test]
fn tests_that_end_programs_run_in_a_virtual_mac_only() {
    assert!(may_end(true, None).is_ok() && may_end(false, Some("1")).is_ok());
    let refused = may_end(false, None).unwrap_err();
    assert!(refused.contains("FILEGUARD_TESTS_MAY_END=1"), "{refused}");
    assert!(may_end(false, Some("0")).is_err());
    for (settings, arguments, on) in [
        ("", &[][..], false),
        ("warn = 9\nend = off\n", &["--warn", "9"], false),
        ("end = 90%", &[], true),
        (" end=auto", &[], true),
        ("", &["--end", "9"], true),
        ("", &["--end=9"], true),
    ] {
        assert_eq!(turns_ending_on(settings, arguments), on, "{settings}");
    }
}

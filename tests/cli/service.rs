//! The service against a stand-in for launchctl. The real one is used by `live/service.sh`.

use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

use fileguard::service::{Place, Problem};

use crate::common::{PROGRAM, wait_for};

const LAUNCHCTL: &str = r#"#!/bin/sh
here=$(dirname "$0")
case "$1" in
  enable) ;;
  bootstrap)
    test ! -f "$here/broken" || { echo 'Bootstrap failed: 5: Input/output error' >&2; exit 5; }
    count=$(plutil -extract ProgramArguments raw "$3")
    set -- "$3"
    index=0
    while [ "$index" -lt "$count" ]; do
      set -- "$@" "$(plutil -extract "ProgramArguments.$index" raw "$1")"
      index=$((index + 1))
    done
    shift
    env -u XDG_CONFIG_HOME -u XDG_STATE_HOME HOME="$here" FILEGUARD_TEST="$PPID" "$@" > /dev/null 2>&1 &
    echo $! > "$here/pid"
    ;;
  print) kill -0 "$(cat "$here/pid")" 2> /dev/null ;;
  bootout) kill "$(cat "$here/pid")" ;;
esac
"#;

struct Home {
    directory: tempfile::TempDir,
    place: Place,
}

impl Home {
    fn new(copy: bool) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let launchctl = root.join("launchctl");
        std::fs::write(&launchctl, LAUNCHCTL).unwrap();
        std::fs::set_permissions(&launchctl, std::fs::Permissions::from_mode(0o755)).unwrap();
        let place = Place {
            user: std::fs::metadata(root).unwrap().uid(),
            launchctl,
            agent: root.join("agents/agent.plist"),
            settings: root.join("own/settings"),
            log: root.join("logs/guard.log"),
            application: root.join("own/fileguard.app"),
            copy: copy.then(|| root.join("own/fileguard")),
        };
        std::fs::create_dir(root.join("own")).unwrap();
        std::fs::write(&place.settings, "notify = off\n").unwrap();
        Self { directory, place }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.directory.path().join(name)
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        _ = self.place.turn_off();
    }
}

#[test]
fn turns_on_and_off_and_keeps_settings_and_log() {
    let home = Home::new(false);
    assert_eq!(home.place.running().unwrap(), None);
    let first = home.place.turn_on(Path::new(PROGRAM)).unwrap();
    assert_eq!(home.place.running().unwrap(), Some(first));
    let second = home.place.turn_on(Path::new(PROGRAM)).unwrap();
    assert_ne!(first, second);
    assert_eq!(home.place.running().unwrap(), Some(second));
    let settings = std::fs::read_to_string(&home.place.settings).unwrap();
    assert_eq!(settings, "notify = off\n");

    assert!(home.place.turn_off().unwrap());
    wait_for("the guard is gone", || {
        home.place.running().unwrap().is_none()
    });
    assert!(!home.place.agent.exists());
    assert!(home.place.settings.exists() && home.place.log.exists());
    assert!(!home.place.turn_off().unwrap());
}

#[test]
fn a_guard_that_replaces_itself_is_not_off() {
    let home = Home::new(false);
    std::fs::create_dir(home.path("agents")).unwrap();
    std::fs::write(&home.place.agent, "").unwrap();
    assert_eq!(home.place.running().unwrap(), None);
    let place = home.place.clone();
    let starter = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(200));
        let log = place.log.to_str().unwrap();
        crate::common::Watch::start(&place.settings, &["--log", log])
    });
    let found = home.place.running_now().unwrap();
    let watch = starter.join().unwrap();
    assert_eq!(found, Some(watch.process.pid().cast_signed()));
}

#[test]
fn an_administrator_runs_a_copy_that_nobody_else_can_change() {
    let home = Home::new(true);
    home.place.turn_on(Path::new(PROGRAM)).unwrap();
    let copy = home.path("own/fileguard");
    assert_eq!(std::fs::metadata(&copy).unwrap().mode() & 0o777, 0o755);
    let agent = std::fs::read_to_string(&home.place.agent).unwrap();
    assert!(agent.contains(copy.to_str().unwrap()) && !agent.contains(PROGRAM));

    let open = std::fs::Permissions::from_mode(0o777);
    std::fs::set_permissions(home.path("own"), open).unwrap();
    let refused = home.place.turn_on(Path::new(PROGRAM));
    assert!(matches!(refused, Err(Problem::Foreign(_))));
    std::fs::set_permissions(home.path("own"), std::fs::Permissions::from_mode(0o755)).unwrap();
    let missing = home.place.turn_on(Path::new("/nowhere"));
    assert!(
        missing
            .unwrap_err()
            .to_string()
            .starts_with("cannot read /nowhere")
    );
}

#[test]
fn says_why_it_did_not_start() {
    let home = Home::new(false);
    std::fs::write(home.path("broken"), "").unwrap();
    let problem = home.place.turn_on(Path::new(PROGRAM)).unwrap_err();
    assert_eq!(
        problem.to_string(),
        "launchctl bootstrap failed: Bootstrap failed: 5: Input/output error"
    );
    std::fs::remove_file(home.path("broken")).unwrap();
    let blocked = Place {
        agent: home.path("launchctl/agent.plist"),
        ..home.place.clone()
    };
    let problem = blocked.turn_on(Path::new(PROGRAM)).unwrap_err();
    assert!(problem.to_string().starts_with("cannot make "), "{problem}");
}

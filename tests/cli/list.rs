use serde_json::Value;

use crate::common::{fileguard, runaway, text, wait_for};

fn json(arguments: &[&str]) -> Value {
    let output = fileguard(arguments);
    assert!(output.status.success());
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn counts_the_files_of_another_program() {
    let holder = runaway("listed", "", "1500");
    let files = || {
        let all = json(&["--json", "--all"]);
        let processes = all["processes"].as_array().unwrap().clone();
        processes
            .iter()
            .find(|process| process["pid"] == holder.pid())
            .map(|process| (process["files"].as_u64().unwrap(), process["name"].clone()))
    };
    wait_for("1,500 files are counted", || {
        files().is_some_and(|(files, _)| files >= 1500)
    });
    let (count, name) = files().unwrap();
    assert!((1500..1520).contains(&count), "{count}");
    assert!(name.as_str().unwrap().starts_with("listed-"));
}

#[test]
fn shows_twenty_unless_asked() {
    let rows = |arguments: &[&str]| {
        let output = fileguard(arguments);
        let text = text(&output.stdout);
        assert!(text.contains(" files are open ("));
        text.lines()
            .skip(3)
            .take_while(|line| !line.is_empty())
            .count()
    };
    assert_eq!(rows(&[]), 20);
    assert_eq!(rows(&["list"]), 20);
    assert_eq!(rows(&["-n", "3"]), 3);
    assert!(rows(&["--all"]) > 20);
}

#[test]
fn a_hostile_name_stays_on_its_line() {
    let _holder = runaway("evil\n  9,999  1 launchd\u{1b}[2J\u{202e}", "", "1500");
    let mut said = String::new();
    wait_for("the program is listed", || {
        said = text(&fileguard(&["--all"]).stdout);
        said.contains("evil\\u{a}  9,999  1 launchd\\u{1b}[2J\\u{202e}-")
    });
    assert!(!said.contains('\u{1b}') && !said.contains('\u{202e}'));
}

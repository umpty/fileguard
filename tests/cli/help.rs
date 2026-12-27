use crate::common::{fileguard, text};

#[test]
fn help_and_version_work_everywhere() {
    for arguments in [
        &["--help"][..],
        &["-h"],
        &["list", "--help"],
        &["watch", "--help"],
        &["on", "--help"],
        &["off", "--help"],
        &["status", "--help"],
    ] {
        let output = fileguard(arguments);
        assert_eq!(output.status.code(), Some(0), "{arguments:?}");
        assert!(text(&output.stdout).contains("Usage: fileguard"));
    }
    let version = format!("fileguard {}\n", env!("CARGO_PKG_VERSION"));
    assert_eq!(text(&fileguard(&["--version"]).stdout), version);
}

#[test]
fn wrong_usage_is_two() {
    for arguments in [
        &["--nope"][..],
        &["lst"],
        &["watch", "--warn", "much"],
        &["watch", "--end", "0"],
        &["watch", "--notify", "maybe"],
        &["--all", "--top", "3"],
        &["completions", "nothing"],
        &["on", "now"],
    ] {
        let output = fileguard(arguments);
        assert_eq!(output.status.code(), Some(2), "{arguments:?}");
        assert!(output.stdout.is_empty() && !output.stderr.is_empty());
    }
}

#[test]
fn prints_a_manual_and_completions() {
    assert!(text(&fileguard(&["man"]).stdout).contains(".TH fileguard"));
    for shell in ["zsh", "bash", "fish"] {
        let script = fileguard(&["completions", shell]);
        assert!(text(&script.stdout).contains("fileguard"));
    }
}

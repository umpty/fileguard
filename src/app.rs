//! The small application that gives notifications the name and the mark of fileguard. It holds a
//! copy of this program and is made on the Mac itself, so it needs no certificate.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The name of the service and of the application.
pub const IDENTIFIER: &str = "io.github.umpty.fileguard";

/// Goes up when the application has to be made again. It is not the version of the program,
/// because a new application can make macOS ask for permission again.
const EDITION: u32 = 1;

const MARK: &[u8] = include_bytes!("../assets/fileguard.icns");
const REGISTER: &str = "/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister";

/// The program inside the application.
pub fn program(application: &Path) -> PathBuf {
    application.join("Contents/MacOS/fileguard")
}

fn description() -> String {
    let text = [
        ("CFBundleIdentifier", IDENTIFIER),
        ("CFBundleName", "fileguard"),
        ("CFBundleDisplayName", "fileguard"),
        ("CFBundleExecutable", "fileguard"),
        ("CFBundleIconFile", "fileguard"),
        ("CFBundlePackageType", "APPL"),
        ("CFBundleInfoDictionaryVersion", "6.0"),
        ("CFBundleVersion", &EDITION.to_string()),
        ("CFBundleShortVersionString", &EDITION.to_string()),
        ("LSMinimumSystemVersion", "11.0"),
    ]
    .iter()
    .fold(String::new(), |text, (key, value)| {
        text + &format!("\t<key>{key}</key>\n\t<string>{value}</string>\n")
    });
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>
<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">
<plist version=\"1.0\">
<dict>
{text}\t<key>LSUIElement</key>
\t<true/>
</dict>
</plist>
"
    )
}

/// Whether the application is there and of this edition.
pub fn is_ready(application: &Path) -> bool {
    program(application).exists()
        && fs::read_to_string(application.join("Contents/Info.plist"))
            .is_ok_and(|text| text == description())
}

/// Makes the application, unless it is there already. The mark is part of it, and the signature is
/// one without a name, which every Mac can make.
pub fn make(application: &Path, from: &Path) -> io::Result<()> {
    if is_ready(application) {
        return Ok(());
    }
    let new = application.with_extension(format!("{}.app", std::process::id()));
    let made = build(&new, from).and_then(|()| {
        if application.exists() {
            fs::remove_dir_all(application)?;
        }
        fs::rename(&new, application)
    });
    if made.is_err() {
        _ = fs::remove_dir_all(&new);
    }
    made?;
    run(Command::new(REGISTER).arg("-f").arg(application))
}

/// Removes the application, when it is there.
pub fn remove(application: &Path) -> io::Result<()> {
    if !application.exists() {
        return Ok(());
    }
    // macOS forgets an application that is gone by itself, only later.
    _ = run(Command::new(REGISTER).arg("-u").arg(application));
    fs::remove_dir_all(application)
}

fn build(new: &Path, from: &Path) -> io::Result<()> {
    let contents = new.join("Contents");
    fs::create_dir_all(contents.join("MacOS"))?;
    fs::create_dir_all(contents.join("Resources"))?;
    fs::write(contents.join("Info.plist"), description())?;
    fs::write(contents.join("Resources/fileguard.icns"), MARK)?;
    fs::copy(from, program(new))?;
    run(Command::new("/usr/bin/codesign")
        .args(["--force", "--sign", "-", "--identifier", IDENTIFIER])
        .arg(new))
}

fn run(command: &mut Command) -> io::Result<()> {
    let output = command.output()?;
    if output.status.success() {
        return Ok(());
    }
    Err(io::Error::other(format!(
        "{} failed: {}",
        command.get_program().to_string_lossy(),
        crate::text::clean(String::from_utf8_lossy(&output.stderr).trim())
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn is_made_once_and_signed() {
        let directory = tempfile::tempdir().unwrap();
        let application = directory.path().join("fileguard.app");
        let from = std::env::current_exe().unwrap();
        build(&application, &from).unwrap();
        assert!(is_ready(&application));
        let check = Command::new("/usr/bin/codesign")
            .args(["--verify", "--strict"])
            .arg(&application)
            .status();
        assert!(check.unwrap().success());
        make(&application, Path::new("/nowhere")).unwrap();

        let list = application.join("Contents/Info.plist");
        let valid = Command::new("/usr/bin/plutil").arg(&list).output().unwrap();
        assert!(valid.status.success());
        fs::write(&list, "older").unwrap();
        assert!(!is_ready(&application));
        assert!(make(&application, Path::new("/nowhere")).is_err());
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 1);
        remove(&application).unwrap();
        remove(&application).unwrap();
        assert!(!application.exists());
    }
}

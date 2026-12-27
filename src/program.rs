//! What a process is called, and what it is a part of.

use std::path::{Component, Path};

use crate::system::{Process, System};
use crate::text::clean;

const VIRTUAL_MACHINE: &str = "com.apple.Virtualization.VirtualMachine";

/// Whether this is the process in which macOS runs a virtual machine for another program.
pub fn is_virtual_machine(path: Option<&Path>) -> bool {
    path.is_some_and(|path| {
        path.starts_with("/System") && path.file_name().is_some_and(|name| name == VIRTUAL_MACHINE)
    })
}

/// Directories that say nothing about the program in them.
const GENERAL: [&str; 9] = [
    "app", "bin", "current", "dist", "libexec", "release", "releases", "version", "versions",
];

/// The name of the program. Usually that of its file, and for a file that is named after its
/// version, such as `tool/versions/2.1.3`, that of the directory above it.
pub fn name(command: &str, path: Option<&Path>) -> String {
    let Some(path) = path else {
        return command.into();
    };
    let mut parts = path.iter().rev().map(|part| part.to_string_lossy());
    let Some(file) = parts.next().filter(|file| file != "/") else {
        return command.into();
    };
    if !is_version(&file) {
        return file.into();
    }
    parts
        .find(|part| !is_version(part) && !GENERAL.contains(&&**part) && part != "/")
        .unwrap_or(file)
        .into()
}

fn is_version(name: &str) -> bool {
    let numbers = name.strip_prefix('v').unwrap_or(name);
    numbers.starts_with(|first: char| first.is_ascii_digit())
        && numbers
            .bytes()
            .all(|byte| byte.is_ascii_digit() || b".-_+".contains(&byte))
}

/// The application that a process works for, such as Docker. The owner of a virtual machine can be
/// an ordinary program too, which goes by its file name.
pub fn application(system: &mut impl System, process: &Process) -> Option<String> {
    let responsible = system.responsible(process.pid);
    let path = system.path(responsible)?;
    let bundle = path.components().find_map(|part| match part {
        Component::Normal(part) => Path::new(part)
            .file_stem()
            .filter(|_| Path::new(part).extension().is_some_and(|end| end == "app"))
            .map(|name| name.to_string_lossy().into_owned()),
        _ => None,
    });
    bundle.or_else(|| {
        let machine = is_virtual_machine(system.path(process.pid).as_deref());
        (machine && responsible != process.pid).then(|| name("", Some(&path)))
    })
}

/// How a process is called in what people read: `node (Editor)`, or for a virtual machine
/// `virtual machine of Docker`. It holds nothing that can act on a terminal.
pub fn label(system: &mut impl System, process: &Process) -> String {
    let path = system.path(process.pid);
    let name = name(&process.command, path.as_deref());
    let application = application(system, process);
    let text = match application {
        Some(application) if is_virtual_machine(path.as_deref()) => {
            format!("virtual machine of {application}")
        }
        Some(application) if !name.to_lowercase().contains(&application.to_lowercase()) => {
            format!("{name} ({application})")
        }
        _ => name,
    };
    clean(&text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::{Fake, process};

    const MACHINE: &str = "/System/Library/Frameworks/Virtualization.framework/Versions/A/XPCServices/com.apple.Virtualization.VirtualMachine.xpc/Contents/MacOS/com.apple.Virtualization.VirtualMachine";

    #[test]
    fn a_version_is_not_a_name() {
        for (path, shown) in [
            ("/opt/share/tool/versions/2.1.3", "tool"),
            ("/opt/tool/v20/bin/18", "tool"),
            ("/opt/tool/7", "tool"),
            ("/1/2", "2"),
            ("/opt/bin/7zz", "7zz"),
            ("/opt/tool/versions/2.1.3/bin/other", "other"),
            ("/", "command"),
        ] {
            assert_eq!(name("command", Some(Path::new(path))), shown, "{path}");
        }
        assert_eq!(name("command", None), "command");
    }

    #[test]
    fn a_helper_is_named_with_its_application() {
        for (path, responsible, shown) in [
            (
                MACHINE,
                "/Applications/Docker.app/Contents/MacOS/com.docker.backend",
                "virtual machine of Docker",
            ),
            (
                MACHINE,
                "/opt/homebrew/bin/limactl",
                "virtual machine of limactl",
            ),
            (
                "/opt/homebrew/bin/node",
                "/Applications/Editor.app/Contents/MacOS/Editor",
                "node (Editor)",
            ),
            (
                "/Applications/A.app/Contents/Frameworks/A Helper.app/Contents/MacOS/A Helper",
                "/Applications/A.app/Contents/MacOS/A",
                "A Helper",
            ),
            ("/opt/homebrew/bin/node", "/opt/homebrew/bin/other", "node"),
            ("/bin/x", "/Applications/Evil\n.app/y", "x (Evil\\u{a})"),
        ] {
            let mut system = Fake::default();
            system.paths.insert(10, path.into());
            system.paths.insert(20, responsible.into());
            system.responsible.insert(10, 20);
            assert_eq!(label(&mut system, &process(10, 1)), shown);
        }
        let mut system = Fake::default();
        assert_eq!(label(&mut system, &process(10, 1)), "program10");
        system.gone.insert(10);
        assert_eq!(label(&mut system, &process(10, 1)), "program10");
        system.gone.clear();
        system
            .paths
            .insert(10, "/Applications/Viewer.app/Contents/MacOS/plugin".into());
        assert_eq!(label(&mut system, &process(10, 1)), "plugin (Viewer)");
    }
}

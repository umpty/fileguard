//! Which program took the files, and which ones are never ended.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::path::{Component, Path};

use crate::program::{application, is_virtual_machine, name};
use crate::system::{Process, System, Target};

const FIRST_USER: u32 = 500;

/// Why a process is never ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    Guard,
    System,
    Listed,
    Unseen,
}

impl fmt::Display for Reason {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str(match self {
            Self::Guard => "fileguard runs in it",
            Self::System => "it belongs to the system",
            Self::Listed => "it is on the list of programs that are never ended",
            Self::Unseen => "it could not be identified",
        })
    }
}

/// How many files each process had at a time when all was calm.
#[derive(Clone, Debug, Default)]
pub struct Calm {
    files: HashMap<Target, u64>,
    unseen: u64,
    /// The time of day it was, for people.
    pub clock: String,
}

impl Calm {
    pub fn of(processes: &[Process], open: u64, clock: &str) -> Self {
        Self {
            clock: clock.into(),
            unseen: unseen(processes, open),
            files: processes
                .iter()
                .filter_map(|process| Some((process.target()?, process.files?)))
                .collect(),
        }
    }

    /// What the processes that this user may not see took since then.
    pub fn unseen_gain(&self, processes: &[Process], open: u64) -> u64 {
        unseen(processes, open).saturating_sub(self.unseen)
    }

    /// What a process took since then. A program that is new took all it has.
    pub fn gain(&self, process: &Process) -> u64 {
        let before = process
            .target()
            .and_then(|target| self.files.get(&target))
            .copied()
            .unwrap_or(0);
        process.files.unwrap_or(0).saturating_sub(before)
    }
}

/// The files that belong to no process this user may see. At least, because a file that two
/// processes share is counted for both.
pub fn unseen(processes: &[Process], open: u64) -> u64 {
    let seen = processes.iter().filter_map(|process| process.files).sum();
    open.saturating_sub(seen)
}

/// The guard itself and every process above it, such as the shell and the terminal it runs in.
pub fn line_of(pid: i32, processes: &[Process]) -> HashSet<i32> {
    let parents: HashMap<i32, i32> = processes
        .iter()
        .map(|process| (process.pid, process.parent))
        .collect();
    let mut line = HashSet::from([pid]);
    let mut current = pid;
    while let Some(parent) = parents.get(&current) {
        if !line.insert(*parent) {
            break;
        }
        current = *parent;
    }
    line
}

/// Whether a program is meant by an entry of the list: a path, a directory above it, the name of
/// the program or that of its application. Upper and lower case are the same.
pub fn is_meant(entry: &str, command: &str, path: Option<&Path>) -> bool {
    let entry = entry.trim_end_matches('/').to_lowercase();
    if entry.contains('/') {
        return path.is_some_and(|path| {
            let path = path.to_string_lossy().to_lowercase();
            Path::new(&path).starts_with(&entry)
        });
    }
    let entry = entry.strip_suffix(".app").unwrap_or(&entry);
    command.to_lowercase() == entry
        || name(command, path).to_lowercase() == entry
        || path.is_some_and(|path| {
            path.file_name()
                .is_some_and(|name| name.to_string_lossy().to_lowercase() == entry)
                || path.components().any(|part| {
                    matches!(part, Component::Normal(name)
                        if name.to_string_lossy().to_lowercase().strip_suffix(".app") == Some(entry))
                })
        })
}

fn is_system(process: &Process, path: Option<&Path>) -> bool {
    process.pid <= 1
        || process
            .users
            .iter()
            .any(|user| *user < FIRST_USER || i32::try_from(*user).is_err())
        || path.is_some_and(|path| {
            (path.starts_with("/System") || path.starts_with("/usr/libexec"))
                && !is_virtual_machine(Some(path))
        })
}

/// Whether one of the entries means this process. The virtual machine of an application is meant
/// by the name of that application, because nobody knows it by another name.
pub fn is_listed(
    never: &[String],
    process: &Process,
    path: Option<&Path>,
    system: &mut impl System,
) -> bool {
    let owner = if !never.is_empty() && is_virtual_machine(path) {
        application(system, process)
    } else {
        None
    };
    never.iter().any(|entry| {
        is_meant(entry, &process.command, path)
            || owner
                .as_deref()
                .is_some_and(|owner| is_meant(entry, owner, None))
    })
}

/// Tells why a process may not be ended, or nothing when it may.
pub(crate) fn protection(
    process: &Process,
    line: &HashSet<i32>,
    never: &[String],
    system: &mut impl System,
) -> Option<Reason> {
    if line.contains(&process.pid) {
        return Some(Reason::Guard);
    }
    let path = system.path(process.pid);
    if is_system(process, path.as_deref()) {
        Some(Reason::System)
    } else if is_listed(never, process, path.as_deref(), system) {
        Some(Reason::Listed)
    } else if process.target().is_none() || process.files.is_none() {
        Some(Reason::Unseen)
    } else {
        None
    }
}

/// Picks what to end next: the process that took the most files, when it took at least `least`.
/// Otherwise the group of processes, such as all of one command in a terminal, that did so
/// together. What is in `done` counts for its group and is not picked again.
pub(crate) fn choose<'a>(
    processes: &'a [Process],
    calm: &Calm,
    least: u64,
    done: &HashSet<Target>,
    may_end: &mut impl FnMut(&Process) -> bool,
) -> Vec<&'a Process> {
    let is_done = |process: &Process| {
        process
            .target()
            .is_some_and(|target| done.contains(&target))
    };
    let mut ranked: Vec<(u64, &Process)> = processes
        .iter()
        .filter(|process| !process.exiting && process.files.is_some())
        .map(|process| (calm.gain(process), process))
        .collect();
    ranked.sort_by_key(|(gain, process)| (std::cmp::Reverse(*gain), process.pid));
    for (gain, process) in &ranked {
        if *gain < least {
            break;
        }
        if !is_done(process) && may_end(process) {
            return vec![process];
        }
    }

    let mut groups: HashMap<i32, u64> = HashMap::new();
    for (gain, process) in &ranked {
        *groups.entry(process.group).or_default() += gain;
    }
    let mut groups: Vec<(u64, i32)> = groups
        .into_iter()
        .filter(|(group, gain)| *group > 1 && *gain >= least)
        .map(|(group, gain)| (gain, group))
        .collect();
    groups.sort_unstable_by(|one, other| other.cmp(one));
    for (_, group) in groups {
        let members: Vec<(u64, &Process)> = ranked
            .iter()
            .filter(|(_, process)| process.group == group && may_end(process))
            .copied()
            .collect();
        let gain: u64 = members.iter().map(|(gain, _)| gain).sum();
        let fresh: Vec<&Process> = members
            .into_iter()
            .map(|(_, process)| process)
            .filter(|process| !is_done(process))
            .collect();
        if gain >= least && !fresh.is_empty() {
            return fresh;
        }
    }
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::{Fake, process};

    fn pids(chosen: &[&Process]) -> Vec<i32> {
        chosen.iter().map(|process| process.pid).collect()
    }

    fn pick(processes: &[Process], calm: &Calm, least: u64, done: &[Target]) -> Vec<i32> {
        let done = done.iter().copied().collect();
        pids(&choose(processes, calm, least, &done, &mut |_| true))
    }

    #[test]
    fn the_one_that_grew_is_chosen_and_not_the_largest() {
        let calm = Calm::of(&[process(10, 60_000), process(11, 10)], 0, "14:02");
        let now = [process(10, 61_000), process(11, 40_000), process(12, 9000)];
        assert_eq!(pick(&now, &calm, 5000, &[]), [11]);
        assert_eq!(pick(&now, &calm, 5000, &[now[1].target().unwrap()]), [12]);
        assert_eq!(pick(&now, &calm, 60_000, &[]), [0; 0]);
        assert_eq!(pick(&now, &Calm::default(), 5000, &[]), [10]);
    }

    #[test]
    fn a_new_program_with_an_old_id_took_all_it_has() {
        let calm = Calm::of(&[process(10, 60_000)], 0, "14:02");
        let mut other = process(10, 50_000);
        other.version = Some(99);
        assert_eq!(calm.gain(&other), 50_000);
        assert_eq!(calm.gain(&process(10, 50_000)), 0);
    }

    #[test]
    fn many_small_ones_of_one_group_are_ended_together() {
        let mut now: Vec<Process> = (20..40).map(|pid| process(pid, 900)).collect();
        for (index, process) in now.iter_mut().enumerate() {
            process.group = if index < 15 { 20 } else { 35 };
        }
        assert_eq!(
            pick(&now, &Calm::default(), 10_000, &[]),
            (20..35).collect::<Vec<_>>()
        );
        let done: Vec<Target> = now[..14].iter().filter_map(Process::target).collect();
        assert_eq!(pick(&now, &Calm::default(), 10_000, &done), [34]);
        assert_eq!(pick(&now, &Calm::default(), 14_000, &[]), [0; 0]);
        let mut kernel = now.clone();
        for process in &mut kernel {
            process.group = 1;
        }
        assert_eq!(pick(&kernel, &Calm::default(), 10_000, &[]), [0; 0]);
        let chosen = choose(
            &now,
            &Calm::default(),
            10_000,
            &HashSet::new(),
            &mut |process| process.pid > 24,
        );
        assert!(chosen.is_empty(), "the protected ones do not count");
    }

    #[test]
    fn the_guard_and_all_above_it_are_kept() {
        let mut all = [
            process(50, 1),
            process(40, 1),
            process(30, 1),
            process(60, 1),
        ];
        all[0].parent = 40;
        all[1].parent = 30;
        all[2].parent = 1;
        assert_eq!(line_of(50, &all), HashSet::from([50, 40, 30, 1]));
        all[2].parent = 50;
        assert_eq!(line_of(50, &all), HashSet::from([50, 40, 30]));
    }

    #[test]
    fn what_belongs_to_the_system_is_never_ended() {
        let line = HashSet::from([7]);
        let mut system = Fake::default();
        let mut why = |process: &Process, path: Option<&str>| {
            system.paths.clear();
            if let Some(path) = path {
                system.paths.insert(process.pid, path.into());
            }
            protection(process, &line, &["postgres".into()], &mut system)
        };
        let machine = "/System/Library/Frameworks/Virtualization.framework/Versions/A/XPCServices/com.apple.Virtualization.VirtualMachine.xpc/Contents/MacOS/com.apple.Virtualization.VirtualMachine";
        for (path, reason) in [
            (Some("/opt/homebrew/bin/node"), None),
            (None, None),
            (Some("/bin/zsh"), None),
            (Some(machine), None),
            (Some("/tmp/loginwindow"), None),
            (Some("/opt/pg/bin/postgres"), Some(Reason::Listed)),
            (
                Some("/System/Library/CoreServices/loginwindow.app/Contents/MacOS/loginwindow"),
                Some(Reason::System),
            ),
            (Some("/usr/libexec/secd"), Some(Reason::System)),
        ] {
            assert_eq!(why(&process(9, 1), path), reason, "{path:?}");
        }
        assert_eq!(why(&process(7, 1), None), Some(Reason::Guard));
        assert_eq!(why(&process(1, 1), None), Some(Reason::System));
        for position in 0..3 {
            for user in [0, 88, 499, u32::MAX - 1] {
                let mut other = process(9, 1);
                other.users[position] = user;
                assert_eq!(why(&other, None), Some(Reason::System));
            }
        }
        let mut unknown = process(9, 1);
        unknown.version = None;
        assert_eq!(why(&unknown, None), Some(Reason::Unseen));
    }

    #[test]
    fn a_virtual_machine_is_kept_with_its_application() {
        let mut system = Fake::default();
        let machine = "/System/Library/Frameworks/Virtualization.framework/com.apple.Virtualization.VirtualMachine";
        system.paths.insert(10, machine.into());
        system
            .paths
            .insert(20, "/Applications/Docker.app/Contents/MacOS/x".into());
        system.responsible.insert(10, 20);
        let mut why = |never: &str| {
            protection(
                &process(10, 1),
                &HashSet::new(),
                &[never.into()],
                &mut system,
            )
        };
        assert_eq!(why("Docker"), Some(Reason::Listed));
        assert_eq!(why("docker.app"), Some(Reason::Listed));
        assert_eq!(why("UTM"), None);
    }

    #[test]
    fn an_entry_means_a_program_an_application_or_a_path() {
        let app = "/Applications/Docker.app/Contents/MacOS/com.docker.backend";
        for (entry, command, path, meant) in [
            ("postgres", "postgres", None, true),
            ("Postgres", "x", Some("/opt/pg/bin/postgres"), true),
            ("post", "postgres", Some("/opt/pg/bin/postgres"), false),
            ("pg", "postgres", Some("/opt/pg/bin/postgres"), false),
            ("docker", "com.docker.back", Some(app), true),
            ("Docker.app", "com.docker.back", Some(app), true),
            ("com.docker.backend", "com.docker.back", Some(app), true),
            ("tool", "2.1.3", Some("/opt/tool/versions/2.1.3"), true),
            ("2.1.3", "2.1.3", Some("/opt/tool/versions/2.1.3"), true),
            ("versions", "2.1.3", Some("/opt/tool/versions/2.1.3"), false),
            ("/Applications/Docker.app/", "x", Some(app), true),
            ("/Applications/Dock", "x", Some(app), false),
            ("/applications", "x", Some(app), true),
            ("/Applications", "x", None, false),
        ] {
            assert_eq!(
                is_meant(entry, command, path.map(Path::new)),
                meant,
                "{entry}"
            );
        }
    }
}

//! Which program took the files, and which ones are never ended.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::path::{Path, PathBuf};

use crate::never::Never;
use crate::program::{application, is_virtual_machine};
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

/// A note of how many files each process had.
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

/// The programs behind the processes, also after an update moved or removed their files.
#[derive(Debug, Default)]
pub struct Known {
    programs: HashMap<Target, Program>,
}

#[derive(Clone, Debug, Default)]
struct Program {
    paths: Vec<PathBuf>,
    /// The applications a virtual machine worked for.
    owners: Vec<String>,
}

const MOST_PATHS: usize = 8;

impl Known {
    /// Remembers the present paths of all processes that can be ended, and forgets old ones.
    pub fn note(&mut self, processes: &[Process], system: &mut impl System) {
        let running: HashSet<Target> = processes.iter().filter_map(Process::target).collect();
        self.programs.retain(|target, _| running.contains(target));
        for process in processes.iter().filter(|process| process.files.is_some()) {
            self.of(process, system);
        }
    }

    fn of(&mut self, process: &Process, system: &mut impl System) -> Program {
        let path = system.path(process.pid);
        let owner = if is_virtual_machine(path.as_deref()) {
            application(system, process)
        } else {
            None
        };
        let mut program = process
            .target()
            .and_then(|target| self.programs.remove(&target))
            .unwrap_or_default();
        if let Some(path) = path.filter(|path| !program.paths.contains(path)) {
            program.paths.truncate(MOST_PATHS - 1);
            program.paths.push(path);
        }
        if let Some(owner) = owner.filter(|owner| !program.owners.contains(owner)) {
            program.owners.truncate(MOST_PATHS - 1);
            program.owners.push(owner);
        }
        if let Some(target) = process.target() {
            self.programs.insert(target, program.clone());
        }
        program
    }

    /// The entries of the list that mean this process.
    pub fn listed(
        &mut self,
        process: &Process,
        never: &Never,
        system: &mut impl System,
    ) -> Vec<usize> {
        let program = self.of(process, system);
        never
            .which(&process.command, &program.paths, &program.owners)
            .collect()
    }

    /// Tells why a process may not be ended, or nothing when it may. What cannot be told counts
    /// as a reason.
    pub fn protection(
        &mut self,
        process: &Process,
        line: &HashSet<i32>,
        never: &Never,
        system: &mut impl System,
    ) -> Option<Reason> {
        if line.contains(&process.pid) {
            return Some(Reason::Guard);
        }
        let program = self.of(process, system);
        let (paths, owners) = (&program.paths, &program.owners);
        if is_system(process) || paths.iter().any(|path| is_system_path(path)) {
            return Some(Reason::System);
        }
        if never.means(&process.command, paths, owners) {
            return Some(Reason::Listed);
        }
        let is_machine = paths.iter().any(|path| is_virtual_machine(Some(path)));
        let unknown = paths.is_empty() || (is_machine && owners.is_empty() && !never.is_empty());
        (unknown || process.target().is_none() || process.files.is_none()).then_some(Reason::Unseen)
    }
}

fn is_system(process: &Process) -> bool {
    process.pid <= 1
        || process
            .users
            .iter()
            .any(|user| *user < FIRST_USER || i32::try_from(*user).is_err())
}

fn is_system_path(path: &Path) -> bool {
    (path.starts_with("/System") || path.starts_with("/usr/libexec"))
        && !is_virtual_machine(Some(path))
}

/// What to look at when choosing.
pub(crate) struct Scene<'a> {
    pub(crate) processes: &'a [Process],
    /// How many files each had about an hour ago, or when the guard started.
    pub(crate) before: &'a Calm,
    pub(crate) least: u64,
    /// What was tried already.
    pub(crate) done: &'a HashSet<Target>,
    /// The table is so full that the largest is taken when nobody took enough.
    pub(crate) nearly_full: bool,
}

/// Picks one culprit: the process that took the most files, when it took at least `least`,
/// together with the ones that hold the very same files. When there is none, the members of one
/// group that took them together, such as all of one command in a terminal.
pub(crate) fn choose<'a, S: System>(
    scene: &Scene<'a>,
    system: &mut S,
    may_end: &mut impl FnMut(&Process, &mut S) -> bool,
) -> Vec<&'a Process> {
    let took = |process: &Process| scene.before.gain(process);
    let found = pick(scene, &took, system, may_end);
    if !found.is_empty() || !scene.nearly_full {
        return found;
    }
    let holds = |process: &Process| process.files.unwrap_or(0);
    pick(scene, &holds, system, may_end)
}

/// Whether one was made by the other or both by the same process. Files alone do not prove it: two
/// programs that opened the same files look alike.
fn is_related(one: &Process, other: &Process) -> bool {
    one.pid != other.pid
        && (one.group == other.group
            || one.parent == other.pid
            || other.parent == one.pid
            || (one.parent > 1 && one.parent == other.parent))
}

fn pick<'a, S: System>(
    scene: &Scene<'a>,
    count: &impl Fn(&Process) -> u64,
    system: &mut S,
    may_end: &mut impl FnMut(&Process, &mut S) -> bool,
) -> Vec<&'a Process> {
    let is_done = |process: &Process| {
        process
            .target()
            .is_none_or(|target| scene.done.contains(&target))
    };
    let mut ranked: Vec<(u64, &Process)> = scene
        .processes
        .iter()
        .filter(|process| !process.exiting && process.files.is_some())
        .map(|process| (count(process), process))
        .filter(|(taken, _)| *taken > 0)
        .collect();
    ranked.sort_by_key(|(taken, process)| (std::cmp::Reverse(*taken), process.pid));

    for (taken, process) in &ranked {
        if *taken < scene.least {
            break;
        }
        if is_done(process) || !may_end(process, system) {
            continue;
        }
        let files = process.files.unwrap_or(0).max(1);
        let own = system.own_files(process.pid);
        if own.saturating_mul(2) >= files {
            if taken.saturating_mul(own) / files >= scene.least {
                return vec![process];
            }
            continue;
        }
        let mut family = vec![*process];
        for (_, other) in &ranked {
            if is_related(process, other)
                && other.files.unwrap_or(0).saturating_mul(2) >= files
                && system.shares(process.pid, other.pid)
            {
                family.push(other);
            }
        }
        if family.len() > 1
            && family
                .iter()
                .all(|member| !is_done(member) && may_end(member, system))
        {
            return family;
        }
    }

    let mut groups: HashMap<i32, Vec<(u64, &Process)>> = HashMap::new();
    for (taken, process) in &ranked {
        if *taken < scene.least && process.group > 1 && !is_done(process) {
            groups
                .entry(process.group)
                .or_default()
                .push((*taken, process));
        }
    }
    let mut groups: Vec<(u64, Vec<&Process>)> = groups
        .into_values()
        .map(|members| {
            let members = members.into_iter();
            let mut main: Vec<(u64, &Process)> = members
                .filter(|(_, process)| may_end(process, system))
                .collect();
            let most = main.first().map_or(0, |(taken, _)| *taken);
            main.retain(|(taken, _)| taken * 2 >= most);
            let sum = main.iter().map(|(taken, _)| taken).sum();
            (sum, main.into_iter().map(|(_, process)| process).collect())
        })
        .filter(|(sum, _)| *sum >= scene.least)
        .collect();
    groups.sort_by_key(|(sum, members): &(u64, Vec<&Process>)| {
        (
            std::cmp::Reverse(*sum),
            members.first().map(|process| process.pid),
        )
    });
    groups
        .into_iter()
        .next()
        .map_or_else(Vec::new, |(_, members)| members)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::{Fake, process};

    fn chosen(processes: &[Process], before: &Calm, least: u64, system: &mut Fake) -> Vec<i32> {
        let scene = Scene {
            processes,
            before,
            least,
            done: &HashSet::new(),
            nearly_full: false,
        };
        let found = choose(&scene, system, &mut |process, _| process.pid != 99);
        found.iter().map(|process| process.pid).collect()
    }

    fn pick(processes: &[Process], before: &Calm, least: u64) -> Vec<i32> {
        chosen(processes, before, least, &mut Fake::of(processes.to_vec()))
    }

    #[test]
    fn the_one_that_grew_is_chosen_and_not_the_largest() {
        let calm = Calm::of(&[process(10, 60_000), process(11, 10)], 0, "14:02");
        let now = [process(10, 61_000), process(11, 40_000), process(12, 9000)];
        assert_eq!(pick(&now, &calm, 5000), [11]);
        assert_eq!(pick(&now, &calm, 60_000), [0; 0]);
        assert_eq!(pick(&now, &Calm::default(), 5000), [10]);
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
        let none = Calm::default();
        assert_eq!(pick(&now, &none, 10_000), (20..35).collect::<Vec<_>>());
        assert_eq!(pick(&now, &none, 14_000), [0; 0]);
        for process in &mut now {
            process.group = 1;
        }
        assert_eq!(pick(&now, &none, 10_000), [0; 0], "group 1 is no group");
    }

    #[test]
    fn a_member_that_took_little_is_spared() {
        let mut now: Vec<Process> = (20..30).map(|pid| process(pid, 900)).collect();
        now.push(process(30, 400));
        now.push(process(99, 5000));
        now.push(process(31, 60_000));
        for process in &mut now {
            process.group = 20;
        }
        assert_eq!(pick(&now, &Calm::default(), 6000), [31]);
        now.pop();
        assert_eq!(
            pick(&now, &Calm::default(), 6000),
            (20..30).collect::<Vec<_>>(),
            "not the small one, and the protected one does not count"
        );
        assert_eq!(pick(&now, &Calm::default(), 9100), [0; 0]);
    }

    #[test]
    fn a_family_is_one_culprit_and_a_member_that_is_kept_saves_it() {
        let mut now = vec![process(10, 45_000), process(11, 45_000), process(12, 8000)];
        now[1].parent = 10;
        let mut system = Fake::of(now.clone());
        system.shared.insert(10, 45_000);
        system.shared.insert(11, 45_000);
        assert_eq!(chosen(&now, &Calm::default(), 5000, &mut system), [10, 11]);
        now[1].parent = 1;
        assert_eq!(
            chosen(&now, &Calm::default(), 5000, &mut system),
            [12],
            "strangers that opened the same files are no family"
        );
        now[1] = process(99, 45_000);
        now[1].parent = 10;
        system.running.clone_from(&now);
        system.shared.insert(99, 45_000);
        assert_eq!(chosen(&now, &Calm::default(), 5000, &mut system), [12]);
        now.truncate(1);
        assert_eq!(
            chosen(&now, &Calm::default(), 5000, &mut system),
            [0; 0],
            "copies of one file do not fill the table"
        );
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

    const MACHINE: &str = "/System/Library/Frameworks/Virtualization.framework/Versions/A/XPCServices/com.apple.Virtualization.VirtualMachine.xpc/Contents/MacOS/com.apple.Virtualization.VirtualMachine";

    fn why(process: &Process, path: Option<&str>) -> Option<Reason> {
        let mut system = Fake::default();
        match path {
            Some(path) => _ = system.paths.insert(process.pid, path.into()),
            None => _ = system.gone.insert(process.pid),
        }
        let never = Never::new(&["postgres".into()], None);
        system.responsible.insert(process.pid, 20);
        system.paths.insert(20, "/Applications/Other.app/x".into());
        Known::default().protection(process, &HashSet::from([7]), &never, &mut system)
    }

    #[test]
    fn what_belongs_to_the_system_is_never_ended() {
        for (path, reason) in [
            (Some("/opt/homebrew/bin/node"), None),
            (None, Some(Reason::Unseen)),
            (Some("/bin/zsh"), None),
            (Some(MACHINE), None),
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
        let usual = Some("/opt/x");
        assert_eq!(why(&process(7, 1), usual), Some(Reason::Guard));
        assert_eq!(why(&process(1, 1), usual), Some(Reason::System));
        for position in 0..3 {
            for user in [0, 88, 499, u32::MAX - 1] {
                let mut other = process(9, 1);
                other.users[position] = user;
                assert_eq!(why(&other, usual), Some(Reason::System));
            }
        }
        let mut unknown = process(9, 1);
        unknown.version = None;
        assert_eq!(why(&unknown, usual), Some(Reason::Unseen));
    }

    #[test]
    fn a_program_is_known_after_its_file_moved_or_went() {
        let never = Never::new(&["Editor".into()], None);
        let editor = process(10, 1);
        let mut known = Known::default();
        let mut system = Fake::of(vec![editor.clone()]);
        let mut why = |system: &mut Fake, note: bool| {
            if note {
                known.note(&system.running.clone(), system);
            }
            known.protection(&editor, &HashSet::new(), &never, system)
        };
        system
            .paths
            .insert(10, "/Applications/Editor.app/Contents/MacOS/x".into());
        assert_eq!(why(&mut system, true), Some(Reason::Listed));
        system
            .paths
            .insert(10, "/private/tmp/old/Contents/MacOS/x".into());
        assert_eq!(why(&mut system, true), Some(Reason::Listed));
        system.gone.insert(10);
        assert_eq!(why(&mut system, true), Some(Reason::Listed));
        system.running.clear();
        assert_eq!(
            why(&mut system, true),
            Some(Reason::Unseen),
            "it was forgotten"
        );
    }

    #[test]
    fn a_virtual_machine_is_kept_with_its_application() {
        let why = |never: &[&str], updated: bool, noted: bool| {
            let mut system = Fake::of(vec![process(10, 1)]);
            system.paths.insert(10, MACHINE.into());
            system
                .paths
                .insert(20, "/Applications/Docker.app/Contents/MacOS/x".into());
            system.responsible.insert(10, 20);
            let mut known = Known::default();
            if noted {
                known.note(&system.running.clone(), &mut system);
            }
            if updated {
                system.gone.insert(20);
            }
            let list: Vec<String> = never.iter().map(ToString::to_string).collect();
            let list = Never::new(&list, None);
            known.protection(&process(10, 1), &HashSet::new(), &list, &mut system)
        };
        assert_eq!(why(&["Docker"], false, false), Some(Reason::Listed));
        assert_eq!(why(&["docker.app"], false, false), Some(Reason::Listed));
        assert_eq!(why(&["UTM"], false, false), None);
        assert_eq!(why(&["Docker"], true, true), Some(Reason::Listed));
        assert_eq!(why(&["Docker"], true, false), Some(Reason::Unseen));
        assert_eq!(why(&[], true, false), None);
    }
}

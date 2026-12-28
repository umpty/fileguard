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
    /// It got a signal already, or it is on its way out.
    Ending,
}

impl fmt::Display for Reason {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str(match self {
            Self::Guard => "fileguard runs in it",
            Self::System => "it belongs to the system",
            Self::Listed => "it is on the list of programs that are never ended",
            Self::Unseen => "it could not be identified",
            Self::Ending => "it does not end",
        })
    }
}

/// A note of how many files each process had.
#[derive(Clone, Debug, Default)]
pub struct Calm {
    files: HashMap<Target, u64>,
    unseen: u64,
    hidden: u64,
    /// The time of day it was, for people.
    pub clock: String,
}

impl Calm {
    pub fn of(processes: &[Process], open: u64, clock: &str, system: &mut impl System) -> Self {
        Self {
            hidden: hidden(processes, open, system),
            clock: clock.into(),
            unseen: unseen(processes, open),
            files: processes
                .iter()
                .filter_map(|process| Some((process.target()?, process.files?)))
                .collect(),
        }
    }

    /// The most that processes which cannot be seen may have taken since then.
    pub fn hidden_gain(&self, processes: &[Process], open: u64, system: &mut impl System) -> u64 {
        hidden(processes, open, system).saturating_sub(self.hidden)
    }

    /// What the processes that this user may not see took since then, at least.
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

/// A file that several processes hold is worth a look from this many files on.
const SAMPLED: u64 = 100;

fn own(process: &Process, system: &mut impl System) -> u64 {
    match process.files.unwrap_or(0) {
        files if files < SAMPLED => files,
        files => system.own_files(process.pid).min(files),
    }
}

/// The files that belong to no process this user may see. At most, because a file that two
/// processes share is counted for none of them.
fn hidden(processes: &[Process], open: u64, system: &mut impl System) -> u64 {
    let seen = processes.iter().map(|process| own(process, system)).sum();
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
    pub(crate) open: u64,
    /// How many files each had about an hour ago, or when the guard started.
    pub(crate) before: &'a Calm,
    pub(crate) least: u64,
    /// What was signalled already.
    pub(crate) done: &'a HashSet<Target>,
    /// The entry of the list whose processes took the most together.
    pub(crate) listed: Option<Unit<'a>>,
}

/// Who took the most files.
#[derive(Debug)]
pub(crate) enum Verdict<'a> {
    /// These, and they may be ended.
    End(Vec<&'a Process>),
    /// This one, and it may not be ended.
    Kept(Kept<'a>),
    /// Processes that this user may not see.
    Hidden(u64),
    /// Many small ones that have nothing to do with each other.
    Scattered(u64),
    /// Nobody took enough.
    Nobody,
}

/// What took the most and is not ended.
#[derive(Debug)]
pub(crate) struct Kept<'a> {
    pub(crate) process: &'a Process,
    pub(crate) reason: Reason,
    /// What it took, with the others of its entry on the list.
    pub(crate) taken: u64,
    pub(crate) others: usize,
}

/// Processes that took files together: one, a family with the very same files, the small ones of
/// a group, or all that one entry of the list means.
#[derive(Clone, Debug)]
pub(crate) struct Unit<'a> {
    pub(crate) taken: u64,
    members: Vec<&'a Process>,
    /// Files that belong to none of the members alone.
    shared: u64,
}

/// Adds up what the processes of each entry of the list took, and finds the entry with the most.
/// Files that they share are counted once.
pub(crate) fn listed<'a, S: System>(
    processes: &'a [Process],
    before: &Calm,
    system: &mut S,
    mut entries: impl FnMut(&Process, &mut S) -> Vec<usize>,
) -> Option<Unit<'a>> {
    let mut found: HashMap<usize, Vec<(u64, u64, &Process)>> = HashMap::new();
    for process in processes {
        let gain = before.gain(process);
        if gain == 0 {
            continue;
        }
        let entries = entries(process, system);
        if !entries.is_empty() {
            let own = own_gain(process, gain, system);
            for entry in entries {
                found.entry(entry).or_default().push((gain, own, process));
            }
        }
    }
    let units = found.into_iter().map(|(entry, mut members)| {
        members.sort_by_key(|(gain, _, process)| (std::cmp::Reverse(*gain), process.pid));
        let own: u64 = members.iter().map(|(_, own, _)| own).sum();
        let shared = members.iter().map(|(gain, own, _)| gain - own).max();
        let shared = shared.unwrap_or(0);
        let unit = Unit {
            taken: own + shared,
            members: members.into_iter().map(|(.., process)| process).collect(),
            shared,
        };
        (entry, unit)
    });
    units
        .max_by_key(|(entry, unit)| (unit.taken, std::cmp::Reverse(*entry)))
        .map(|(_, unit)| unit)
}

/// The part of what a process took that belongs to it alone.
fn own_gain(process: &Process, gain: u64, system: &mut impl System) -> u64 {
    let files = process.files.unwrap_or(0).max(1);
    gain.saturating_mul(own(process, system)) / files
}

/// Finds who took the most files, among all processes and not only those that may be ended. Only
/// that one can be the culprit: when it may not be ended, or when it is not sure who it is,
/// nobody else is.
pub(crate) fn choose<'a, S: System>(
    scene: &Scene<'a>,
    system: &mut S,
    protection: &mut impl FnMut(&Process, &mut S) -> Option<Reason>,
) -> Verdict<'a> {
    let (mut units, scattered) = units(scene, system);
    units.sort_by_key(|unit| {
        let first = unit.members.first().map(|process| process.pid);
        (std::cmp::Reverse(unit.taken), first)
    });
    let hidden = scene
        .before
        .hidden_gain(scene.processes, scene.open, system);
    let top = units.into_iter().next();
    let most = top.as_ref().map_or(0, |unit| unit.taken);
    let listed = scene.listed.clone().filter(|unit| unit.taken >= most);
    let others = listed.as_ref().map_or(0, |unit| unit.members.len() - 1);
    let top = listed.or(top).filter(|unit| unit.taken >= scene.least);
    let Some(top) = top else {
        return if hidden >= scene.least && hidden >= scattered {
            Verdict::Hidden(hidden)
        } else if scattered >= scene.least {
            Verdict::Scattered(scattered)
        } else {
            Verdict::Nobody
        };
    };
    let hidden = hidden.saturating_sub(top.shared);
    if hidden >= top.taken {
        return Verdict::Hidden(hidden);
    }
    if scattered >= top.taken {
        return Verdict::Scattered(scattered);
    }
    for member in &top.members {
        let is_ending = member.exiting
            || member
                .target()
                .is_some_and(|target| scene.done.contains(&target));
        let reason = if is_ending {
            Some(Reason::Ending)
        } else {
            protection(member, system)
        };
        if let Some(reason) = reason {
            return Verdict::Kept(Kept {
                process: member,
                reason,
                taken: top.taken,
                others,
            });
        }
    }
    Verdict::End(top.members)
}

/// All that took files, and what the small ones took that are in none of them.
fn units<'a, S: System>(scene: &Scene<'a>, system: &mut S) -> (Vec<Unit<'a>>, u64) {
    let mut ranked: Vec<(u64, u64, &Process)> = scene
        .processes
        .iter()
        .map(|process| (scene.before.gain(process), process))
        .filter(|(gain, _)| *gain > 0)
        .map(|(gain, process)| {
            let own = own_gain(process, gain, system);
            (gain, own, process)
        })
        .collect();
    ranked.sort_by_key(|(gain, _, process)| (std::cmp::Reverse(*gain), process.pid));

    let mut units: Vec<Unit> = Vec::new();
    let mut placed: HashSet<i32> = HashSet::new();
    for (gain, own, process) in &ranked {
        if *gain < scene.least || placed.contains(&process.pid) {
            continue;
        }
        let mut members = vec![*process];
        let is_shared = own.saturating_mul(2) < *gain;
        if is_shared {
            let files = process.files.unwrap_or(0);
            members.extend(ranked.iter().map(|(.., other)| *other).filter(|other| {
                !placed.contains(&other.pid)
                    && is_related(process, other)
                    && other.files.unwrap_or(0).saturating_mul(2) >= files
                    && system.shares(process.pid, other.pid)
            }));
        }
        let is_family = members.len() > 1;
        if is_family || *own >= scene.least {
            placed.extend(members.iter().map(|member| member.pid));
            units.push(Unit {
                taken: if is_family { *gain } else { *own },
                shared: if is_family { *gain } else { 0 },
                members,
            });
        }
    }

    let mut groups: HashMap<i32, Vec<(u64, &Process)>> = HashMap::new();
    let mut scattered = 0;
    for (_, own, process) in &ranked {
        if !placed.contains(&process.pid) {
            scattered += own;
            if process.group > 1 {
                groups
                    .entry(process.group)
                    .or_default()
                    .push((*own, process));
            }
        }
    }
    for mut members in groups.into_values() {
        members.sort_by_key(|(own, process)| (std::cmp::Reverse(*own), process.pid));
        let most = members.first().map_or(0, |(own, _)| *own);
        members.retain(|(own, _)| own * 2 >= most);
        let taken = members.iter().map(|(own, _)| own).sum();
        if taken >= scene.least {
            scattered -= taken;
            units.push(Unit {
                taken,
                shared: 0,
                members: members.into_iter().map(|(_, process)| process).collect(),
            });
        }
    }
    (units, scattered)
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::{Fake, process};

    /// Process 99 is on the list, and `open` files are open.
    fn judge(processes: &[Process], before: &Calm, open: u64, system: &mut Fake) -> String {
        let scene = Scene {
            processes,
            open,
            before,
            least: 5000,
            done: &HashSet::from([process(98, 1).target().unwrap()]),
            listed: listed(processes, before, system, |process, _| {
                (process.pid == 99).then_some(0).into_iter().collect()
            }),
        };
        let verdict = choose(&scene, system, &mut |process, _| {
            (process.pid == 99).then_some(Reason::Listed)
        });
        match verdict {
            Verdict::End(found) => {
                let pids: Vec<String> = found.iter().map(|one| one.pid.to_string()).collect();
                format!("end {}", pids.join(" "))
            }
            Verdict::Kept(kept) => format!("{} {:?}", kept.process.pid, kept.reason),
            Verdict::Hidden(files) => format!("hidden {files}"),
            Verdict::Scattered(files) => format!("scattered {files}"),
            Verdict::Nobody => "nobody".into(),
        }
    }

    fn pick(processes: &[Process], before: &Calm) -> String {
        let open = processes.iter().filter_map(|process| process.files).sum();
        judge(processes, before, open, &mut Fake::of(processes.to_vec()))
    }

    fn herd(pids: std::ops::Range<i32>, files: u64, group: i32) -> Vec<Process> {
        let one = |pid| Process {
            group,
            ..process(pid, files)
        };
        pids.map(one).collect()
    }

    #[test]
    fn the_one_that_grew_is_chosen_and_not_the_largest() {
        let before = [process(10, 60_000), process(11, 10)];
        let calm = Calm::of(&before, 60_010, "14:02", &mut Fake::of(before.to_vec()));
        let now = [process(10, 61_000), process(11, 40_000), process(12, 9000)];
        assert_eq!(pick(&now, &calm), "end 11");
        let now = [process(10, 64_000), process(11, 4000)];
        assert_eq!(pick(&now, &calm), "scattered 7990");
        assert_eq!(pick(&now[..1], &calm), "nobody");
        assert_eq!(pick(&before, &calm), "nobody");
    }

    #[test]
    fn nobody_else_is_ended_when_the_culprit_is_kept_or_not_sure() {
        let none = Calm::default();
        let innocent = process(11, 5900);
        for (culprit, verdict) in [
            (process(99, 30_000), "99 Listed"),
            (process(98, 30_000), "98 Ending"),
            (
                Process {
                    exiting: true,
                    ..process(10, 30_000)
                },
                "10 Ending",
            ),
            (process(10, 30_000), "end 10"),
        ] {
            assert_eq!(pick(&[innocent.clone(), culprit], &none), verdict);
        }

        let mut system = Fake::of(vec![innocent.clone()]);
        let alone = std::slice::from_ref(&innocent);
        assert_eq!(judge(alone, &none, 52_900, &mut system), "hidden 47000");
        assert_eq!(judge(alone, &none, 11_800, &mut system), "hidden 5900");
        assert_eq!(judge(alone, &none, 11_799, &mut system), "end 11");

        let mut strangers: Vec<Process> = (20..40).map(|pid| process(pid, 900)).collect();
        strangers.push(innocent);
        assert_eq!(pick(&strangers, &none), "scattered 18000");
    }

    /// Workers that inherited their files look as if they had opened many, which would leave
    /// nothing for a culprit that cannot be seen.
    #[test]
    fn shared_files_do_not_hide_a_culprit_that_cannot_be_seen() {
        let none = Calm::default();
        let mut now = herd(20..70, 900, 20);
        now.push(process(11, 5900));
        let mut system = Fake::of(now.clone());
        for worker in &now[..50] {
            system.shared.insert(worker.pid, 900);
        }
        let open = 900 + 5900 + 40_000;
        assert_eq!(judge(&now, &none, open, &mut system), "hidden 40900");
        assert_eq!(judge(&now, &none, 900 + 5900, &mut system), "end 11");
    }

    #[test]
    fn an_entry_of_the_list_counts_with_all_its_processes() {
        let calm = Calm::of(&[process(13, 9000)], 0, "14:02", &mut Fake::default());
        let mut now = herd(10..13, 6000, 10);
        now.push(process(13, 9500));
        now.push(process(20, 60_000));
        let mut system = Fake::of(now.clone());
        let mut entries = |process: &Process, _: &mut Fake| match process.pid {
            10..=12 => vec![0, 1],
            13 => vec![1],
            _ => Vec::new(),
        };
        let unit = listed(&now, &calm, &mut system, &mut entries).unwrap();
        assert_eq!((unit.taken, unit.members.len()), (18_500, 4));
        assert_eq!(unit.members[0].pid, 10);
        for worker in 10..13 {
            system.shared.insert(worker, 5000);
        }
        let unit = listed(&now, &calm, &mut system, &mut entries).unwrap();
        assert_eq!((unit.taken, unit.shared), (8500, 5000));
        assert!(listed(&now, &calm, &mut system, |_, _| Vec::new()).is_none());
    }

    #[test]
    fn a_new_program_with_an_old_id_took_all_it_has() {
        let calm = Calm::of(&[process(10, 60_000)], 0, "14:02", &mut Fake::default());
        let mut other = process(10, 50_000);
        other.version = Some(99);
        assert_eq!(calm.gain(&other), 50_000);
        assert_eq!(calm.gain(&process(10, 50_000)), 0);
    }

    #[test]
    fn many_small_ones_of_one_group_are_ended_together() {
        let none = Calm::default();
        let mut now = herd(20..35, 900, 20);
        now.extend(herd(35..40, 900, 35));
        now.push(process(11, 6000));
        let all: Vec<String> = (20..35).map(|pid: i32| pid.to_string()).collect();
        assert_eq!(pick(&now, &none), format!("end {}", all.join(" ")));
        assert_eq!(pick(&herd(20..25, 900, 20), &none), "nobody");
        assert_eq!(pick(&herd(20..40, 900, 1), &none), "scattered 18000");
    }

    #[test]
    fn a_member_that_took_little_is_spared() {
        let none = Calm::default();
        let mut now = herd(20..30, 900, 20);
        now.extend(herd(30..31, 400, 20));
        let all: Vec<String> = (20..30).map(|pid: i32| pid.to_string()).collect();
        assert_eq!(pick(&now, &none), format!("end {}", all.join(" ")));
        now.extend(herd(31..32, 60_000, 20));
        assert_eq!(pick(&now, &none), "end 31");
        now.pop();
        now.extend(herd(99..100, 700, 20));
        assert_eq!(pick(&now, &none), "99 Listed", "one of them is kept");
        now.pop();
        now.extend(herd(99..100, 300, 20));
        assert_eq!(pick(&now, &none), format!("end {}", all.join(" ")));
    }

    #[test]
    fn a_family_is_one_culprit_and_a_member_that_is_kept_saves_it() {
        let none = Calm::default();
        let mut now = vec![process(10, 45_000), process(11, 45_000), process(12, 8000)];
        now[1].parent = 10;
        let mut system = Fake::of(now.clone());
        system.shared.insert(10, 45_000);
        system.shared.insert(11, 45_000);
        assert_eq!(judge(&now, &none, 53_000, &mut system), "end 10 11");
        assert_eq!(judge(&now, &none, 99_000, &mut system), "hidden 46000");
        now[1].parent = 1;
        assert_eq!(
            judge(&now, &none, 53_000, &mut system),
            "hidden 45000",
            "strangers that hold the same files: it is not sure whose they are"
        );
        now[1] = Process {
            parent: 10,
            ..process(99, 45_000)
        };
        system.running.clone_from(&now);
        system.shared.insert(99, 45_000);
        assert_eq!(judge(&now, &none, 53_000, &mut system), "99 Listed");
        now.truncate(1);
        assert_eq!(
            judge(&now, &none, 1, &mut system),
            "nobody",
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

//! What to do at each look at the table. Decides and signals, and leaves writing to the caller.

use std::collections::{HashSet, VecDeque};
use std::fmt::Write as _;
use std::time::Duration;

use crate::culprit::{Calm, choose, line_of, protection, unseen};
use crate::notice::{About, Notice};
use crate::program::{is_virtual_machine, label};
use crate::settings::Settings;
use crate::system::{Process, Refusal, Signal, System, Table, Target};
use crate::text::{Number, clean, length, many, percent};

/// The fastest that files were seen to be opened, by several processes that open pipes.
const FASTEST: f64 = 2_000_000.0;
const SHORTEST_WAIT: Duration = Duration::from_millis(20);
const LONGEST_WAIT: Duration = Duration::from_millis(250);
const LONGEST_PATIENCE: Duration = Duration::from_secs(10);
const LEAST_PATIENCE: Duration = Duration::from_millis(40);
/// With less patience than this, everything that took enough is ended and not only what is needed.
const HURRY: Duration = Duration::from_secs(1);
const TIME_TO_DIE: Duration = Duration::from_secs(2);
/// What a program took is counted since the oldest of these, about an hour ago.
const CALM_EVERY: Duration = Duration::from_secs(600);
const CALM_KEPT: usize = 6;
const FIRST_REPEAT: Duration = Duration::from_secs(60);
const LAST_REPEAT: Duration = Duration::from_secs(3600);
const LOOK_AGAIN: Duration = Duration::from_secs(1);
const AN_HOUR: Duration = Duration::from_secs(3600);
const HALF_LIFE: f64 = 0.1;
const HOLDERS: usize = 5;
const NAMES: usize = 5;

/// What came out of one look.
#[derive(Debug, Default)]
pub struct Outcome {
    /// Lines for the log. What follows the first line of an entry is indented.
    pub lines: Vec<String>,
    /// A notification, to be shown when there is room for it.
    pub notice: Option<Notice>,
    pub wait: Duration,
    pub calm: bool,
    /// Whether there is room to start another program.
    pub room: bool,
}

pub struct Guard {
    settings: Settings,
    pid: i32,
    calm: VecDeque<Calm>,
    never_calm: Calm,
    calm_at: Option<Duration>,
    last: Option<(Duration, u64)>,
    speed: f64,
    alarm: Option<Alarm>,
    /// What was ended in the last hour, to tell when a program keeps coming back.
    ended: Vec<(Duration, String)>,
}

struct Alarm {
    reported: u64,
    noticed: u64,
    reported_at: Duration,
    repeat: Duration,
    above_end: bool,
    scanned_at: Duration,
    first_asked: Option<Duration>,
    below_since: Option<Duration>,
    asked: Vec<Asked>,
    /// When programs went that were ended, and how many files the system still has to close.
    closing: Vec<(Duration, u64)>,
    refused: HashSet<Target>,
    nobody: bool,
}

struct Asked {
    target: Target,
    name: String,
    /// How many of its files close with it, out of how many, when it was asked.
    own: u64,
    all: u64,
    /// What it would free when it was seen last.
    last: u64,
    forced: Option<Duration>,
}

impl Guard {
    pub fn new(settings: Settings, pid: i32) -> Self {
        Self {
            settings,
            pid,
            calm: VecDeque::new(),
            never_calm: Calm::default(),
            calm_at: None,
            last: None,
            speed: 0.0,
            alarm: None,
            ended: Vec::new(),
        }
    }

    /// Looks once. `now` is any clock that never goes back, `clock` the time of day for people.
    pub fn look(
        &mut self,
        system: &mut impl System,
        now: Duration,
        clock: &str,
    ) -> std::io::Result<Outcome> {
        let table = system.table()?;
        self.measure(now, table.open);
        let warn = self.settings.warn.of(table.limit);
        let end = self.settings.end.of(table.limit);
        let mut outcome = Outcome {
            room: table.free() >= table.limit / 10,
            ..Outcome::default()
        };

        if let Some(alarm) = &mut self.alarm {
            let gone = alarm.check(system, now, table, &mut outcome);
            if !gone.is_empty() {
                self.ended.extend(gone.into_iter().map(|name| (now, name)));
                self.ended
                    .retain(|(ended, _)| now.saturating_sub(*ended) < AN_HOUR);
                outcome.notice = Some(tell_ended(&self.ended));
            }
            if table.open < warn - warn / 10 {
                outcome
                    .lines
                    .push(format!("calm again, {} files are open", Number(table.open)));
                self.alarm = None;
            }
        }
        if self.alarm.is_none() && table.open < warn {
            if self
                .calm_at
                .is_none_or(|before| now.saturating_sub(before) >= CALM_EVERY)
            {
                self.calm.truncate(CALM_KEPT - 1);
                self.calm
                    .push_front(Calm::of(&system.processes(), table.open, clock));
                self.calm_at = Some(now);
            }
            outcome.calm = true;
            outcome.wait = pause(table, None, self.speed);
            return Ok(outcome);
        }

        let above_end = end.is_some_and(|end| table.open >= end);
        let new = self.alarm.is_none();
        let alarm = self.alarm.get_or_insert_with(|| Alarm::new(now));
        let report = new
            || (above_end && !alarm.above_end)
            || table.open >= alarm.reported + table.limit / 20
            || now.saturating_sub(alarm.reported_at) >= alarm.repeat;
        let busy = !alarm.asked.is_empty() || self.speed >= 1.0;
        let act = above_end
            && (busy || now.saturating_sub(alarm.scanned_at) >= LOOK_AGAIN || !alarm.above_end);
        if report || act {
            alarm.scanned_at = now;
            let processes = system.processes();
            if report {
                self.report(system, now, table, &processes, new, &mut outcome);
            }
            if act {
                self.act(system, now, table, &processes, &mut outcome);
            }
        }
        if let Some(alarm) = &mut self.alarm {
            alarm.above_end = above_end;
            alarm.settle(now, above_end, &mut outcome);
            outcome.wait = if above_end && !alarm.asked.is_empty() {
                SHORTEST_WAIT
            } else {
                let next = end.filter(|end| *end > table.open).unwrap_or(table.limit);
                pause(table, Some(next), self.speed)
            };
        }
        Ok(outcome)
    }

    fn measure(&mut self, now: Duration, open: u64) {
        if let Some((before, last)) = self.last {
            let passed = now.saturating_sub(before).as_secs_f64();
            if passed > 0.0 {
                #[expect(clippy::cast_precision_loss, reason = "a count of files fits easily")]
                let grown = open.saturating_sub(last) as f64 / passed;
                self.speed = grown.max(self.speed * 0.5_f64.powf(passed / HALF_LIFE));
            }
        }
        self.last = Some((now, open));
    }

    fn report(
        &mut self,
        system: &mut impl System,
        now: Duration,
        table: Table,
        processes: &[Process],
        new: bool,
        outcome: &mut Outcome,
    ) {
        let before = self.calm.back().unwrap_or(&self.never_calm);
        let Some(alarm) = &mut self.alarm else {
            return;
        };
        let ends = self.settings.end.of(table.limit).is_some();
        let grew = table.open >= alarm.reported + table.limit / 20;
        alarm.repeat = if new || grew {
            FIRST_REPEAT
        } else {
            (alarm.repeat * 2).min(LAST_REPEAT)
        };
        alarm.reported = table.open;
        alarm.reported_at = now;

        let mut first = format!(
            "{} of {} files are open ({}%)",
            Number(table.open),
            Number(table.limit),
            percent(table.open, table.limit)
        );
        if self.speed >= 100.0 {
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "the speed is positive and small"
            )]
            let speed = self.speed as u64;
            _ = write!(first, ", {} more each second", Number(speed));
        }
        outcome.lines.push(first);

        let mut holders: Vec<&Process> = processes
            .iter()
            .filter(|process| process.files.is_some())
            .collect();
        holders.sort_by_key(|process| (std::cmp::Reverse(process.files), process.pid));
        let most = holders
            .iter()
            .copied()
            .max_by_key(|process| before.gain(process));
        let taken = most.map_or(0, |most| before.gain(most));
        if let Some(most) = most {
            holders.sort_by_key(|process| process.pid != most.pid);
        }
        if new || table.open >= alarm.noticed + table.limit / 5 {
            alarm.noticed = table.open;
            let used = format!(
                "{} of {} are in use.",
                Number(table.open),
                Number(table.limit)
            );
            outcome.notice = Some(match most {
                Some(most) if taken >= before.unseen_gain(processes, table.open) => {
                    let name = label(system, most);
                    notice(
                        &format!("{} {name}", percent(table.open, table.limit) / 20),
                        format!("{name} opened {} files", Number(taken)),
                        if ends && is_virtual_machine(system.path(most.pid).as_deref()) {
                            "If that goes on it is ended, with everything that runs in it.".into()
                        } else {
                            used
                        },
                    )
                }
                _ => notice(
                    &format!("{} hidden", percent(table.open, table.limit) / 20),
                    "Too many files are open".into(),
                    format!("Not by a program of yours. {used}"),
                ),
            });
        }
        for process in holders.into_iter().take(HOLDERS) {
            outcome
                .lines
                .push(describe(system, process, processes, before));
        }
        let hidden = processes
            .iter()
            .filter(|process| process.files.is_none())
            .count();
        if hidden > 0 {
            outcome.lines.push(format!(
                "  not counted: {} of the system and of other users, with at least {} files",
                many(length(hidden), "process", "processes"),
                Number(unseen(processes, table.open))
            ));
        }
    }

    fn act(
        &mut self,
        system: &mut impl System,
        now: Duration,
        table: Table,
        processes: &[Process],
        outcome: &mut Outcome,
    ) {
        let (Some(end), Some(alarm)) = (self.settings.end.of(table.limit), &mut self.alarm) else {
            return;
        };
        let before = self.calm.back().unwrap_or(&self.never_calm);
        let patience = patience(table, self.speed);
        let force = patience < LEAST_PATIENCE
            || alarm
                .first_asked
                .is_some_and(|asked| now.saturating_sub(asked) >= patience);
        if force {
            alarm.force(system, now, outcome);
        }
        for asked in &mut alarm.asked {
            asked.last = asked.frees(processes);
        }
        let mut expected = alarm.expected(now, table, before.unseen_gain(processes, table.open));
        let line = line_of(self.pid, processes);
        let least = self.settings.least.of(table.limit);
        let goal = if force && patience < HURRY {
            self.settings.warn.of(table.limit)
        } else {
            end
        };
        while expected >= goal {
            let done: HashSet<Target> = alarm
                .asked
                .iter()
                .map(|asked| asked.target)
                .chain(alarm.refused.iter().copied())
                .collect();
            let never = &self.settings.never;
            let chosen = choose(processes, before, least, &done, &mut |process| {
                protection(process, &line, never, system).is_none()
            });
            if chosen.is_empty() {
                break;
            }
            let freed = alarm.end(system, now, &chosen, force, outcome);
            expected = expected.saturating_sub(freed);
        }
        if expected < end {
            alarm.nobody = false;
        } else if alarm.asked.is_empty() && !alarm.nobody {
            alarm.nobody = true;
            let mut text = format!(
                "nothing to end: no program that may be ended took {} files",
                Number(least)
            );
            let most = processes.iter().max_by_key(|process| before.gain(process));
            let hidden = before.unseen_gain(processes, table.open);
            if hidden >= least {
                _ = write!(
                    text,
                    ". Processes of the system or of other users took at least {}",
                    Number(hidden)
                );
            } else if let Some(most) = most
                && before.gain(most) >= least
                && let Some(reason) = protection(most, &line, &self.settings.never, system)
            {
                let name = label(system, most);
                _ = write!(text, ". {} {name} took the most, and {reason}", most.pid);
            }
            outcome.lines.push(text);
            outcome.notice = Some(notice(
                "nothing to end",
                "Too many files are open".into(),
                "There is no program that fileguard may end.".into(),
            ));
        }
    }
}

impl Asked {
    /// How many files will close with it by now.
    fn frees(&self, processes: &[Process]) -> u64 {
        let files = processes
            .iter()
            .find(|process| process.target() == Some(self.target))
            .and_then(|process| process.files)
            .unwrap_or(0);
        files.saturating_mul(self.own) / self.all.max(1)
    }
}

impl Alarm {
    fn new(now: Duration) -> Self {
        Self {
            reported: 0,
            noticed: 0,
            reported_at: now,
            repeat: FIRST_REPEAT,
            above_end: false,
            scanned_at: now,
            first_asked: None,
            below_since: None,
            asked: Vec::new(),
            closing: Vec::new(),
            refused: HashSet::new(),
            nobody: false,
        }
    }

    /// Notes which of the programs that got a signal are really gone, and returns their names.
    fn check(
        &mut self,
        system: &mut impl System,
        now: Duration,
        table: Table,
        outcome: &mut Outcome,
    ) -> Vec<String> {
        let (left, gone): (Vec<Asked>, Vec<Asked>) = std::mem::take(&mut self.asked)
            .into_iter()
            .partition(|asked| system.is_running(asked.target));
        self.asked = left;
        if gone.is_empty() {
            return Vec::new();
        }
        let mut names: Vec<String> = gone
            .iter()
            .take(NAMES)
            .map(|asked| format!("{} {}", asked.target.pid, asked.name))
            .collect();
        if gone.len() > NAMES {
            names.push(format!("{} more", gone.len() - NAMES));
        }
        outcome.lines.push(format!(
            "gone: {}. {} files are open",
            names.join(", "),
            Number(table.open)
        ));
        gone.into_iter()
            .map(|asked| {
                self.closing.push((now, asked.last));
                asked.name
            })
            .collect()
    }

    /// Signals what was chosen, and returns how many files will close with it.
    fn end(
        &mut self,
        system: &mut impl System,
        now: Duration,
        chosen: &[&Process],
        force: bool,
        outcome: &mut Outcome,
    ) -> u64 {
        let signal = if force { Signal::Force } else { Signal::Ask };
        let mut sent = Vec::new();
        let mut freed: u64 = 0;
        for process in chosen {
            let Some(target) = process.target() else {
                continue;
            };
            let (pid, name) = (process.pid, label(system, process));
            let (own, all) = (system.own_files(pid), process.files.unwrap_or(0));
            match system.signal(target, signal) {
                Ok(()) => {
                    self.first_asked.get_or_insert(now);
                    freed = freed.saturating_add(own);
                    sent.push(format!("{pid} {name} with {} files", Number(all)));
                    self.asked.push(Asked {
                        target,
                        name,
                        own,
                        all,
                        last: own,
                        forced: force.then_some(now),
                    });
                }
                Err(refusal) => {
                    self.refused.insert(target);
                    if let Refusal::Denied(cause) = refusal {
                        outcome
                            .lines
                            .push(format!("could not end {pid} {name}: {cause}"));
                    }
                }
            }
        }
        if !sent.is_empty() {
            let more = sent.len().saturating_sub(NAMES);
            sent.truncate(NAMES);
            let verb = if force {
                "ending by force"
            } else {
                "asked to end"
            };
            let mut text = format!("{verb}: {}", sent.join(", "));
            if more > 0 {
                _ = write!(text, " and {more} more of the same group");
            }
            outcome.lines.push(text);
        }
        freed
    }

    /// How many files stay open once everything that was signalled is gone. A process goes before
    /// its files are closed. Until then they belong to nobody that can be seen.
    fn expected(&mut self, now: Duration, table: Table, unseen_gain: u64) -> u64 {
        let recent = |since: Duration| now.saturating_sub(since) < TIME_TO_DIE;
        self.closing.retain(|(gone, _)| recent(*gone));
        let closing: u64 = self.closing.iter().map(|(_, files)| files).sum();
        self.asked
            .iter()
            .filter(|asked| asked.forced.is_none_or(recent))
            .fold(table.open, |open, asked| open.saturating_sub(asked.last))
            .saturating_sub(closing.min(unseen_gain))
    }

    fn force(&mut self, system: &mut impl System, now: Duration, outcome: &mut Outcome) {
        for asked in &mut self.asked {
            if asked.forced.is_some() {
                continue;
            }
            asked.forced = Some(now);
            let who = format!("{} {}", asked.target.pid, asked.name);
            match system.signal(asked.target, Signal::Force) {
                Ok(()) => outcome
                    .lines
                    .push(format!("ending by force: {who} did not end in time")),
                Err(Refusal::Gone) => {}
                Err(Refusal::Denied(cause)) => {
                    outcome.lines.push(format!("could not end {who}: {cause}"));
                }
            }
        }
    }

    /// Forgets what was asked once the table has been below the limit for a while.
    fn settle(&mut self, now: Duration, above_end: bool, outcome: &mut Outcome) {
        if above_end {
            self.below_since = None;
            return;
        }
        let since = *self.below_since.get_or_insert(now);
        if now.saturating_sub(since) < LONGEST_PATIENCE || self.first_asked.is_none() {
            return;
        }
        for asked in self.asked.drain(..) {
            outcome.lines.push(format!(
                "{} {} is still running, and left alone because there is room again",
                asked.target.pid, asked.name
            ));
        }
        self.first_asked = None;
        self.refused.clear();
    }
}

/// How long to wait for a program that was asked to end: half of the time that is left until the
/// table is full at the present speed.
fn patience(table: Table, speed: f64) -> Duration {
    if table.free() <= table.limit / 100 {
        return Duration::ZERO;
    }
    if speed < 1.0 {
        return LONGEST_PATIENCE;
    }
    #[expect(clippy::cast_precision_loss, reason = "a count of files fits easily")]
    let left = table.free() as f64 / speed;
    Duration::from_secs_f64((left / 2.0).min(LONGEST_PATIENCE.as_secs_f64()))
}

/// How long to sleep: never so long that the table could fill in the meantime.
fn pause(table: Table, next: Option<u64>, speed: f64) -> Duration {
    #[expect(clippy::cast_precision_loss, reason = "a count of files fits easily")]
    let (free, room) = (
        table.free() as f64,
        next.map(|next| next.saturating_sub(table.open) as f64),
    );
    let mut wait = free / FASTEST;
    if let Some(room) = room
        && speed >= 1.0
    {
        wait = wait.min(room / speed / 4.0);
    }
    Duration::from_secs_f64(wait).clamp(SHORTEST_WAIT, LONGEST_WAIT)
}

/// Tells what was ended last, how often, and how many others were.
fn tell_ended(ended: &[(Duration, String)]) -> Notice {
    let name = ended.last().map_or("", |(_, name)| name);
    let times = ended.iter().filter(|(_, other)| other == name).count();
    let others: HashSet<&String> = ended
        .iter()
        .map(|(_, other)| other)
        .filter(|other| *other != name)
        .collect();
    let mut title = format!("Ended {name}");
    if times > 1 {
        _ = write!(title, " {times} times");
    }
    if !others.is_empty() {
        let others = many(length(others.len()), "other program", "other programs");
        _ = write!(title, " and {others}");
    }
    notice(
        &format!(
            "{title} {}",
            ended.last().map_or(0, |(when, _)| when.as_nanos())
        ),
        title,
        "Too many files were open.".into(),
    )
}

fn notice(key: &str, title: String, text: String) -> Notice {
    Notice {
        about: About::Table,
        key: key.into(),
        title,
        text,
    }
}

fn describe(
    system: &mut impl System,
    process: &Process,
    processes: &[Process],
    calm: &Calm,
) -> String {
    let details = system.details(process.pid);
    let mut text = format!(
        "  {:>9}  {} {}",
        Number(process.files.unwrap_or(0)),
        process.pid,
        label(system, process)
    );
    let gain = calm.gain(process);
    if !calm.clock.is_empty() && gain > 0 {
        _ = write!(text, ", {} more than at {}", Number(gain), calm.clock);
    }
    if let Some(parent) = processes.iter().find(|other| other.pid == process.parent) {
        _ = write!(
            text,
            ", started by {} {}",
            parent.pid,
            label(system, parent)
        );
    }
    if is_virtual_machine(system.path(process.pid).as_deref()) {
        text.push_str(
            "\n             ending it stops everything that runs in it, such as containers",
        );
    }
    let kinds = [
        (details.kinds.files, "file", "files"),
        (details.kinds.sockets, "socket", "sockets"),
        (details.kinds.pipes, "pipe", "pipes"),
        (details.kinds.other, "other", "other"),
    ];
    let kinds: Vec<String> = kinds
        .into_iter()
        .filter(|(count, ..)| *count > 0)
        .map(|(count, one, more)| many(count, one, more))
        .collect();
    if !kinds.is_empty() {
        _ = write!(text, "\n             {}", kinds.join(", "));
    }
    for (label, path) in [
        ("program", system.path(process.pid)),
        ("runs in", details.directory),
        ("has open", details.example),
    ] {
        if let Some(path) = path {
            _ = write!(
                text,
                "\n             {label} {}",
                clean(&path.to_string_lossy())
            );
        }
    }
    text
}

#[cfg(test)]
mod tests;

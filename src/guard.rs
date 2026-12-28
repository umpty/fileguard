//! What to do at each look at the table. Decides and signals, and leaves writing to the caller.

use std::collections::{HashSet, VecDeque};
use std::fmt::Write as _;
use std::time::Duration;

use crate::culprit::{Calm, Kept, Known, Reason, Scene, Verdict, choose, line_of, listed, unseen};
use crate::never::Never;
use crate::notice::{About, Notice};
use crate::program::{is_virtual_machine, label};
use crate::settings::{End, Limits, Settings};
use crate::system::{Process, Refusal, Signal, System, Table, Target};
use crate::text::{Number, clean, length, many, percent};

/// The fastest that files were seen to be opened, by several processes that open pipes.
const FASTEST: f64 = 2_000_000.0;
const SHORTEST_WAIT: Duration = Duration::from_millis(20);
const LONGEST_WAIT: Duration = Duration::from_millis(250);
const LONGEST_PATIENCE: Duration = Duration::from_secs(10);
/// Free files that are enough to start the program that shows a notification.
const ROOM: u64 = 1500;
const TIME_TO_CLOSE: Duration = Duration::from_secs(10);
const TIME_TO_DIE: Duration = Duration::from_secs(2);
/// A note is taken this often, also during an alarm, and kept for about an hour.
const NOTE_EVERY: Duration = Duration::from_secs(600);
const NOTES_KEPT: usize = 6;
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
    /// How many files can still be opened.
    pub free: u64,
}

pub struct Guard {
    settings: Settings,
    never: Never,
    pid: i32,
    /// The newest note first. What a program took is counted since the oldest.
    notes: VecDeque<Calm>,
    noted_at: Option<Duration>,
    known: Known,
    last: Option<(Duration, u64)>,
    speed: f64,
    alarm: Option<Alarm>,
    /// What was ended in the last hour, to tell when a program keeps coming back.
    ended: Vec<(Duration, String)>,
}

struct Alarm {
    reported: u64,
    noticed: u64,
    /// Whether the last and loudest warning was given: nine tenths are full.
    loud: bool,
    reported_at: Duration,
    repeat: Duration,
    above_end: bool,
    scanned_at: Duration,
    scanned_open: u64,
    below_since: Option<Duration>,
    asked: Vec<Asked>,
    /// When programs went that were ended, and how many files the system still has to close.
    closing: Vec<(Duration, u64)>,
    last_gone: Option<Duration>,
    refused: HashSet<Target>,
    nobody: bool,
}

/// The present moment.
#[derive(Clone, Copy)]
struct Moment {
    now: Duration,
    table: Table,
    limits: Limits,
}

struct Asked {
    target: Target,
    name: String,
    /// How many of its files close with it, out of how many, when it was asked.
    own: u64,
    all: u64,
    /// What it would free when it was seen last.
    last: u64,
    since: Duration,
    forced: Option<Duration>,
}

impl Guard {
    pub fn new(settings: Settings, never: Never, pid: i32) -> Self {
        Self {
            settings,
            never,
            pid,
            notes: VecDeque::new(),
            noted_at: None,
            known: Known::default(),
            last: None,
            speed: 0.0,
            alarm: None,
            ended: Vec::new(),
        }
    }

    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    /// Goes on with other settings, and keeps what it knows.
    pub fn set(&mut self, settings: Settings, never: Never) {
        self.settings = settings;
        self.never = never;
        if let Some(alarm) = &mut self.alarm {
            alarm.nobody = false;
            if self.settings.end == End::Off {
                alarm.asked.clear();
            }
        }
    }

    /// Ends nothing any more, because the settings can no longer be trusted.
    pub fn stop_ending(&mut self) {
        let settings = Settings {
            end: End::Off,
            ..self.settings.clone()
        };
        let never = std::mem::take(&mut self.never);
        self.set(settings, never);
    }

    /// Follows links on the list again. Opens files.
    pub fn refresh(&mut self) {
        self.never.refresh();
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
        let limits = self.settings.limits(table.limit);
        let Limits { warn, end, .. } = limits;
        let mut outcome = Outcome {
            room: table.free() >= ROOM,
            free: table.free(),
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
        if self
            .noted_at
            .is_none_or(|before| now.saturating_sub(before) >= NOTE_EVERY)
        {
            self.note(system, now, table, clock);
        }
        if self.alarm.is_none() && table.open < warn {
            outcome.calm = true;
            outcome.wait = pause(table, None, self.speed);
            return Ok(outcome);
        }

        let above_end = end.is_some_and(|end| table.open >= end);
        let new = self.alarm.is_none();
        let alarm = self.alarm.get_or_insert_with(|| Alarm::new(now));
        let report = new
            || (!alarm.loud && table.free() <= table.limit / 10)
            || (above_end && !alarm.above_end)
            || table.open >= alarm.reported + table.limit / 20
            || now.saturating_sub(alarm.reported_at) >= alarm.repeat;
        // Looking at the table costs nothing, looking at all processes does.
        let is_growing = if alarm.nobody {
            table.open >= alarm.scanned_open + table.limit / 100
        } else {
            self.speed >= 1.0
        };
        let is_due = now.saturating_sub(alarm.scanned_at) >= LOOK_AGAIN;
        let act =
            above_end && (!alarm.asked.is_empty() || is_growing || is_due || !alarm.above_end);
        if report || act {
            alarm.scanned_at = now;
            alarm.scanned_open = table.open;
            let processes = system.processes();
            let moment = Moment { now, table, limits };
            if report {
                self.report(system, moment, &processes, new, &mut outcome);
            }
            if act {
                self.act(system, moment, &processes, &mut outcome);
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

    fn note(&mut self, system: &mut impl System, now: Duration, table: Table, clock: &str) {
        let processes = system.processes();
        self.known.note(&processes, system);
        self.notes.truncate(NOTES_KEPT - 1);
        self.notes
            .push_front(Calm::of(&processes, table.open, clock, system));
        self.noted_at = Some(now);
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
        moment: Moment,
        processes: &[Process],
        new: bool,
        outcome: &mut Outcome,
    ) {
        let Moment { now, table, limits } = moment;
        let (Some(before), Some(alarm)) = (self.notes.back(), &mut self.alarm) else {
            return;
        };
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
        let largest = holders.first().copied();
        let culprit = holders
            .iter()
            .copied()
            .max_by_key(|process| before.gain(process))
            .filter(|process| before.gain(process) >= limits.least);
        if let Some(culprit) = culprit {
            holders.sort_by_key(|process| process.pid != culprit.pid);
        }
        let is_loud = !alarm.loud && table.free() <= table.limit / 10;
        if new || is_loud || table.open >= alarm.noticed + table.limit / 5 {
            alarm.noticed = table.open;
            alarm.loud |= is_loud;
            let line = line_of(self.pid, processes);
            let is_ended = limits.end.is_some()
                && culprit.is_some_and(|culprit| {
                    self.known
                        .protection(culprit, &line, &self.never, system)
                        .is_none()
                });
            let hidden = before.hidden_gain(processes, table.open, system);
            let culprit = culprit.map(|culprit| (culprit, before.gain(culprit)));
            let culprit = culprit.filter(|(_, count)| *count >= hidden);
            let largest = largest.filter(|_| hidden < limits.least);
            let mut notice = warning(system, table, culprit, is_ended, largest);
            notice.loud = is_loud;
            outcome.notice = Some(notice);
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

    /// Deals with one culprit at a time. The next one is chosen at a later look, when the files of
    /// the last one are closed or it turned out that it cannot be ended.
    fn act(
        &mut self,
        system: &mut impl System,
        moment: Moment,
        processes: &[Process],
        outcome: &mut Outcome,
    ) {
        let Moment { now, table, limits } = moment;
        let (Some(end), Some(before), Some(alarm)) =
            (limits.end, self.notes.back(), &mut self.alarm)
        else {
            return;
        };
        let line = line_of(self.pid, processes);
        let (known, never) = (&mut self.known, &self.never);
        for asked in &mut alarm.asked {
            asked.last = asked.frees(processes);
        }
        alarm.asked.retain(|asked| {
            let process = processes
                .iter()
                .find(|process| process.target() == Some(asked.target));
            let reason =
                process.and_then(|process| known.protection(process, &line, never, system));
            if let Some(reason) = reason {
                outcome.lines.push(format!(
                    "{} {} is left alone now: {reason}",
                    asked.target.pid, asked.name
                ));
            }
            reason.is_none()
        });
        let listed = if never.is_empty() {
            None
        } else {
            listed(processes, before, system, |process, system| {
                known.listed(process, never, system)
            })
        };
        let unseen_gain = before.unseen_gain(processes, table.open);
        let kept = unseen_gain.max(listed.as_ref().map_or(0, |unit| unit.taken));
        let is_kept = |process: &Process| known.protection(process, &line, never, system).is_some();
        alarm.reconsider(processes, before, kept, is_kept, outcome);
        alarm.force(system, now, patience(table, self.speed), outcome);

        let expected = alarm.expected(now, table, unseen_gain);
        if expected < end {
            alarm.nobody = false;
            return;
        }
        if alarm.asked.iter().any(|asked| asked.is_hopeful(now)) {
            return;
        }
        let done: HashSet<Target> = alarm
            .asked
            .iter()
            .map(|asked| asked.target)
            .chain(alarm.refused.iter().copied())
            .collect();
        let scene = Scene {
            processes,
            open: table.open,
            before,
            least: limits.least,
            done: &done,
            listed,
        };
        let verdict = choose(&scene, system, &mut |process, system| {
            known.protection(process, &line, never, system)
        });
        if let Verdict::End(chosen) = &verdict {
            alarm.ask(system, now, chosen, outcome);
            return;
        }
        let is_closing = alarm
            .last_gone
            .is_some_and(|gone| now.saturating_sub(gone) < TIME_TO_CLOSE);
        if alarm.nobody || (is_closing && matches!(verdict, Verdict::Hidden(_))) {
            return;
        }
        alarm.nobody = true;
        let (line, text) = explain(&verdict, before, limits.least, system);
        outcome.lines.push(format!("nothing is ended: {line}"));
        outcome.notice = Some(notice("nothing", "Too many files are open".into(), text));
    }

    /// The entries of the list that mean no process now, while programs are ended.
    pub fn idle_entries(&mut self, system: &mut impl System) -> Vec<String> {
        if self.settings.end == End::Off || self.never.is_empty() {
            return Vec::new();
        }
        let mut found = HashSet::new();
        for process in system.processes() {
            found.extend(self.known.listed(&process, &self.never, system));
        }
        let entries = self.settings.never.iter().enumerate();
        entries
            .filter(|(index, _)| !found.contains(index))
            .map(|(_, entry)| entry.clone())
            .collect()
    }
}

impl Asked {
    /// Whether it may still end: it has time left, or was ended by force only just now.
    fn is_hopeful(&self, now: Duration) -> bool {
        self.forced
            .is_none_or(|forced| now.saturating_sub(forced) < TIME_TO_DIE)
    }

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
            loud: false,
            reported_at: now,
            repeat: FIRST_REPEAT,
            above_end: false,
            scanned_at: now,
            scanned_open: 0,
            below_since: None,
            asked: Vec::new(),
            closing: Vec::new(),
            last_gone: None,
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
        self.last_gone = Some(now);
        gone.into_iter()
            .map(|asked| {
                self.closing.push((now, asked.last));
                asked.name
            })
            .collect()
    }

    /// Asks what was chosen to end.
    fn ask(
        &mut self,
        system: &mut impl System,
        now: Duration,
        chosen: &[&Process],
        outcome: &mut Outcome,
    ) {
        let mut sent = Vec::new();
        for (index, process) in chosen.iter().enumerate() {
            let Some(target) = process.target() else {
                continue;
            };
            let (pid, name) = (process.pid, label(system, process));
            let all = process.files.unwrap_or(0);
            let own = system.own_files(pid);
            // The files that a family shares close once, with the last of it.
            let own = if index == 0 && own.saturating_mul(2) < all {
                all
            } else {
                own
            };
            match system.signal(target, Signal::Ask) {
                Ok(()) => {
                    sent.push(format!("{pid} {name} with {} files", Number(all)));
                    self.asked.push(Asked {
                        target,
                        name,
                        own,
                        all,
                        last: own,
                        since: now,
                        forced: None,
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
            let mut text = format!("asked to end: {}", sent.join(", "));
            if more > 0 {
                _ = write!(text, " and {more} more of the same group");
            }
            outcome.lines.push(text);
        }
    }

    /// How many files stay open once everything that was signalled is gone. A process goes before
    /// its files are closed. Until then they belong to nobody that can be seen.
    fn expected(&mut self, now: Duration, table: Table, unseen_gain: u64) -> u64 {
        let recent = |since: Duration| now.saturating_sub(since) < TIME_TO_DIE;
        self.closing.retain(|(gone, _)| recent(*gone));
        let closing: u64 = self.closing.iter().map(|(_, files)| files).sum();
        self.asked
            .iter()
            .filter(|asked| asked.is_hopeful(now))
            .fold(table.open, |open, asked| open.saturating_sub(asked.last))
            .saturating_sub(closing.min(unseen_gain))
    }

    /// Uses no force when one that may not be ended, or cannot be seen, clearly took more in the
    /// meantime: then the first one is not the culprit any more. Another culprit changes nothing.
    /// `kept` is what is known already of those, together.
    fn reconsider(
        &mut self,
        processes: &[Process],
        before: &Calm,
        kept: u64,
        mut is_kept: impl FnMut(&Process) -> bool,
        outcome: &mut Outcome,
    ) {
        let is_asked = |process: &&Process| {
            let target = process.target();
            self.asked.iter().any(|asked| Some(asked.target) == target)
        };
        let gain = |process: &Process| before.gain(process);
        let asked: u64 = processes.iter().filter(is_asked).map(gain).sum();
        let clearly = asked + asked / 10;
        let others = processes.iter().filter(|process| !is_asked(process));
        if kept <= clearly
            && !others
                .filter(|process| gain(process) > clearly)
                .any(&mut is_kept)
        {
            return;
        }
        let waiting = |asked: &Asked| asked.forced.is_none();
        for asked in self.asked.iter().filter(|asked| waiting(asked)) {
            outcome.lines.push(format!(
                "{} {} is left alone now: another one took more",
                asked.target.pid, asked.name
            ));
        }
        self.asked.retain(|asked| !waiting(asked));
    }

    /// Ends by force what did not end by itself in its own time.
    fn force(
        &mut self,
        system: &mut impl System,
        now: Duration,
        patience: Duration,
        outcome: &mut Outcome,
    ) {
        for asked in &mut self.asked {
            let waited = now.saturating_sub(asked.since);
            if asked.forced.is_some() || waited < patience {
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
        if now.saturating_sub(since) < LONGEST_PATIENCE {
            return;
        }
        for asked in self.asked.drain(..) {
            outcome.lines.push(format!(
                "{} {} is still running, and left alone because there is room again",
                asked.target.pid, asked.name
            ));
        }
        self.refused.clear();
        self.nobody = false;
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

/// Says in the log and in a notification who took the files and why nothing is ended.
fn explain(
    verdict: &Verdict,
    before: &Calm,
    least: u64,
    system: &mut impl System,
) -> (String, String) {
    let clock = &before.clock;
    match verdict {
        Verdict::Kept(kept) => {
            let Kept {
                process, reason, ..
            } = kept;
            let name = label(system, process);
            let taken = Number(kept.taken);
            let with = match kept.others {
                0 => String::new(),
                others => format!(" and {}", many(length(others), "other", "others")),
            };
            let text = match reason {
                Reason::Listed => "It is on your list of programs that are never ended.",
                Reason::Ending => "It does not end.",
                _ => "It may not be ended.",
            };
            (
                format!(
                    "{} {name}{with} took the most, {taken} files since {clock}, and {reason}",
                    process.pid
                ),
                format!("{name} took {taken}. {text}"),
            )
        }
        Verdict::Hidden(files) => (
            format!(
                "processes of the system or of other users took the most, up to {} files since {clock}",
                Number(*files)
            ),
            "Not by a program of yours. Nothing is ended.".into(),
        ),
        Verdict::Scattered(files) => (
            format!(
                "many small programs took {} files since {clock}, and none of them the most",
                Number(*files)
            ),
            "Many small programs took them. Nothing is ended.".into(),
        ),
        Verdict::Nobody | Verdict::End(_) => (
            format!("no program took {} files since {clock}", Number(least)),
            "It is not sure who took them. Nothing is ended.".into(),
        ),
    }
}

/// Warns with the program that took the files, or with the one that has the most.
fn warning(
    system: &mut impl System,
    table: Table,
    culprit: Option<(&Process, u64)>,
    is_ended: bool,
    largest: Option<&Process>,
) -> Notice {
    let used = format!(
        "{} of {} are in use.",
        Number(table.open),
        Number(table.limit)
    );
    let key = if table.free() <= table.limit / 10 {
        9
    } else {
        percent(table.open, table.limit) / 20
    };
    if let Some((culprit, count)) = culprit {
        let name = label(system, culprit);
        let is_machine = is_virtual_machine(system.path(culprit.pid).as_deref());
        notice(
            &format!("{key} {name}"),
            format!("{name} opened {} files", Number(count)),
            if is_ended && is_machine {
                "If that goes on it is ended, with everything that runs in it.".into()
            } else {
                used
            },
        )
    } else if let Some(largest) = largest {
        let name = label(system, largest);
        let files = Number(largest.files.unwrap_or(0));
        notice(
            &format!("{key} {name}"),
            "Many files are open".into(),
            format!("{used} {name} has the most, {files}."),
        )
    } else {
        notice(
            &format!("{key} hidden"),
            "Too many files are open".into(),
            format!("Not by a program of yours. {used}"),
        )
    }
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
        loud: false,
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

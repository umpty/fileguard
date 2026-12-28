//! A system in memory, for tests of what the guard decides.

use std::collections::{HashMap, HashSet};
use std::io;
use std::path::PathBuf;

use crate::system::{Details, Process, Refusal, Signal, System, Table, Target};

/// What a process of the fake does when it gets a signal.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Manner {
    #[default]
    Ends,
    IgnoresAsking,
    Lingers,
    Refuses,
}

#[derive(Default)]
pub(crate) struct Fake {
    pub(crate) limit: u64,
    pub(crate) base: u64,
    pub(crate) running: Vec<Process>,
    pub(crate) paths: HashMap<i32, PathBuf>,
    pub(crate) responsible: HashMap<i32, i32>,
    pub(crate) manners: HashMap<i32, Manner>,
    /// How many files of a process others hold too.
    pub(crate) shared: HashMap<i32, u64>,
    /// Processes whose program is no longer on disk.
    pub(crate) gone: HashSet<i32>,
    pub(crate) signals: Vec<(i32, Signal)>,
    /// How often all processes were looked at.
    pub(crate) scans: usize,
}

pub(crate) fn process(pid: i32, files: u64) -> Process {
    Process {
        pid,
        version: Some(pid * 10),
        parent: 1,
        group: pid,
        users: [501; 3],
        command: format!("program{pid}"),
        files: Some(files),
        exiting: false,
    }
}

impl Fake {
    pub(crate) fn of(running: Vec<Process>) -> Self {
        Self {
            limit: 100_000,
            running,
            ..Self::default()
        }
    }

    pub(crate) fn set(&mut self, pid: i32, files: u64) {
        match self.running.iter_mut().find(|process| process.pid == pid) {
            Some(process) => process.files = Some(files),
            None => self.running.push(process(pid, files)),
        }
    }
}

impl System for Fake {
    fn table(&mut self) -> io::Result<Table> {
        let files: u64 = self
            .running
            .iter()
            .map(|process| {
                process.files.unwrap_or(0) - self.shared.get(&process.pid).copied().unwrap_or(0)
            })
            .sum();
        if self.limit == 0 {
            return Err(io::Error::other("no table"));
        }
        Ok(Table {
            open: (self.base + files).min(self.limit),
            limit: self.limit,
        })
    }

    fn processes(&mut self) -> Vec<Process> {
        self.scans += 1;
        self.running.clone()
    }

    fn path(&mut self, pid: i32) -> Option<PathBuf> {
        if self.gone.contains(&pid) {
            return None;
        }
        let usual = || format!("/opt/program{pid}").into();
        Some(self.paths.get(&pid).cloned().unwrap_or_else(usual))
    }

    fn responsible(&mut self, pid: i32) -> i32 {
        self.responsible.get(&pid).copied().unwrap_or(pid)
    }

    fn details(&mut self, _: i32) -> Details {
        Details::default()
    }

    fn own_files(&mut self, pid: i32) -> u64 {
        let files = self.running.iter().find(|process| process.pid == pid);
        files.and_then(|process| process.files).unwrap_or(0)
            - self.shared.get(&pid).copied().unwrap_or(0)
    }

    fn shares(&mut self, one: i32, other: i32) -> bool {
        self.shared.contains_key(&one) && self.shared.contains_key(&other)
    }

    fn signal(&mut self, target: Target, signal: Signal) -> Result<(), Refusal> {
        if !self.is_running(target) {
            return Err(Refusal::Gone);
        }
        self.signals.push((target.pid, signal));
        match (
            self.manners.get(&target.pid).copied().unwrap_or_default(),
            signal,
        ) {
            (Manner::Refuses, _) => {
                return Err(Refusal::Denied("Operation not permitted".into()));
            }
            (Manner::Lingers, _) | (Manner::IgnoresAsking, Signal::Ask) => {}
            _ => self.running.retain(|process| process.pid != target.pid),
        }
        Ok(())
    }

    fn is_running(&mut self, target: Target) -> bool {
        self.running
            .iter()
            .any(|process| process.target() == Some(target))
    }
}

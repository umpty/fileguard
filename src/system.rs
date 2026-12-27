//! What the guard asks of the system. The real one is [`crate::kernel::Mac`].

use std::io;
use std::path::PathBuf;

/// The table of open files that all processes share.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Table {
    pub open: u64,
    pub limit: u64,
}

impl Table {
    pub fn free(self) -> u64 {
        self.limit.saturating_sub(self.open)
    }
}

/// One process. `files` is empty when this user may not see them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Process {
    pub pid: i32,
    /// Changes when the same id gets another program.
    pub version: Option<i32>,
    pub parent: i32,
    pub group: i32,
    /// The effective, the real and the saved user.
    pub users: [u32; 3],
    pub command: String,
    pub files: Option<u64>,
    pub exiting: bool,
}

impl Process {
    pub fn target(&self) -> Option<Target> {
        self.version.map(|version| Target {
            pid: self.pid,
            version,
        })
    }
}

/// A process id together with the program that had it when it was seen.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Target {
    pub pid: i32,
    pub version: i32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Kinds {
    pub files: u64,
    pub sockets: u64,
    pub pipes: u64,
    pub other: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Details {
    pub kinds: Kinds,
    pub example: Option<PathBuf>,
    pub directory: Option<PathBuf>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Signal {
    Ask,
    Force,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    Gone,
    Denied(String),
}

pub trait System {
    fn table(&mut self) -> io::Result<Table>;
    fn processes(&mut self) -> Vec<Process>;
    fn path(&mut self, pid: i32) -> Option<PathBuf>;
    /// The program that a process works for, such as Docker for its virtual machine. The process
    /// itself when it works for nobody else.
    fn responsible(&mut self, pid: i32) -> i32;
    fn details(&mut self, pid: i32) -> Details;
    /// How many files would close with this process, estimated from a sample: a file that another
    /// process holds too stays open.
    fn own_files(&mut self, pid: i32) -> u64;
    /// Whether most of the open files of the first process are the very same in the second one, as
    /// after a fork. They close with the last of the two.
    fn shares(&mut self, one: i32, other: i32) -> bool;
    /// Signals the process only when the id still belongs to the program that was seen.
    fn signal(&mut self, target: Target, signal: Signal) -> Result<(), Refusal>;
    fn is_running(&mut self, target: Target) -> bool;
}

//! Who has how many files open, as text and as JSON.

use std::fmt::Write as _;

use serde::Serialize;

use crate::culprit::unseen;
use crate::program::{application, label, name};
use crate::system::{Process, System, Table};
use crate::text::{Number, length, many, percent};

/// The document that `fileguard list --json` prints.
#[derive(Debug, Serialize)]
pub struct Listing {
    pub open: u64,
    pub limit: u64,
    pub processes: Vec<Row>,
    /// Processes of the system and of other users, whose files this user may not see.
    pub not_counted: usize,
    /// How many of the open files belong to none of the listed processes, at least.
    pub not_counted_files: u64,
    /// Processes that were left out because the list is cut, and how many files they have.
    pub left_out: usize,
    pub left_out_files: u64,
}

#[derive(Debug, Serialize)]
pub struct Row {
    pub pid: i32,
    pub parent: i32,
    pub user: u32,
    pub files: u64,
    pub name: String,
    /// The application it works for, when that is another program.
    pub application: Option<String>,
    pub path: Option<String>,
    #[serde(skip)]
    label: String,
}

/// Lists the processes with the most files, `top` of them or all.
pub fn list(system: &mut impl System, table: Table, top: Option<usize>) -> Listing {
    let processes = system.processes();
    let mut counted: Vec<(u64, &Process)> = processes
        .iter()
        .filter_map(|process| Some((process.files?, process)))
        .collect();
    counted.sort_by_key(|(files, process)| (std::cmp::Reverse(*files), process.pid));
    let rest = counted.split_off(top.unwrap_or(counted.len()).min(counted.len()));
    Listing {
        open: table.open,
        limit: table.limit,
        not_counted: processes.len() - counted.len() - rest.len(),
        not_counted_files: unseen(&processes, table.open),
        left_out: rest.len(),
        left_out_files: rest.iter().map(|(files, _)| files).sum(),
        processes: counted
            .into_iter()
            .map(|(files, process)| {
                let path = system.path(process.pid);
                Row {
                    pid: process.pid,
                    parent: process.parent,
                    user: process.users[0],
                    files,
                    name: name(&process.command, path.as_deref()),
                    application: application(system, process),
                    label: label(system, process),
                    path: path.map(|path| path.to_string_lossy().into_owned()),
                }
            })
            .collect(),
    }
}

impl Listing {
    pub fn text(&self) -> String {
        let mut out = format!(
            "{} of {} files are open ({}%)\n\n    FILES     PID  PROGRAM\n",
            Number(self.open),
            Number(self.limit),
            percent(self.open, self.limit)
        );
        for row in &self.processes {
            _ = writeln!(
                out,
                "{:>9}  {:>6}  {}",
                Number(row.files),
                row.pid,
                row.label
            );
        }
        let (more, files) = (self.left_out, self.left_out_files);
        if more > 0 || self.not_counted > 0 {
            out.push('\n');
        }
        if more > 0 {
            _ = writeln!(
                out,
                "{} with {} files: --all shows them",
                many(length(more), "more process", "more processes"),
                Number(files)
            );
        }
        if self.not_counted > 0 {
            _ = writeln!(
                out,
                "{} of the system and of other users not counted, with at least {} files: sudo shows them",
                many(length(self.not_counted), "process", "processes"),
                Number(self.not_counted_files)
            );
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::{Fake, process};

    fn listing(top: Option<usize>) -> Listing {
        let mut hidden = process(1, 0);
        hidden.files = None;
        let mut system = Fake::of(vec![
            process(3, 7),
            hidden,
            process(12, 4000),
            process(2, 7),
        ]);
        system.base = 500;
        system.paths.insert(12, "/tmp/a\nb/no\u{1b}de".into());
        let table = system.table().unwrap();
        list(&mut system, table, top)
    }

    #[test]
    fn lists_the_most_first_and_names_what_is_missing() {
        assert_eq!(
            listing(Some(2)).text(),
            "4,514 of 100,000 files are open (4%)

    FILES     PID  PROGRAM
    4,000      12  no\\u{1b}de
        7       2  program2

1 more process with 7 files: --all shows them
1 process of the system and of other users not counted, with at least 500 files: sudo shows them
"
        );
        assert!(!listing(None).text().contains("--all"));
        assert!(
            listing(Some(0))
                .text()
                .contains("3 more processes with 4,014")
        );
    }

    #[test]
    fn json_holds_the_exact_names() {
        let json = serde_json::to_value(listing(Some(1))).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "open": 4514, "limit": 100_000, "not_counted": 1, "not_counted_files": 500,
                "left_out": 2, "left_out_files": 14,
                "processes": [{
                    "pid": 12, "parent": 1, "user": 501, "files": 4000,
                    "name": "no\u{1b}de", "application": null, "path": "/tmp/a\nb/no\u{1b}de"
                }]
            })
        );
    }
}

//! Opens files and keeps them, for tests. `RUNAWAY` holds how many, how many a second or 0, and
//! by how many processes. It ends after a while, so that it never stays behind, and before that
//! with its parent when `RUNAWAY_PARENT` holds the id of that.

use std::fs::File;
use std::io::{self, Write};
use std::os::unix::process::parent_id;
use std::process::Command;
use std::time::{Duration, Instant};

const LONGEST: Duration = Duration::from_secs(150);

pub(crate) fn main() -> io::Result<()> {
    let parent = std::env::var("RUNAWAY_PARENT").ok();
    std::thread::spawn(move || {
        let start = Instant::now();
        while start.elapsed() < LONGEST
            && parent
                .as_ref()
                .is_none_or(|parent| *parent == parent_id().to_string())
        {
            std::thread::sleep(Duration::from_millis(200));
        }
        std::process::exit(0);
    });
    let words = std::env::var("RUNAWAY").map_err(io::Error::other)?;
    let numbers: Vec<u32> = words
        .split_whitespace()
        .map(|word| word.parse().map_err(io::Error::other))
        .collect::<io::Result<_>>()?;
    let number = |index: usize, default| numbers.get(index).copied().unwrap_or(default);
    let (files, speed, processes) = (number(0, 0), number(1, 0), number(2, 1));

    let mut others = Vec::new();
    for _ in 1..processes {
        let program = std::env::current_exe()?;
        let mut other = Command::new(program);
        other.args(std::env::args_os().skip(1));
        other.env("RUNAWAY", format!("{files} {speed}"));
        if std::env::var_os("RUNAWAY_PARENT").is_some() {
            other.env("RUNAWAY_PARENT", std::process::id().to_string());
        }
        others.push(other.spawn()?);
    }

    let start = Instant::now();
    let mut open = Vec::new();
    let mut told = false;
    while u32::try_from(open.len()).is_ok_and(|count| count < files) {
        if speed > 0 && open.len().is_multiple_of(64) {
            let due = f64::from(u32::try_from(open.len()).unwrap_or(0)) / f64::from(speed);
            std::thread::sleep(Duration::from_secs_f64(due).saturating_sub(start.elapsed()));
        }
        match File::open("/dev/null") {
            Ok(file) => open.push(file),
            Err(error) => {
                if !told {
                    say(&format!("stopped at {}: {error}", open.len()))?;
                }
                told = true;
                std::thread::sleep(Duration::from_millis(1));
            }
        }
    }
    say("ready")?;
    loop {
        std::thread::sleep(Duration::from_secs(3600));
    }
}

fn say(text: &str) -> io::Result<()> {
    let mut out = io::stdout().lock();
    writeln!(out, "{text}")?;
    out.flush()
}

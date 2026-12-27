//! Where the guard writes: a log that is open before it is needed and does not grow without end.

use std::fs::{DirBuilder, File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, FileExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use thiserror::Error;

use crate::kernel::lock;
use crate::text::clean;

const LARGEST: usize = 1024 * 1024;
const KEPT: usize = LARGEST / 2;

#[derive(Debug, Error)]
pub enum Problem {
    #[error("another guard writes to {}{}", clean(&.path.to_string_lossy()), .pid.map_or(String::new(), |pid| format!(", process {pid}")))]
    Busy { path: PathBuf, pid: Option<i32> },
    #[error("cannot write to {}: {cause}", clean(&.path.to_string_lossy()))]
    Unusable { path: PathBuf, cause: io::Error },
}

pub enum Journal {
    Output(io::Stdout),
    Log(Log),
}

impl Journal {
    pub fn write(&mut self, text: &str) -> io::Result<()> {
        match self {
            Self::Output(output) => {
                let mut output = output.lock();
                output.write_all(text.as_bytes())?;
                output.flush()
            }
            Self::Log(log) => log.write(text),
        }
    }
}

/// A log file that only one guard has at a time.
pub struct Log {
    path: PathBuf,
    file: File,
    room: Vec<u8>,
}

impl Log {
    pub fn open(path: &Path) -> Result<Self, Problem> {
        let unusable = |cause| Problem::Unusable {
            path: path.to_path_buf(),
            cause,
        };
        if let Some(directory) = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(directory)
                .map_err(unusable)?;
        }
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)
            .map_err(unusable)?;
        if !file.metadata().map_err(unusable)?.is_file() {
            return Err(unusable(io::Error::other("it is not a file")));
        }
        lock(&file).map_err(|pid| Problem::Busy {
            path: path.to_path_buf(),
            pid,
        })?;
        Ok(Self {
            path: path.to_path_buf(),
            file,
            room: vec![0; KEPT],
        })
    }

    /// Opens the file again when somebody moved or removed it.
    pub fn refresh(&mut self) -> Result<(), Problem> {
        let same = |cause| Problem::Unusable {
            path: self.path.clone(),
            cause,
        };
        let mine = self.file.metadata().map_err(same)?;
        if std::fs::symlink_metadata(&self.path)
            .is_ok_and(|found| (found.dev(), found.ino()) == (mine.dev(), mine.ino()))
        {
            return Ok(());
        }
        *self = Self::open(&self.path)?;
        Ok(())
    }

    fn write(&mut self, text: &str) -> io::Result<()> {
        let mut size = self.file.metadata()?.len();
        if size >= LARGEST as u64 {
            size = self.shorten(size)?;
        }
        self.file.write_all_at(text.as_bytes(), size)
    }

    /// Keeps the newest half, in place, because a second file cannot be opened in an emergency.
    fn shorten(&mut self, size: u64) -> io::Result<u64> {
        self.file
            .read_exact_at(&mut self.room, size - KEPT as u64)?;
        let start = self
            .room
            .iter()
            .position(|byte| *byte == b'\n')
            .map_or(0, |end| end + 1);
        let kept = &self.room[start..];
        self.file.write_all_at(kept, 0)?;
        let size = kept.len() as u64;
        self.file.set_len(size)?;
        Ok(size)
    }
}

/// Puts a new file in place in one step, so that a guard that is killed leaves no half of it.
pub fn replace(file: &Path, content: &[u8]) -> io::Result<()> {
    let new = file.with_extension("new");
    OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&new)?
        .write_all(content)?;
    std::fs::rename(new, file)
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    fn log() -> (tempfile::TempDir, PathBuf) {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("logs/guard.log");
        (directory, path)
    }

    #[test]
    fn adds_to_what_is_there() {
        let (_directory, path) = log();
        Log::open(&path).unwrap().write("one\n").unwrap();
        let mut again = Log::open(&path).unwrap();
        again.write("two\n").unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "one\ntwo\n");
        assert_eq!(fs::metadata(&path).unwrap().mode() & 0o777, 0o600);
        fs::write(&path, "").unwrap();
        again.write("three\n").unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "three\n");
    }

    #[test]
    fn stays_small_and_keeps_whole_lines() {
        let (_directory, path) = log();
        let mut log = Log::open(&path).unwrap();
        for number in 0..60_000 {
            log.write(&format!("line {number:010} {}\n", "x".repeat(40)))
                .unwrap();
        }
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.len() <= LARGEST + 100 && text.len() >= KEPT - 100);
        assert!(
            text.lines()
                .all(|line| line.len() == 56 && line.starts_with("line "))
        );
        assert!(text.ends_with(&format!("line {:010} {}\n", 59_999, "x".repeat(40))));
    }

    #[test]
    fn follows_a_file_that_was_moved() {
        let (_directory, path) = log();
        let mut log = Log::open(&path).unwrap();
        log.write("old\n").unwrap();
        log.refresh().unwrap();
        fs::rename(&path, path.with_extension("old")).unwrap();
        log.write("late\n").unwrap();
        log.refresh().unwrap();
        log.write("new\n").unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "new\n");
        let old = fs::read_to_string(path.with_extension("old")).unwrap();
        assert_eq!(old, "old\nlate\n");
    }

    #[test]
    fn refuses_what_is_not_its_own_file() {
        let (directory, path) = log();
        let other = directory.path().join("other");
        fs::write(&other, "precious").unwrap();
        fs::create_dir(path.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&other, &path).unwrap();
        assert!(matches!(Log::open(&path), Err(Problem::Unusable { .. })));
        assert_eq!(fs::read_to_string(&other).unwrap(), "precious");
        for place in [Path::new("/dev/null"), directory.path(), &other.join("x")] {
            let problem = Log::open(place).err().unwrap().to_string();
            assert!(problem.starts_with("cannot write to "), "{problem}");
        }
    }
}

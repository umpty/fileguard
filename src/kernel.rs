//! What the kernel knows about open files and processes. Nothing here opens a file, so all of it
//! works while the table of open files is full.
#![expect(
    unsafe_code,
    reason = "libproc and sysctl have no safe interface in the standard library"
)]

use std::ffi::{CStr, OsString, c_int, c_void};
use std::io;
use std::mem::size_of;
use std::os::unix::ffi::OsStringExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicI32, Ordering};

use crate::system::{Details, Kinds, Process, Refusal, Signal, System, Table, Target};

const LIST_FILES: c_int = 1;
const FILE_VNODE: c_int = 1;
const FILE_VNODE_PATH: c_int = 2;
const FILE_SOCKET: c_int = 3;
const FILE_PIPE: c_int = 6;
const FILE_KQUEUE: c_int = 7;
const DIRECTORIES: c_int = 9;
const SHORT_INFO: c_int = 13;
const UNIQUE_INFO: c_int = 17;

const TYPE_VNODE: u32 = 1;
const TYPE_SOCKET: u32 = 2;
const TYPE_KQUEUE: u32 = 5;
const TYPE_PIPE: u32 = 6;

const SHARED: u32 = 1;
const EXITING: u32 = 4;
const ZOMBIE: u32 = 5;

const FILE_INFO: usize = 24;
const VNODE_INFO: usize = 152;
const PATH: usize = 1024;
const SPARE: usize = 1024;
const SAMPLES: usize = 64;

type SignalWithToken = unsafe extern "C" fn(*mut [u32; 8], c_int) -> c_int;
type Responsible = unsafe extern "C" fn(c_int) -> c_int;

/// An open file as the kernel lists it. Whole numbers, because a buffer of zeros of those takes no
/// memory before it is used.
#[derive(Clone, Copy)]
#[repr(transparent)]
struct Descriptor(u64);

impl Descriptor {
    fn number(self) -> i32 {
        signed(&self.0.to_ne_bytes(), 0)
    }

    fn kind(self) -> u32 {
        unsigned(&self.0.to_ne_bytes(), 4)
    }
}

/// The running system. Its buffers are made once, before they are needed.
pub struct Mac {
    pids: Vec<c_int>,
    descriptors: Vec<u64>,
    signal: Option<SignalWithToken>,
    responsible: Option<Responsible>,
}

impl Mac {
    /// Reads the limits of the system to size the buffers.
    pub fn new() -> io::Result<Self> {
        let most = usize::try_from(number(c"kern.maxfilesperproc")?).unwrap_or(0) + SPARE;
        let processes = usize::try_from(number(c"kern.maxproc")?).unwrap_or(0) + SPARE;
        Ok(Self {
            pids: vec![0; processes],
            descriptors: vec![0; most],
            signal: signal_with_token(),
            responsible: responsible(),
        })
    }

    fn list(&mut self, pid: c_int) -> Option<impl ExactSizeIterator<Item = Descriptor>> {
        let size = c_int::try_from(self.descriptors.len() * size_of::<u64>()).ok()?;
        // SAFETY: the kernel writes at most `size` bytes into the buffer, and any bytes are a valid number.
        let written = unsafe {
            *libc::__error() = 0;
            libc::proc_pidinfo(
                pid,
                LIST_FILES,
                0,
                self.descriptors.as_mut_ptr().cast(),
                size,
            )
        };
        if written <= 0 && io::Error::last_os_error().raw_os_error() != Some(0) {
            return None;
        }
        let count = usize::try_from(written).ok()? / size_of::<u64>();
        let found = self.descriptors.get(..count)?;
        Some(found.iter().map(|file| Descriptor(*file)))
    }
}

impl System for Mac {
    fn table(&mut self) -> io::Result<Table> {
        table()
    }

    fn processes(&mut self) -> Vec<Process> {
        let size = c_int::try_from(self.pids.len() * size_of::<c_int>()).unwrap_or(c_int::MAX);
        // SAFETY: the kernel writes at most `size` bytes into the buffer.
        let count = unsafe { libc::proc_listallpids(self.pids.as_mut_ptr().cast(), size) };
        let count = usize::try_from(count).unwrap_or(0).min(self.pids.len());
        let mut found = Vec::with_capacity(count);
        for index in 0..count {
            let pid = self.pids[index];
            let version = version(pid);
            let Some(info) = info::<64>(pid, SHORT_INFO) else {
                continue;
            };
            if pid <= 0 {
                continue;
            }
            found.push(Process {
                pid,
                version,
                parent: signed(&info, 4),
                group: signed(&info, 8),
                users: [
                    unsigned(&info, 36),
                    unsigned(&info, 44),
                    unsigned(&info, 52),
                ],
                command: text(&info[16..32]).to_string_lossy().into_owned(),
                files: self
                    .list(pid)
                    .map(|files| u64::try_from(files.len()).unwrap_or(u64::MAX)),
                exiting: unsigned(&info, 12) == ZOMBIE || unsigned(&info, 32) & EXITING != 0,
            });
        }
        found
    }

    fn path(&mut self, pid: i32) -> Option<PathBuf> {
        let mut buffer = [0_u8; 4 * PATH];
        let size = u32::try_from(buffer.len()).unwrap_or(0);
        // SAFETY: the kernel writes at most `size` bytes into the buffer.
        let written = unsafe { libc::proc_pidpath(pid, buffer.as_mut_ptr().cast(), size) };
        let length = usize::try_from(written).ok().filter(|length| *length > 0)?;
        Some(OsString::from_vec(buffer[..length.min(buffer.len())].to_vec()).into())
    }

    fn responsible(&mut self, pid: i32) -> i32 {
        let Some(ask) = self.responsible else {
            return pid;
        };
        // SAFETY: the function takes a process id and returns one, or a negative number.
        let found = unsafe { ask(pid) };
        if found > 0 { found } else { pid }
    }

    fn details(&mut self, pid: i32) -> Details {
        let mut kinds = Kinds::default();
        let mut newest = None;
        for file in self.list(pid).into_iter().flatten() {
            match file.kind() {
                TYPE_VNODE => {
                    kinds.files += 1;
                    newest = Some(file.number());
                }
                TYPE_SOCKET => kinds.sockets += 1,
                TYPE_PIPE => kinds.pipes += 1,
                _ => kinds.other += 1,
            }
        }
        Details {
            kinds,
            example: newest.and_then(|number| {
                let mut buffer = [0_u8; FILE_INFO + VNODE_INFO + PATH];
                file_info(pid, number, FILE_VNODE_PATH, &mut buffer)
                    .then(|| text(&buffer[FILE_INFO + VNODE_INFO..]))
                    .filter(|path| !path.is_empty())
                    .map(PathBuf::from)
            }),
            directory: info::<{ 2 * (VNODE_INFO + PATH) }>(pid, DIRECTORIES)
                .map(|info| text(&info[VNODE_INFO..VNODE_INFO + PATH]))
                .filter(|path| !path.is_empty())
                .map(PathBuf::from),
        }
    }

    fn own_files(&mut self, pid: i32) -> u64 {
        let Some(files) = self.list(pid) else {
            return 0;
        };
        let count = files.len();
        let step = count.div_ceil(SAMPLES).max(1);
        let (mut own, mut seen) = (0, 0);
        for file in files.step_by(step) {
            let Some(flavor) = flavor(file.kind()) else {
                continue;
            };
            let mut buffer = [0_u8; 2 * PATH];
            if file_info(pid, file.number(), flavor, &mut buffer) {
                seen += 1;
                own += u64::from(unsigned(&buffer, 4) & SHARED == 0);
            }
        }
        let all = u64::try_from(count).unwrap_or(u64::MAX);
        (all * own).checked_div(seen).unwrap_or(all)
    }

    fn shares(&mut self, one: i32, other: i32) -> bool {
        let Some(files) = self.list(one) else {
            return false;
        };
        let step = files.len().div_ceil(SAMPLES).max(1);
        let (mut same, mut seen) = (0, 0);
        for file in files.step_by(step) {
            let Some(flavor) = flavor(file.kind()) else {
                continue;
            };
            let mut mine = [0_u8; 2 * PATH];
            let mut theirs = [0_u8; 2 * PATH];
            if !file_info(one, file.number(), flavor, &mut mine) {
                continue;
            }
            seen += 1;
            if unsigned(&mine, 4) & SHARED != 0
                && file_info(other, file.number(), flavor, &mut theirs)
                && identity(flavor, &mine) == identity(flavor, &theirs)
            {
                same += 1;
            }
        }
        same * 2 > seen
    }

    fn signal(&mut self, target: Target, signal: Signal) -> Result<(), Refusal> {
        let number = match signal {
            Signal::Ask => libc::SIGTERM,
            Signal::Force => libc::SIGKILL,
        };
        let error = if let Some(send) = self.signal {
            let mut token = [0_u32; 8];
            token[5] = target.pid.cast_unsigned();
            token[7] = target.version.cast_unsigned();
            // SAFETY: the token is an audit_token_t, which is eight 32 bit numbers.
            match unsafe { send(&raw mut token, number) } {
                0 => return Ok(()),
                error => error,
            }
        } else {
            if version(target.pid) != Some(target.version) {
                return Err(Refusal::Gone);
            }
            // SAFETY: kill takes two numbers and touches no memory of this process.
            if unsafe { libc::kill(target.pid, number) } == 0 {
                return Ok(());
            }
            io::Error::last_os_error().raw_os_error().unwrap_or(0)
        };
        Err(if error == libc::ESRCH {
            Refusal::Gone
        } else {
            Refusal::Denied(io::Error::from_raw_os_error(error).to_string())
        })
    }

    fn is_running(&mut self, target: Target) -> bool {
        version(target.pid) == Some(target.version)
            && info::<64>(target.pid, SHORT_INFO).is_some_and(|info| unsigned(&info, 12) != ZOMBIE)
    }
}

fn flavor(kind: u32) -> Option<c_int> {
    match kind {
        TYPE_VNODE => Some(FILE_VNODE),
        TYPE_SOCKET => Some(FILE_SOCKET),
        TYPE_PIPE => Some(FILE_PIPE),
        TYPE_KQUEUE => Some(FILE_KQUEUE),
        _ => None,
    }
}

/// What tells one open file from another: its position, device and number, or for sockets and
/// pipes the handle that the kernel gives them.
fn identity(flavor: c_int, info: &[u8]) -> (&[u8], &[u8]) {
    const STAT: usize = FILE_INFO;
    const HANDLE: usize = FILE_INFO + 136;
    if flavor == FILE_SOCKET || flavor == FILE_PIPE {
        (&info[HANDLE..HANDLE + 8], &[])
    } else {
        (&info[8..16], &info[STAT..STAT + 16])
    }
}

/// How full the table of open files is.
pub fn table() -> io::Result<Table> {
    Ok(Table {
        open: number(c"kern.num_files")?,
        limit: number(c"kern.maxfiles")?,
    })
}

/// The user this process acts for.
pub fn effective_user() -> u32 {
    // SAFETY: geteuid always succeeds and touches no memory.
    unsafe { libc::geteuid() }
}

static STOP: AtomicI32 = AtomicI32::new(0);

extern "C" fn stop(signal: c_int) {
    STOP.store(signal, Ordering::Relaxed);
}

/// Remembers a request to stop, so that the guard can say so in its log.
pub fn catch_stop() {
    let handler = stop as extern "C" fn(c_int) as libc::sighandler_t;
    for signal in [libc::SIGHUP, libc::SIGINT, libc::SIGTERM] {
        // SAFETY: the handler only stores a number in an atomic, which is allowed in a signal handler.
        unsafe { libc::signal(signal, handler) };
    }
}

/// The signal that asked to stop, if one came.
pub fn stop_signal() -> Option<u8> {
    u8::try_from(STOP.load(Ordering::Relaxed))
        .ok()
        .filter(|signal| *signal != 0)
}

/// How many seconds local time is ahead of UTC at the given moment.
pub fn offset(seconds: i64) -> i64 {
    // SAFETY: tm holds numbers and a pointer that is not read, and localtime_r fills it.
    unsafe {
        let mut parts: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&raw const seconds, &raw mut parts).is_null() {
            0
        } else {
            parts.tm_gmtoff
        }
    }
}

/// Takes the write lock on an open file, or tells which process has it.
pub fn lock(file: &std::fs::File) -> Result<(), Option<i32>> {
    use std::os::fd::AsRawFd;
    let mut request = whole_file();
    // SAFETY: fcntl reads and writes the lock request only.
    unsafe {
        if libc::fcntl(file.as_raw_fd(), libc::F_SETLK, &raw mut request) == 0 {
            return Ok(());
        }
    }
    Err(holder(file))
}

/// The process that has the write lock on an open file.
pub fn holder(file: &std::fs::File) -> Option<i32> {
    use std::os::fd::AsRawFd;
    let mut request = whole_file();
    // SAFETY: fcntl reads and writes the lock request only.
    let result = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETLK, &raw mut request) };
    (result == 0 && request.l_type != libc::F_UNLCK).then_some(request.l_pid)
}

fn whole_file() -> libc::flock {
    libc::flock {
        l_start: 0,
        l_len: 0,
        l_pid: 0,
        l_type: libc::F_WRLCK,
        l_whence: 0,
    }
}

fn number(name: &CStr) -> io::Result<u64> {
    let mut value: c_int = 0;
    let mut size = size_of::<c_int>();
    // SAFETY: the kernel writes at most `size` bytes into the number.
    let result = unsafe {
        libc::sysctlbyname(
            name.as_ptr(),
            (&raw mut value).cast::<c_void>(),
            &raw mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    if result != 0 {
        return Err(io::Error::last_os_error());
    }
    u64::try_from(value).map_err(io::Error::other)
}

fn version(pid: c_int) -> Option<i32> {
    info::<56>(pid, UNIQUE_INFO).map(|info| signed(&info, 32))
}

fn info<const SIZE: usize>(pid: c_int, flavor: c_int) -> Option<[u8; SIZE]> {
    let mut buffer = [0_u8; SIZE];
    let size = c_int::try_from(SIZE).ok()?;
    // SAFETY: the kernel writes at most `size` bytes into the buffer.
    let written = unsafe { libc::proc_pidinfo(pid, flavor, 0, buffer.as_mut_ptr().cast(), size) };
    (written == size).then_some(buffer)
}

fn file_info(pid: c_int, file: i32, flavor: c_int, buffer: &mut [u8]) -> bool {
    let size = c_int::try_from(buffer.len()).unwrap_or(0);
    // SAFETY: the kernel writes at most `size` bytes into the buffer.
    let written =
        unsafe { libc::proc_pidfdinfo(pid, file, flavor, buffer.as_mut_ptr().cast(), size) };
    written > 0
}

fn signal_with_token() -> Option<SignalWithToken> {
    // SAFETY: the name is that of a function in libproc with exactly this signature, or absent on an old system.
    unsafe {
        let address = libc::dlsym(libc::RTLD_DEFAULT, c"proc_signal_with_audittoken".as_ptr());
        (!address.is_null()).then(|| std::mem::transmute::<*mut c_void, SignalWithToken>(address))
    }
}

fn responsible() -> Option<Responsible> {
    // SAFETY: the name is that of a function of the system with exactly this signature, or absent.
    unsafe {
        let name = c"responsibility_get_pid_responsible_for_pid";
        let address = libc::dlsym(libc::RTLD_DEFAULT, name.as_ptr());
        (!address.is_null()).then(|| std::mem::transmute::<*mut c_void, Responsible>(address))
    }
}

fn unsigned(bytes: &[u8], at: usize) -> u32 {
    let mut four = [0; 4];
    four.copy_from_slice(&bytes[at..at + 4]);
    u32::from_ne_bytes(four)
}

fn signed(bytes: &[u8], at: usize) -> i32 {
    unsigned(bytes, at).cast_signed()
}

fn text(bytes: &[u8]) -> OsString {
    let end = bytes
        .iter()
        .position(|byte| *byte == 0)
        .unwrap_or(bytes.len());
    OsString::from_vec(bytes[..end].to_vec())
}

#[cfg(test)]
mod tests {
    use std::fs::File;
    use std::process::{Child, Command};

    use super::*;

    fn sleeper() -> Child {
        Command::new("/bin/sleep").arg("60").spawn().unwrap()
    }

    fn target(child: &Child) -> Target {
        let pid = child.id().cast_signed();
        Target {
            pid,
            version: version(pid).unwrap(),
        }
    }

    /// A process with files of its own and with copies of one file.
    fn opener(own: u32, copies: u32) -> Child {
        let script = "my ($own, $copies) = @ARGV; my @open;
            for (1 .. $own) { open(my $file, '<', '/dev/null') or die; push @open, $file }
            for (1 .. $copies) { open(my $file, '<&', $open[0]) or die; push @open, $file }
            $| = 1; print 'x'; sleep 600";
        let mut child = Command::new("/bin/sh")
            .args(["-c", "ulimit -n 8000; exec /usr/bin/perl -e \"$@\"", "sh"])
            .args([script, &own.to_string(), &copies.to_string()])
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let output = child.stdout.as_mut().unwrap();
        io::Read::read_exact(output, &mut [0]).unwrap();
        child
    }

    fn end(mut child: Child) {
        child.kill().unwrap();
        child.wait().unwrap();
    }

    #[test]
    fn counts_what_is_open_and_not_what_is_reserved() {
        let mut mac = Mac::new().unwrap();
        let child = opener(700, 0);
        let pid = child.id().cast_signed();
        let all = mac.processes();
        end(child);
        let counted = all.iter().find(|process| process.pid == pid).unwrap();
        let files = counted.files.unwrap();
        assert!((700..=710).contains(&files), "{files}");
        assert_eq!(counted.command, "perl");
    }

    #[test]
    fn knows_a_file_that_is_shared() {
        let mut mac = Mac::new().unwrap();
        for (own, copies, least, most) in [
            (2000, 0, 1950, 2010),
            (1, 2000, 0, 50),
            (1000, 1000, 700, 1300),
        ] {
            let child = opener(own, copies);
            let files = mac.own_files(child.id().cast_signed());
            end(child);
            assert!((least..=most).contains(&files), "{own} {copies}: {files}");
        }
    }

    #[test]
    fn knows_who_shares_files_after_a_fork() {
        let mut mac = Mac::new().unwrap();
        let script = "my $directory = $ARGV[0]; my @open;
            for (1 .. 300) { open(my $file, '+>', \"$directory/$_\") or die; push @open, $file }
            pipe(my $read, my $write) or die;
            my $child = fork; if (!$child) { sleep 600 }
            $| = 1; print pack('l', $child); sleep 600";
        let start = || {
            let directory = tempfile::tempdir().unwrap();
            let mut child = Command::new("/bin/sh")
                .args([
                    "-c",
                    "ulimit -n 2000; exec /usr/bin/perl -e \"$@\"",
                    "sh",
                    script,
                ])
                .arg(directory.path())
                .stdout(std::process::Stdio::piped())
                .spawn()
                .unwrap();
            let mut number = [0; 4];
            let output = child.stdout.as_mut().unwrap();
            io::Read::read_exact(output, &mut number).unwrap();
            (child, i32::from_ne_bytes(number))
        };
        let (first, first_child) = start();
        let (second, second_child) = start();
        let (one, two) = (first.id().cast_signed(), second.id().cast_signed());
        let found = [
            mac.shares(one, first_child),
            mac.shares(first_child, one),
            mac.shares(one, two),
            mac.shares(one, second_child),
            mac.shares(one, 1),
        ];
        for child in [first_child, second_child] {
            // SAFETY: kill takes two numbers and touches no memory of this process.
            unsafe { libc::kill(child, libc::SIGKILL) };
        }
        end(first);
        end(second);
        assert_eq!(found, [true, true, false, false, false]);
    }

    #[test]
    fn describes_what_is_open() {
        let mut mac = Mac::new().unwrap();
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().canonicalize().unwrap().join("open");
        File::create(&path).unwrap();
        let mut child = Command::new("/usr/bin/tail")
            .arg("-f")
            .arg(&path)
            .arg("/dev/null")
            .current_dir(directory.path())
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let pid = child.id().cast_signed();
        let mut details = mac.details(pid);
        for _ in 0..2000 {
            if details.example.is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
            details = mac.details(pid);
        }
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(details.kinds.files >= 1);
        assert_eq!(details.directory, path.parent().map(PathBuf::from));
    }

    #[test]
    fn ends_only_the_process_that_was_seen() {
        let mut mac = Mac::new().unwrap();
        for direct in [false, true] {
            if direct {
                mac.signal = None;
            }
            let mut child = sleeper();
            let seen = target(&child);
            let other = Target {
                version: seen.version + 1,
                ..seen
            };
            assert_eq!(mac.signal(other, Signal::Force), Err(Refusal::Gone));
            assert!(mac.is_running(seen) && !mac.is_running(other));
            assert_eq!(child.try_wait().unwrap(), None);
            assert_eq!(mac.signal(seen, Signal::Ask), Ok(()));
            assert!(!child.wait().unwrap().success());
            assert!(!mac.is_running(seen));
            assert_eq!(mac.signal(seen, Signal::Ask), Err(Refusal::Gone));
        }
    }

    #[test]
    fn a_process_of_another_user_is_listed_without_a_count() {
        let mut mac = Mac::new().unwrap();
        let first = mac.processes().into_iter().find(|process| process.pid == 1);
        let first = first.unwrap();
        assert_eq!(first.command, "launchd");
        if effective_user() != 0 {
            assert_eq!(first.files, None);
            let launchd = Target {
                pid: 1,
                version: first.version.unwrap(),
            };
            for direct in [false, true] {
                if direct {
                    mac.signal = None;
                }
                assert!(matches!(
                    mac.signal(launchd, Signal::Ask),
                    Err(Refusal::Denied(_))
                ));
            }
        }
        assert_eq!(mac.path(1), Some("/sbin/launchd".into()));
        assert_eq!(mac.path(-1), None);
    }

    #[test]
    fn a_child_works_for_what_this_test_works_for() {
        let mut mac = Mac::new().unwrap();
        let child = opener(1, 0);
        let mine = mac.responsible(std::process::id().cast_signed());
        let of_child = mac.responsible(child.id().cast_signed());
        end(child);
        assert_eq!(mine, of_child);
        assert_eq!(mac.responsible(-5), -5);
        mac.responsible = None;
        assert_eq!(mac.responsible(1), 1);
    }

    #[test]
    fn a_lock_is_seen_by_another_process() {
        let file = tempfile::tempfile().unwrap();
        assert_eq!(lock(&file), Ok(()));
        assert_eq!(holder(&file), None);
    }
}

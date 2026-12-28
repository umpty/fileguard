//! Ends a script that takes too long. It is started before the table is full and opens nothing
//! after that, so it also works when no program can be started any more.
//!
//! `limit <seconds> <process> <file> <name>...` makes the file when it is ready. It ends with the
//! process, or after that time ends it and every process with one of the names by signal 9.

use std::ffi::c_void;
use std::time::{Duration, Instant};

unsafe extern "C" {
    fn kill(pid: i32, signal: i32) -> i32;
    fn proc_listallpids(buffer: *mut c_void, size: i32) -> i32;
    fn proc_name(pid: i32, buffer: *mut c_void, size: u32) -> i32;
}

const KILL: i32 = 9;

fn main() {
    let words: Vec<String> = std::env::args().skip(1).collect();
    let [seconds, process, ready, names @ ..] = words.as_slice() else {
        panic!("limit <seconds> <process> <file> <name>...");
    };
    let limit = Duration::from_secs(seconds.parse().unwrap());
    let process: i32 = process.parse().unwrap();
    assert!(process > 1);
    let mut pids = vec![0_i32; 20_000];
    std::fs::write(ready, "").unwrap();

    let start = Instant::now();
    while unsafe { kill(process, 0) } == 0 {
        if start.elapsed() < limit {
            std::thread::sleep(Duration::from_millis(100));
            continue;
        }
        unsafe { kill(process, KILL) };
        // A loop may start one again before it is gone itself.
        for _ in 0..20 {
            end(names, &mut pids);
            std::thread::sleep(Duration::from_millis(100));
        }
        println!("ended after {seconds} seconds");
        return;
    }
}

fn end(names: &[String], pids: &mut [i32]) {
    let size = i32::try_from(size_of_val(pids)).unwrap();
    let count = unsafe { proc_listallpids(pids.as_mut_ptr().cast(), size) };
    for pid in pids.iter().take(usize::try_from(count).unwrap_or(0)) {
        let mut name = [0_u8; 64];
        let length = unsafe { proc_name(*pid, name.as_mut_ptr().cast(), 64) };
        let name = &name[..usize::try_from(length).unwrap_or(0)];
        if *pid > 1 && names.iter().any(|other| other.as_bytes() == name) {
            unsafe { kill(*pid, KILL) };
        }
    }
}

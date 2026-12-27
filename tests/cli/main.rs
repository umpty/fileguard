//! Runs the program the way a user does. Every limit here is a few thousand files above what is
//! open already, and no test opens more than 6,000.

mod common;
mod help;
mod list;
#[path = "../../live/runaway.rs"]
mod runaway;
mod service;
mod status;
mod watch;

/// Not a test: `common::runaway` starts this file again under another name to run it.
#[test]
#[ignore = "opens files until it is stopped"]
fn open_files() {
    runaway::main().unwrap();
}

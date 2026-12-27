//! Guards the table of open files that all programs on a Mac share.

pub mod app;
pub mod banner;
pub mod cli;
pub mod culprit;
#[cfg(test)]
mod fake;
pub mod guard;
pub mod journal;
pub mod kernel;
pub mod list;
pub mod never;
pub mod notice;
pub mod program;
pub mod service;
pub mod settings;
pub mod system;
pub mod text;
pub mod watch;

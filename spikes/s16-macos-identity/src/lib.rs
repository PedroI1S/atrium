//! S16's macOS daemon check, as a pausable checker (`checker`) over the
//! system calls it needs (`mac`).
#![cfg(target_os = "macos")]

pub mod checker;
pub mod mac;

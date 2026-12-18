//! Thin Darwin PTY host and its local wire protocol.
#[doc(hidden)]
pub mod bench_stats;
pub mod protocol;
pub mod pty;
pub mod ring;
pub mod server;

mod version;
pub use version::{executable_identity, executable_version};

#[cfg(test)]
#[path = "../tests/support/close_fixture.rs"]
mod close_fixture;
#[cfg(test)]
#[path = "../tests/support/poll.rs"]
mod poll;
#[cfg(test)]
#[path = "../tests/support/process_load.rs"]
mod process_load;

//! Thin Darwin PTY host and its local wire protocol.
#[doc(hidden)]
pub mod bench_stats;
pub mod protocol;
pub mod pty;
pub mod ring;
pub mod server;

mod version;
pub use version::{executable_identity, executable_version};

/// Selects the anyOne home. The app and the daemon share only this name and
/// [`DEFAULT_HOME`]; each validates the directory itself.
pub const HOME_VAR: &str = "ANYONE_HOME";
/// The home used when [`HOME_VAR`] is unset, inside the user's home directory.
pub const DEFAULT_HOME: &str = ".anyone";

#[cfg(test)]
#[path = "../tests/support/close_fixture.rs"]
mod close_fixture;
#[cfg(test)]
#[path = "../tests/support/poll.rs"]
mod poll;
#[cfg(test)]
#[path = "../tests/support/process_load.rs"]
mod process_load;

//! Thin Darwin PTY host and its local wire protocol.
pub mod protocol;
pub mod pty;
pub mod ring;
pub mod server;

#[cfg(test)]
#[path = "../tests/support/close_fixture.rs"]
mod close_fixture;
#[cfg(test)]
#[path = "../tests/support/process_load.rs"]
mod process_load;

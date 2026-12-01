mod env;
pub mod ffi;
pub mod git;
mod io;
use anyoned::pty;
pub mod store;
mod vt;

// The app links the Rust static archive directly, without Cargo's -lsqlite3
// flag. Carry that dependency in the Mach-O object for the native linker.
#[cfg(target_os = "macos")]
std::arch::global_asm!(r#".linker_option "-lsqlite3""#);

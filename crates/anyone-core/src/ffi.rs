//! C entry points used by the macOS shell. Environment values never cross the ABI.

use crate::{env, vt::Terminal};
use std::panic::{UnwindSafe, catch_unwind};
use std::path::Path;
use std::ptr;
use std::time::Duration;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct AnyoneText {
    pub ptr: *const u8,
    pub len: usize,
}

impl AnyoneText {
    fn borrowed(text: &str) -> Self {
        Self {
            ptr: text.as_ptr(),
            len: text.len(),
        }
    }
}

#[repr(C)]
pub struct AnyoneSelfcheck {
    pub version: AnyoneText,
    pub vt_created: bool,
    /// The test byte was fed to the terminal (the C write API returns void).
    pub vt_written: bool,
    pub vt_readback_ok: bool,
}

#[repr(C)]
pub struct AnyoneAgent {
    pub kind: AnyoneText,
    pub found: bool,
    pub path: AnyoneText,
    /// Only meaningful for codex.
    pub node_ok: bool,
}

#[repr(C)]
pub struct AnyoneDetection {
    pub mode: AnyoneText,
    pub agents: *const AnyoneAgent,
    pub count: usize,
}

// The payload starts at offset zero. All pointers in it borrow this allocation
// or its owned strings, so a single drop suffices and Swift can copy then free.
#[repr(C)]
struct OwnedDetection {
    payload: AnyoneDetection,
    rows: [AnyoneAgent; env::AGENT_COUNT],
    paths: [Option<String>; env::AGENT_COUNT],
}

impl OwnedDetection {
    fn allocate(detection: env::Detection) -> *const AnyoneDetection {
        let paths = detection.agents.each_ref().map(|agent| {
            agent
                .path
                .as_deref()
                .map(Path::to_string_lossy)
                .map(|s| s.into_owned())
        });
        let rows = std::array::from_fn(|i| {
            let agent = &detection.agents[i];
            AnyoneAgent {
                kind: AnyoneText::borrowed(agent.kind),
                found: paths[i].is_some(),
                path: paths[i].as_deref().map_or(
                    AnyoneText {
                        ptr: ptr::null(),
                        len: 0,
                    },
                    AnyoneText::borrowed,
                ),
                node_ok: agent.node_ok,
            }
        });
        let owned = Box::into_raw(Box::new(Self {
            payload: AnyoneDetection {
                mode: AnyoneText::borrowed(detection.mode.arg()),
                agents: ptr::null(),
                count: rows.len(),
            },
            rows,
            paths,
        }));
        // SAFETY: initialize the row pointer from the final, pinned heap address.
        unsafe { (*owned).payload.agents = &raw const (*owned).rows as *const AnyoneAgent };
        owned.cast()
    }
}

fn boundary<T>(fallback: T, f: impl FnOnce() -> T + UnwindSafe) -> T {
    match catch_unwind(f) {
        Ok(result) => result,
        Err(payload) => {
            // A user-supplied panic payload may itself panic on drop.
            std::mem::forget(payload);
            fallback
        }
    }
}

/// Statically borrowed UTF-8; do not free.
#[unsafe(no_mangle)]
pub extern "C" fn anyone_version() -> AnyoneText {
    AnyoneText::borrowed(env!("CARGO_PKG_VERSION"))
}

/// Runs an in-memory VT round trip. The version string is statically borrowed.
#[unsafe(no_mangle)]
pub extern "C" fn anyone_selfcheck() -> AnyoneSelfcheck {
    let initial = || AnyoneSelfcheck {
        version: anyone_version(),
        vt_created: false,
        vt_written: false,
        vt_readback_ok: false,
    };
    boundary(initial(), || {
        let mut result = initial();
        if let Some(mut term) = Terminal::new(10, 2) {
            result.vt_created = true;
            term.write(b"A");
            result.vt_written = true;
            result.vt_readback_ok = term.cell(0, 0) == Some('A');
        }
        result
    })
}

/// Reads cache and probes paths. Call off the main thread.
/// NULL on a cache miss or failure. Free a non-NULL result with anyone_detection_free.
#[unsafe(no_mangle)]
pub extern "C" fn anyone_cached_detection() -> *const AnyoneDetection {
    boundary(ptr::null(), || {
        env::cached_detection().map_or(ptr::null(), OwnedDetection::allocate)
    })
}

/// Blocking: do not call on the main thread. A nonzero budget_ms caps the total
/// shell wait (used for offscreen snapshots); zero uses individual shell timeouts.
/// NULL on failure. Free a non-NULL result with anyone_detection_free.
#[unsafe(no_mangle)]
pub extern "C" fn anyone_refresh_detection(budget_ms: u32) -> *const AnyoneDetection {
    boundary(ptr::null(), || {
        let budget = (budget_ms != 0).then(|| Duration::from_millis(budget_ms.into()));
        env::refresh(budget).map_or(ptr::null(), OwnedDetection::allocate)
    })
}

/// Frees a returned detection including all borrowed rows and strings. NULL is OK.
///
/// # Safety
/// Pass NULL or a live pointer from anyone_cached_detection / anyone_refresh_detection exactly once.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn anyone_detection_free(detection: *const AnyoneDetection) {
    boundary((), || {
        if !detection.is_null() {
            // SAFETY: owned by Box::into_raw with the payload at offset zero.
            unsafe { drop(Box::from_raw(detection.cast_mut().cast::<OwnedDetection>())) };
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selfcheck_through_abi() {
        let result = anyone_selfcheck();
        assert!(result.vt_created && result.vt_written && result.vt_readback_ok);
        // SAFETY: version is static UTF-8.
        assert_eq!(
            unsafe { std::slice::from_raw_parts(result.version.ptr, result.version.len) },
            env!("CARGO_PKG_VERSION").as_bytes()
        );
    }

    #[test]
    fn detection_allocation_round_trip() {
        let detection = env::Detection {
            mode: env::Mode::Login,
            agents: ["claude", "codex", "agy", "pi"].map(|kind| env::Agent {
                kind,
                path: (kind == "claude").then(|| "/tmp/测试/claude".into()),
                node_ok: false,
            }),
        };
        let result = OwnedDetection::allocate(detection);
        // SAFETY: result and all its borrows are live until we call the paired free.
        unsafe {
            let rows = std::slice::from_raw_parts((*result).agents, (*result).count);
            assert_eq!(rows.len(), 4);
            assert!(rows[0].found);
            assert_eq!(
                std::slice::from_raw_parts(rows[0].path.ptr, rows[0].path.len),
                "/tmp/测试/claude".as_bytes()
            );
            assert!(!rows[1].found && rows[1].path.ptr.is_null());
            anyone_detection_free(result);
            anyone_detection_free(ptr::null());
        }
    }
}

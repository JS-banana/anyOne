//! A bounded VT mode snapshot to prepend to truncated daemon history.
use super::{ProgramStatus, SUCCESS, Terminal, formatter::Formatter, ghostty_terminal_get};
use crate::vt::selection::Selection;
use anyoned::protocol::MAX_RESTORE;
use std::{io::Write, ptr};

pub(crate) use super::formatter::FormatError as RestoreError;

const ACTIVE: i32 = 0;
const VT: i32 = 1;
const EXTRAS: u32 = (1 << 1) | (1 << 5) | (1 << 10) | (1 << 11);
const ST: &[u8] = b"\x1b\\";

#[cfg(test)]
mod tests;

impl Terminal {
    pub(crate) fn at_ground(&self) -> bool {
        let mut ground = false;
        // SAFETY: DATA_VT_GROUND (38) writes a bool; the terminal is live and locked.
        let result = unsafe {
            ghostty_terminal_get(self.handle.as_ptr(), 38, ptr::from_mut(&mut ground).cast())
        };
        result == SUCCESS && ground
    }

    pub(crate) fn restore_bytes(
        &mut self,
        status: Option<&ProgramStatus>,
    ) -> Result<Vec<u8>, RestoreError> {
        let mut bytes = self.format_restore()?;
        // The selected cell can leave text and styling in the receiving VT.
        // Clean its line before replay without carrying over the cursor position.
        bytes.extend_from_slice(b"\x1b[0m\r\x1b[2K");
        let (style, blinking) = self.restore_cursor().map_err(|_| RestoreError::Engine)?;
        // DECSCUSR also overrides mode 12, so encode both style and blink.
        let steady = match style {
            0 => 6,     // bar
            1 | 3 => 2, // block (hollow is a host override, not a DECSCUSR style)
            2 => 4,     // underline
            _ => return Err(RestoreError::Engine),
        };
        bytes.extend_from_slice(&[0x1b, b'[', b'0' + steady - u8::from(blinking), b' ', b'q']);
        if let Some(title) = self.title().filter(|title| !title.is_empty()) {
            let prefix = b"\x1b]2;";
            check_room(&bytes, prefix.len() + title.len() + ST.len())?;
            bytes.extend_from_slice(prefix);
            bytes.extend_from_slice(title.as_bytes());
            bytes.extend_from_slice(ST);
        }
        if let Some(status) = status {
            append_status(&mut bytes, status)?;
        }
        (bytes.len() <= MAX_RESTORE)
            .then_some(bytes)
            .ok_or(RestoreError::TooLarge)
    }

    fn format_restore(&self) -> Result<Vec<u8>, RestoreError> {
        let cell = self.grid_ref_at(ACTIVE, 0, 0).ok_or(RestoreError::Engine)?;
        let selection = Selection {
            start: cell,
            end: cell,
            rectangle: false,
        };
        // Modes, keyboard, kitty keyboard, charsets. In particular, don't
        // constrain history replay to the program's final scrolling region.
        // Kitty flags are only captured for the current screen and stack
        // level: neither the inactive primary screen nor lower stack levels
        // are restored.
        // SAFETY: the fresh non-tracked ref remains valid: no terminal mutation
        // between taking it and formatting, and the formatter drops before any write.
        let f = unsafe {
            let mut f = Formatter::new(self.handle.as_ptr())?;
            f.set(1, &VT)?; // EMIT
            f.set(4, &selection)?; // SELECTION
            f.set(5, &EXTRAS)?; // EXTRAS
            f
        };
        f.format(MAX_RESTORE, 256)
    }
}

fn check_room(bytes: &[u8], additional: usize) -> Result<(), RestoreError> {
    (bytes.len().saturating_add(additional) <= MAX_RESTORE)
        .then_some(())
        .ok_or(RestoreError::TooLarge)
}

fn append_status(bytes: &mut Vec<u8>, status: &ProgramStatus) -> Result<(), RestoreError> {
    let state = match status.state {
        0 => "idle",
        1 => "working",
        2 => "done",
        3 => "blocked",
        4 => "error",
        _ => return Ok(()), // Clear removes the root status; there is nothing to save.
    };
    bytes.extend_from_slice(b"\x1b]7501;state=");
    bytes.extend_from_slice(state.as_bytes());
    if !status.app.is_empty() {
        // The engine validated this protocol field before delivering it.
        let prefix = b":app=";
        check_room(bytes, prefix.len() + status.app.len() + ST.len())?;
        bytes.extend_from_slice(prefix);
        bytes.extend_from_slice(status.app.as_bytes());
    }
    let kind = match (status.state, status.kind) {
        (3, 1) => Some("permission"),
        (3, 2) => Some("question"),
        (3, 3) => Some("auth"),
        _ => None,
    };
    if let Some(kind) = kind {
        bytes.extend_from_slice(b":kind=");
        bytes.extend_from_slice(kind.as_bytes());
    }
    if matches!(status.state, 1 | 3) && (0..=100).contains(&status.progress) {
        write!(bytes, ":progress={}", status.progress).map_err(|_| RestoreError::Engine)?;
    }
    if !status.message.is_empty() {
        let prefix = b":msg=";
        let encoded_len = status.message.len().div_ceil(3).saturating_mul(4);
        check_room(bytes, encoded_len.saturating_add(prefix.len() + ST.len()))?;
        bytes.extend_from_slice(prefix);
        append_base64(bytes, status.message.as_bytes());
    }
    check_room(bytes, ST.len())?;
    bytes.extend_from_slice(ST);
    Ok(())
}

fn append_base64(out: &mut Vec<u8>, bytes: &[u8]) {
    const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    for chunk in bytes.chunks(3) {
        let a = chunk[0];
        let b = chunk.get(1).copied().unwrap_or(0);
        let c = chunk.get(2).copied().unwrap_or(0);
        out.extend_from_slice(&[
            B64[usize::from(a >> 2)],
            B64[usize::from((a & 3) << 4 | b >> 4)],
            if chunk.len() > 1 {
                B64[usize::from((b & 15) << 2 | c >> 6)]
            } else {
                b'='
            },
            if chunk.len() > 2 {
                B64[usize::from(c & 63)]
            } else {
                b'='
            },
        ]);
    }
}

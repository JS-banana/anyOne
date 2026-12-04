//! libghostty-vt 1.0.2 keyboard ABI (key/event.h, key/encoder.h).
use super::{Handle, OUT_OF_SPACE, SUCCESS, Terminal, Writer, ghostty_terminal_get};
use crate::ffi::{
    ANYONE_MOD_LEFT_OPTION, ANYONE_MOD_OPTION, ANYONE_MOD_RIGHT_OPTION, AnyoneOptionAsAlt,
    OPTION_MODS, anyone_option_maps_to_alt,
};
use std::ffi::{c_int, c_void};
use std::ptr;

pub(crate) const KEY_TEXT_LIMIT: usize = 64;
// Associated text can expand to decimal code points in a Kitty sequence.
// Four bytes of output per input byte plus the key and modifier fields fit.
pub(crate) const KEY_RESERVATION: usize = 512;
pub(crate) const PASTE_FRAMING: usize = 12; // CSI 200~ and CSI 201~

pub(crate) enum PasteError {
    Unsafe,
    Engine,
}

#[repr(C)]
pub(super) struct ModeConfig {
    pub(super) mode: u16,
    pub(super) value: bool,
}

#[repr(C)]
struct MimeReader {
    read: unsafe extern "C" fn(*mut c_void, Bytes, Writer) -> bool,
    userdata: *mut c_void,
}

#[repr(C)]
struct Paste {
    size: usize,
    location: c_int,
    source: c_int,
    mimes: *const Bytes,
    mimes_len: usize,
    reader: MimeReader,
    allow_unsafe: bool,
}

pub struct KeyEvent {
    pub action: u32,
    pub key_code: u16,
    pub modifiers: u16,
    pub text: String,
    pub unmodified: String,
    pub composing: bool,
}

impl KeyEvent {
    pub fn resets_view(&self) -> bool {
        // HIToolbox modifier keys (including Caps Lock and Fn); releases
        // may be synthesized by the view on focus loss.
        self.action != 0 && !matches!(self.key_code, 0x36..=0x3f)
    }
}

#[repr(C)]
struct Bytes {
    ptr: *const u8,
    len: usize,
}

impl From<&[u8]> for Bytes {
    fn from(bytes: &[u8]) -> Self {
        Self {
            ptr: bytes.as_ptr(),
            len: bytes.len(),
        }
    }
}

unsafe extern "C" {
    fn ghostty_key_encoder_new(allocator: *const c_void, out: *mut Handle) -> c_int;
    fn ghostty_key_encoder_free(encoder: Handle);
    fn ghostty_key_encoder_set_from_terminal(encoder: Handle, terminal: Handle) -> c_int;
    fn ghostty_key_encoder_set(encoder: Handle, option: c_int, value: *const c_void) -> c_int;
    fn ghostty_key_encoder_encode(
        encoder: Handle,
        event: Handle,
        buf: *mut u8,
        len: usize,
        written: *mut usize,
    ) -> c_int;
    fn ghostty_key_event_new(allocator: *const c_void, out: *mut Handle) -> c_int;
    fn ghostty_key_event_free(event: Handle);
    fn ghostty_key_event_set_action(event: Handle, action: c_int) -> c_int;
    fn ghostty_key_event_set_key(event: Handle, key: c_int) -> c_int;
    fn ghostty_key_event_set_mods(event: Handle, mods: u16) -> c_int;
    fn ghostty_key_event_set_consumed_mods(event: Handle, mods: u16) -> c_int;
    fn ghostty_key_event_set_composing(event: Handle, composing: bool) -> c_int;
    fn ghostty_key_event_set_utf8(event: Handle, text: Bytes) -> c_int;
    fn ghostty_key_event_set_unshifted_codepoint(event: Handle, codepoint: u32) -> c_int;
    fn ghostty_focus_encode(focus: c_int, buf: *mut u8, len: usize, written: *mut usize) -> c_int;
    fn ghostty_terminal_paste(terminal: Handle, paste: *const Paste, pasted: *mut bool) -> c_int;
}

impl Terminal {
    pub(super) fn mode(&self, mode: u16) -> bool {
        let mut config = ModeConfig { mode, value: false };
        // SAFETY: live terminal and exact in/out type for DATA_MODE (37).
        let status = unsafe {
            ghostty_terminal_get(self.handle.as_ptr(), 37, ptr::from_mut(&mut config).cast())
        };
        status == SUCCESS && config.value
    }

    pub(crate) fn focus(&self, focused: bool) -> Option<Vec<u8>> {
        if !self.mode(1004) {
            return Some(Vec::new());
        }
        let mut buf = [0; 3];
        let mut written = 0;
        // SAFETY: the output buffer and out parameter are writable for encoding.
        unsafe {
            // GAINED=0, LOST=1 (focus.h).
            (ghostty_focus_encode(
                c_int::from(!focused),
                buf.as_mut_ptr(),
                buf.len(),
                &mut written,
            ) == SUCCESS)
                .then(|| buf[..written].to_vec())
        }
    }

    pub(crate) fn paste(&mut self, text: &[u8], allow_unsafe: bool) -> Result<Vec<u8>, PasteError> {
        // Ghostty rejects a bracketed-paste terminator, but normally strips
        // other ESC bytes silently. The host requires confirmation for any ESC.
        if !allow_unsafe && text.contains(&0x1b) {
            return Err(PasteError::Unsafe);
        }
        const REJECTED: c_int = -7;
        let mime = (&b"text/plain"[..]).into();
        let mut bytes = Bytes::from(text);
        let paste = Paste {
            size: size_of::<Paste>(),
            location: 0, // standard clipboard
            source: 0,   // clipboard paste (no clipboard_read callback installed)
            mimes: &mime,
            mimes_len: 1,
            reader: MimeReader {
                read: read_paste,
                userdata: ptr::from_mut(&mut bytes).cast(),
            },
            allow_unsafe,
        };
        self.receiver().paste_output = Some(Vec::new());
        // SAFETY: all request data outlives this synchronous call. The two callbacks
        // only copy data; neither calls back into the terminal.
        let result =
            unsafe { ghostty_terminal_paste(self.handle.as_ptr(), &paste, ptr::null_mut()) };
        let output = self.receiver().paste_output.take().unwrap();
        match result {
            SUCCESS => Ok(output),
            REJECTED => Err(PasteError::Unsafe),
            _ => Err(PasteError::Engine),
        }
    }
}

unsafe extern "C" fn read_paste(userdata: *mut c_void, _: Bytes, writer: Writer) -> bool {
    // SAFETY: Terminal::paste lends its initialized Bytes as userdata
    // for the full synchronous call.
    let bytes = unsafe { &*userdata.cast::<Bytes>() };
    // SAFETY: Ghostty supplies a live writer and context for this callback;
    // the nonempty borrowed slice in Bytes is live for the write.
    bytes.len == 0 || unsafe { (writer.write)(writer.userdata, bytes.ptr, bytes.len) }
}

// Owned and reused by the IO driver, never accessed by rendering or the caller.
pub(crate) struct KeyEncoder {
    encoder: Handle,
    event: Handle,
}

impl KeyEncoder {
    pub fn new() -> Option<Self> {
        let mut key = Self {
            encoder: ptr::null_mut(),
            event: ptr::null_mut(),
        };
        // SAFETY: the default allocator accepts NULL and both outs are writable.
        // Drop frees either successfully initialized handle even on partial failure.
        unsafe {
            if ghostty_key_encoder_new(ptr::null(), &mut key.encoder) != SUCCESS
                || ghostty_key_event_new(ptr::null(), &mut key.event) != SUCCESS
            {
                return None;
            }
        }
        Some(key)
    }

    pub fn key(
        &mut self,
        terminal: &Terminal,
        key: &KeyEvent,
        policy: AnyoneOptionAsAlt,
    ) -> Option<Vec<u8>> {
        // For the Option key itself decide using its physical side, even on
        // release when macOS no longer includes that side in the flags.
        let policy_mods = match key.key_code {
            0x3a => ANYONE_MOD_OPTION | ANYONE_MOD_LEFT_OPTION,
            0x3d => ANYONE_MOD_OPTION | ANYONE_MOD_RIGHT_OPTION,
            _ => key.modifiers,
        };
        let alt = anyone_option_maps_to_alt(policy as u32, policy_mods);
        if !alt && matches!(key.key_code, 0x3a | 0x3d) {
            return Some(Vec::new());
        }
        let mods = key.modifiers
            & !(if alt {
                ANYONE_MOD_LEFT_OPTION
            } else {
                OPTION_MODS
            });
        let unshifted = key
            .unmodified
            .chars()
            .next()
            .filter(|&c| !c.is_control() && !('\u{f700}'..='\u{f8ff}').contains(&c));
        // Shift can change layout text or cancel Caps Lock's capitalization,
        // leaving a lowercase key equal to its unmodified text. This exception
        // applies only to letters with an uppercase form, not Shift+Space.
        // Control, Command and Option-as-Alt are never consumed.
        const SHIFT: u16 = 1 << 0; // GHOSTTY_MODS_SHIFT
        const CAPS_LOCK: u16 = 1 << 4; // GHOSTTY_MODS_CAPS_LOCK
        let cancels_caps = key.modifiers & CAPS_LOCK != 0
            && unshifted
                .is_some_and(|c| c.is_lowercase() && c.to_uppercase().any(|upper| upper != c));
        let consumed = if unshifted.is_some()
            && !key.text.is_empty()
            && (key.text != key.unmodified || cancels_caps)
        {
            key.modifiers & SHIFT
        } else {
            0
        };
        self.encode(
            terminal,
            key.action,
            physical_key(key.key_code),
            mods,
            consumed,
            key.text.as_bytes(),
            unshifted.map_or(0, u32::from),
            key.composing,
        )
    }

    pub fn text(&mut self, terminal: &Terminal, text: &[u8]) -> Option<Vec<u8>> {
        // PRESS, UNIDENTIFIED, no modifiers or unshifted code point: the
        // encoder sees the whole IME commit, not a physical keystroke.
        self.encode(terminal, 1, 0, 0, 0, text, 0, false)
    }

    #[allow(clippy::too_many_arguments)]
    fn encode(
        &mut self,
        terminal: &Terminal,
        action: u32,
        physical: c_int,
        mods: u16,
        consumed: u16,
        text: &[u8],
        unshifted: u32,
        composing: bool,
    ) -> Option<Vec<u8>> {
        const OPTION_AS_ALT: c_int = 7;
        // `key` has already selected which Options actually reach Ghostty.
        let option_as_alt = c_int::from(mods & ANYONE_MOD_OPTION != 0);
        let mut buf = [0; KEY_RESERVATION];
        let mut written = 0;
        let (encoder, event) = (self.encoder, self.event);
        // SAFETY: live exclusive handles; the mailbox validated action and text.
        // Clear the borrowed UTF-8 before the caller can drop it. C copies the option.
        unsafe {
            if ghostty_key_encoder_set_from_terminal(encoder, terminal.handle.as_ptr()) != SUCCESS
                || ghostty_key_encoder_set(
                    encoder,
                    OPTION_AS_ALT,
                    ptr::from_ref(&option_as_alt).cast(),
                ) != SUCCESS
                || ghostty_key_event_set_action(event, action as c_int) != SUCCESS
                || ghostty_key_event_set_key(event, physical) != SUCCESS
                || ghostty_key_event_set_mods(event, mods) != SUCCESS
                || ghostty_key_event_set_consumed_mods(event, consumed) != SUCCESS
                || ghostty_key_event_set_unshifted_codepoint(event, unshifted) != SUCCESS
                || ghostty_key_event_set_composing(event, composing) != SUCCESS
                || ghostty_key_event_set_utf8(event, text.into()) != SUCCESS
            {
                return None;
            }
            let result = ghostty_key_encoder_encode(
                encoder,
                event,
                buf.as_mut_ptr(),
                buf.len(),
                &mut written,
            );
            let output = match result {
                SUCCESS => buf.get(..written).map(<[u8]>::to_vec),
                OUT_OF_SPACE => {
                    let mut buf = vec![0; written];
                    let result = ghostty_key_encoder_encode(
                        encoder,
                        event,
                        buf.as_mut_ptr(),
                        buf.len(),
                        &mut written,
                    );
                    buf.truncate(written);
                    (result == SUCCESS).then_some(buf)
                }
                _ => None,
            };
            ghostty_key_event_set_utf8(event, (&[][..]).into());
            output
        }
    }
}

impl Drop for KeyEncoder {
    fn drop(&mut self) {
        // SAFETY: sole owner; both destructors accept NULL.
        unsafe {
            ghostty_key_event_free(self.event);
            ghostty_key_encoder_free(self.encoder);
        }
    }
}

// Apple HIToolbox/Events.h virtual key codes → GhosttyKey in key/event.h.
// This is layout independent; the event separately carries layout-dependent text.
fn physical_key(code: u16) -> c_int {
    match code {
        0x00 => 20,                                   // A
        0x0B => 21,                                   // B
        0x08 => 22,                                   // C
        0x02 => 23,                                   // D
        0x0E => 24,                                   // E
        0x03 => 25,                                   // F
        0x05 => 26,                                   // G
        0x04 => 27,                                   // H
        0x22 => 28,                                   // I
        0x26 => 29,                                   // J
        0x28 => 30,                                   // K
        0x25 => 31,                                   // L
        0x2E => 32,                                   // M
        0x2D => 33,                                   // N
        0x1F => 34,                                   // O
        0x23 => 35,                                   // P
        0x0C => 36,                                   // Q
        0x0F => 37,                                   // R
        0x01 => 38,                                   // S
        0x11 => 39,                                   // T
        0x20 => 40,                                   // U
        0x09 => 41,                                   // V
        0x0D => 42,                                   // W
        0x07 => 43,                                   // X
        0x10 => 44,                                   // Y
        0x06 => 45,                                   // Z
        0x1D => 6,                                    // 0
        0x12 => 7,                                    // 1
        0x13 => 8,                                    // 2
        0x14 => 9,                                    // 3
        0x15 => 10,                                   // 4
        0x17 => 11,                                   // 5
        0x16 => 12,                                   // 6
        0x1A => 13,                                   // 7
        0x1C => 14,                                   // 8
        0x19 => 15,                                   // 9
        0x32 => 1,                                    // Backquote
        0x2A => 2,                                    // Backslash
        0x21 => 3,                                    // Bracket left
        0x1E => 4,                                    // Bracket right
        0x2B => 5,                                    // Comma
        0x18 => 16,                                   // Equal
        0x0A => 17,                                   // ISO Section
        0x5E => 18,                                   // JIS Underscore
        0x5D => 19,                                   // JIS Yen
        0x1B => 46,                                   // Minus
        0x2F => 47,                                   // Period
        0x27 => 48,                                   // Quote
        0x29 => 49,                                   // Semicolon
        0x2C => 50,                                   // Slash
        0x7A => 121,                                  // F1
        0x78 => 122,                                  // F2
        0x63 => 123,                                  // F3
        0x76 => 124,                                  // F4
        0x60 => 125,                                  // F5
        0x61 => 126,                                  // F6
        0x62 => 127,                                  // F7
        0x64 => 128,                                  // F8
        0x65 => 129,                                  // F9
        0x6D => 130,                                  // F10
        0x67 => 131,                                  // F11
        0x6F => 132,                                  // F12
        0x69 => 133,                                  // F13
        0x6B => 134,                                  // F14
        0x71 => 135,                                  // F15
        0x6A => 136,                                  // F16
        0x40 => 137,                                  // F17
        0x4F => 138,                                  // F18
        0x50 => 139,                                  // F19
        0x5A => 140,                                  // F20
        0x75 => 68,                                   // Forward Delete
        0x77 => 69,                                   // End
        0x72 => 72,                                   // PC Insert uses the Mac Help key code
        0x73 => 71,                                   // Home
        0x79 => 73,                                   // Page Down
        0x74 => 74,                                   // Page Up
        0x7D => 75,                                   // Down
        0x7B => 76,                                   // Left
        0x7C => 77,                                   // Right
        0x7E => 78,                                   // Up
        0x24 => 58,                                   // Return
        0x30 => 64,                                   // Tab
        0x35 => 120,                                  // Escape
        0x33 => 53,                                   // Backspace
        0x31 => 63,                                   // Space
        0x52..=0x59 => 80 + c_int::from(code - 0x52), // Keypad 0–7
        0x5B => 88,                                   // Keypad 8
        0x5C => 89,                                   // Keypad 9
        0x45 => 90,                                   // Keypad Add
        0x47 => 79,                                   // Keypad Clear / Num Lock
        0x5F => 94,                                   // JIS Keypad Comma
        0x41 => 95,                                   // Keypad Decimal
        0x4B => 96,                                   // Keypad Divide
        0x4C => 97,                                   // Keypad Enter
        0x51 => 98,                                   // Keypad Equal
        0x43 => 104,                                  // Keypad Multiply
        0x4E => 107,                                  // Keypad Subtract
        0x3A => 51,                                   // Left Option
        0x3D => 52,                                   // Right Option
        0x39 => 54,                                   // Caps Lock
        0x3B => 56,                                   // Left Control
        0x3E => 57,                                   // Right Control
        0x37 => 59,                                   // Left Command
        0x36 => 60,                                   // Right Command
        0x38 => 61,                                   // Left Shift
        0x3C => 62,                                   // Right Shift
        0x3F => 146,                                  // Fn
        _ => 0,                                       // Unidentified
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use AnyoneOptionAsAlt::*;

    #[test]
    fn option_policy_encodes_both_device_sides_and_preserves_native_text() {
        let mut encoder = KeyEncoder::new().unwrap();
        let mut terminal = Terminal::new(80, 24).unwrap();
        // Also exercise enhanced modes: a native Option must never leave an
        // Alt modifier in a Kitty or modifyOtherKeys payload.
        for mode in [b"".as_slice(), b"\x1b[>5u\x1b[>4;2m"] {
            terminal.write(mode);
            let plain = KeyEvent {
                action: 1,
                key_code: 5,
                modifiers: 0,
                text: "g".into(),
                unmodified: "g".into(),
                composing: false,
            };
            let normal = encoder.key(&terminal, &plain, AnyoneAltNone).unwrap();
            let native_text = KeyEvent {
                text: "©".into(),
                ..plain
            };
            let native = encoder.key(&terminal, &native_text, AnyoneAltNone).unwrap();
            assert_eq!(native, "©".as_bytes());
            for side in [ANYONE_MOD_LEFT_OPTION, ANYONE_MOD_RIGHT_OPTION] {
                let mods = ANYONE_MOD_OPTION | side;
                let mapped = KeyEvent {
                    modifiers: mods,
                    text: "g".into(),
                    unmodified: "g".into(),
                    ..native_text
                };
                let alt = encoder.key(&terminal, &mapped, AnyoneAltBoth).unwrap();
                assert_ne!(alt, normal);
                if mode.is_empty() {
                    assert_eq!(alt, b"\x1bg");
                }
                for (policy, uses_alt) in [
                    (AnyoneAltBoth, true),
                    (AnyoneAltNone, false),
                    (AnyoneAltLeft, side == ANYONE_MOD_LEFT_OPTION),
                    (AnyoneAltRight, side == ANYONE_MOD_RIGHT_OPTION),
                ] {
                    assert_eq!(anyone_option_maps_to_alt(policy as u32, mods), uses_alt);
                    let key = KeyEvent {
                        text: if uses_alt { "g" } else { "©" }.into(),
                        unmodified: "g".into(),
                        ..mapped
                    };
                    assert_eq!(
                        encoder.key(&terminal, &key, policy).unwrap(),
                        if uses_alt { &alt } else { &native }.as_slice()
                    );
                }
            }
        }
    }

    #[test]
    fn ime_commit_encodes_without_raw_fallback() {
        let mut terminal = Terminal::new(8, 2).unwrap();
        let mut encoder = KeyEncoder::new().unwrap();
        // Force retry past the stack buffer as well as checking non-ASCII.
        let text = "中文 e\u{301} 🧑🏽‍🚀".repeat(30);
        for flag in 0..=31 {
            terminal.write(format!("\x1b[={flag}u").as_bytes());
            assert_eq!(
                encoder.text(&terminal, text.as_bytes()).unwrap(),
                text.as_bytes(),
                "flags={flag}"
            );
        }
    }

    #[test]
    fn maps_mac_virtual_keys_to_ghostty_physical_keys() {
        // Assert ordered groups independently of the match arms, using the
        // enum bases from key/event.h and Apple's kVK_* codes in Events.h.
        let groups: &[(c_int, &[u16])] = &[
            (
                20,
                &[
                    0, 11, 8, 2, 14, 3, 5, 4, 34, 38, 40, 37, 46, 45, 31, 35, 12, 15, 1, 17, 32, 9,
                    13, 7, 16, 6,
                ],
            ),
            (6, &[29, 18, 19, 20, 21, 23, 22, 26, 28, 25]),
            (1, &[50, 42, 33, 30, 43]),
            (16, &[24, 10, 94, 93]),
            (46, &[27, 47, 39, 41, 44]),
            (
                121,
                &[
                    122, 120, 99, 118, 96, 97, 98, 100, 101, 109, 103, 111, 105, 107, 113, 106, 64,
                    79, 80, 90,
                ],
            ),
            (75, &[125, 123, 124, 126]),
            (80, &[82, 83, 84, 85, 86, 87, 88, 89, 91, 92, 69]),
            (94, &[95, 65, 75, 76, 81]),
            (51, &[58, 61, 51, 57]),
            (56, &[59, 62, 36, 55, 54, 56, 60, 49, 48]),
            (68, &[117, 119]),
            (71, &[115, 114, 121, 116]),
            (79, &[71]),
            (104, &[67]),
            (107, &[78]),
            (120, &[53]),
            (146, &[63]),
        ];
        for (base, codes) in groups {
            for (i, &code) in codes.iter().enumerate() {
                assert_eq!(physical_key(code), base + i as c_int, "keycode {code:#x}");
            }
        }
        assert_eq!(physical_key(u16::MAX), 0);
        assert_eq!(physical_key(0x34), 0);
    }
}

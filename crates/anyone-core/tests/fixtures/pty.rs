pub const CLAUDE2: &[u8] = include_bytes!("claude2.pty.bin");
pub const CLAUDE4: &[u8] = include_bytes!("claude4.pty.bin");
pub const CODEX2: &[u8] = include_bytes!("codex2.pty.bin");
pub const AGY2: &[u8] = include_bytes!("agy2.pty.bin");
pub const PI1: &[u8] = include_bytes!("pi1.pty.bin");

pub const FIXTURES: [(&str, &[u8]); 5] = [
    ("claude2", CLAUDE2),
    ("claude4", CLAUDE4),
    ("codex2", CODEX2),
    ("agy2", AGY2),
    ("pi1", PI1),
];

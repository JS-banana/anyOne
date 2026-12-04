use super::{AgentKind, MAX_TRANSCRIPT_LINE, open_transcript};
use serde_json::Value;
use std::ffi::c_void;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::ptr;

const SCAN_LIMIT: u64 = 4 * 1024 * 1024;
const TITLE_LIMIT: usize = 200;

#[derive(Default)]
struct Cursor {
    file: Option<(u64, u64)>,
    offset: u64,
}

/// Keep one scanner per session. Scan only on a background thread, and stop
/// calling after a title is returned or the session's byte budget is exhausted.
#[derive(Default)]
pub struct TitleScan {
    cursor: Cursor,
    scanned: u64,
    line: Vec<u8>,
    skipping_line: bool,
    finished: bool,
}

impl TitleScan {
    pub fn is_finished(&self) -> bool {
        self.finished
    }

    /// Return a title once, when there is a complete qualifying line.
    /// Missing, unreadable and malformed transcripts are silently skipped.
    pub fn read(&mut self, kind: AgentKind, path: &Path) -> Option<String> {
        if self.finished || kind == AgentKind::Shell {
            return None;
        }
        let mut file = open_transcript(path)?;
        let metadata = file.metadata().ok()?;
        let identity = (metadata.dev(), metadata.ino());
        if self.cursor.file != Some(identity) || metadata.len() < self.cursor.offset {
            self.cursor = Cursor {
                file: Some(identity),
                offset: 0,
            };
            self.line.clear();
            self.skipping_line = false;
        }
        file.seek(SeekFrom::Start(self.cursor.offset)).ok()?;
        let mut reader = BufReader::new(file.take(SCAN_LIMIT - self.scanned));
        let title = loop {
            let bytes = match reader.fill_buf() {
                Ok([]) => break None,
                Ok(bytes) => bytes,
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => break None,
            };
            let newline = bytes.iter().position(|&b| b == b'\n');
            let end = newline.unwrap_or(bytes.len());
            if !self.skipping_line {
                if self.line.len() + end <= MAX_TRANSCRIPT_LINE {
                    self.line.extend_from_slice(&bytes[..end]);
                } else {
                    // Discard the remainder of this line, even across calls.
                    self.line.clear();
                    self.skipping_line = true;
                }
            }
            let consumed = end + usize::from(newline.is_some());
            reader.consume(consumed);
            self.cursor.offset += consumed as u64;
            self.scanned += consumed as u64;
            if newline.is_some() {
                let title = (!self.skipping_line)
                    .then(|| parse_title(kind, &self.line))
                    .flatten();
                self.line.clear();
                self.skipping_line = false;
                if title.is_some() {
                    break title;
                }
            }
        };
        if title.is_some() || self.scanned == SCAN_LIMIT {
            self.finished = true;
            self.line = Vec::new();
        }
        title
    }
}

fn parse_title(kind: AgentKind, line: &[u8]) -> Option<String> {
    let record: Value = serde_json::from_slice(line).ok()?;
    let text = match (kind, record["type"].as_str()?) {
        (AgentKind::Claude, "user") => claude_text(&record)?,
        (AgentKind::Codex, "response_item") => {
            let payload = &record["payload"];
            if payload["type"].as_str()? != "message" || payload["role"].as_str()? != "user" {
                return None;
            }
            text_blocks(&payload["content"], "input_text")
                .filter(|text| codex_prompt(text))
                .collect::<Vec<_>>()
                .join(" ")
        }
        (AgentKind::Codex, "event_msg")
            if record["payload"]["type"].as_str()? == "user_message" =>
        {
            let text = record["payload"]["message"].as_str()?;
            if !codex_prompt(text) {
                return None;
            }
            text.to_owned()
        }
        (AgentKind::Agy, "USER_INPUT") if record["source"].as_str()? == "USER_EXPLICIT" => {
            let text = record["content"].as_str()?;
            match text.split_once("<USER_REQUEST>") {
                Some((_, request)) => request.split_once("</USER_REQUEST>")?.0,
                None => text,
            }
            .to_owned()
        }
        (AgentKind::Pi, "message") if record["message"]["role"].as_str()? == "user" => {
            text_blocks(&record["message"]["content"], "text")
                .collect::<Vec<_>>()
                .join(" ")
        }
        _ => return None,
    };
    cleaned_title(&text)
}

fn text_blocks<'a>(content: &'a Value, block_type: &'static str) -> impl Iterator<Item = &'a str> {
    content
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(move |block| {
            if block["type"].as_str()? == block_type {
                block["text"].as_str()
            } else {
                None
            }
        })
}

fn claude_text(record: &Value) -> Option<String> {
    let content = &record["message"]["content"];
    let legacy = record.get("origin").is_none();
    if legacy {
        if record["isMeta"].as_bool() == Some(true)
            || record["isCompactSummary"].as_bool() == Some(true)
            || content.as_array().is_some_and(|blocks| {
                blocks
                    .iter()
                    .any(|block| block["type"].as_str() == Some("tool_result"))
            })
        {
            return None;
        }
    } else if record["origin"]["kind"].as_str()? != "human" {
        return None;
    }
    let text = content.as_str().map_or_else(
        || text_blocks(content, "text").collect::<Vec<_>>().join(" "),
        str::to_owned,
    );
    let text = without_reminders(&text);
    if legacy
        && starts_with_any(
            &text,
            &["<command-name>", "<local-command-", "<task-notification>"],
        )
    {
        return None;
    }
    Some(text)
}

fn without_reminders(mut text: &str) -> String {
    let mut result = String::new();
    while let Some((before, reminder)) = text.split_once("<system-reminder>") {
        result.push_str(before);
        let Some((_, rest)) = reminder.split_once("</system-reminder>") else {
            return result;
        };
        text = rest;
    }
    result.push_str(text);
    result
}

fn codex_prompt(text: &str) -> bool {
    !starts_with_any(
        text,
        &[
            "# AGENTS.md instructions",
            "<environment_context>",
            "<user_instructions>",
        ],
    )
}

fn starts_with_any(text: &str, prefixes: &[&str]) -> bool {
    let text = text.trim_start();
    prefixes.iter().any(|prefix| text.starts_with(prefix))
}

pub(crate) fn cleaned_title(text: &str) -> Option<String> {
    let mut cleaned = String::new();
    let mut space = false;
    for c in text.chars() {
        if c.is_whitespace() {
            space = !cleaned.is_empty();
        } else if crate::text::is_display_char(c) && c != '\u{061c}' {
            // Preserve the VT filter exactly; transcript titles also strip ALM.
            if space {
                cleaned.push(' ');
                space = false;
            }
            cleaned.push(c);
        }
    }
    if let Some((end, _)) = cleaned.char_indices().nth(TITLE_LIMIT) {
        let boundary = composed_boundary(&cleaned, end)?;
        cleaned.truncate(cleaned[..boundary].trim_end().len());
    }
    (!cleaned.is_empty()).then_some(cleaned)
}

// Use the system's Unicode segmentation without a new Cargo dependency.
#[repr(C)]
struct CFRange {
    location: isize,
    length: isize,
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFStringCreateWithCharacters(
        allocator: *const c_void,
        chars: *const u16,
        len: isize,
    ) -> *const c_void;
    fn CFStringGetRangeOfComposedCharactersAtIndex(string: *const c_void, index: isize) -> CFRange;
    fn CFRelease(object: *const c_void);
}

fn composed_boundary(text: &str, cut: usize) -> Option<usize> {
    let units: Vec<u16> = text.encode_utf16().collect();
    let index = text[..cut].encode_utf16().count();
    // SAFETY: CF copies this live UTF-16 slice; null selects the default allocator.
    let string =
        unsafe { CFStringCreateWithCharacters(ptr::null(), units.as_ptr(), units.len() as isize) };
    if string.is_null() {
        return None;
    }
    // SAFETY: string owns a live CFString and index points to the first
    // excluded scalar within it. Balance the one owned reference immediately.
    let range = unsafe {
        let range = CFStringGetRangeOfComposedCharactersAtIndex(string, index as isize);
        CFRelease(string);
        range
    };
    let mut remaining = usize::try_from(range.location).ok()?;
    text.char_indices().find_map(|(offset, c)| {
        if remaining == 0 {
            Some(offset)
        } else {
            remaining = remaining.saturating_sub(c.len_utf16());
            None
        }
    })
}

//! One in-memory subscription per workspace. Only explicitly attributed
//! public items cross the ABI; raw response, context and reasoning rows do not.
use super::{
    Call, Event, Events, Observer, SCAN_INTERVAL,
    rollout::{self, Link, Turn},
};
use crate::{
    agents::{
        self,
        lines::{LineEvent, Lines},
    },
    state::transcripts,
    text::is_display_char,
};
use serde_json::Value;
use std::{
    collections::VecDeque,
    ops::ControlFlow,
    time::{Duration, Instant},
};

mod agy;
pub(super) use agy::AgyLog;

const MAX_ITEMS: usize = 200;
const MAX_TEXT: usize = 8192;
const MAX_TOTAL: usize = 128 * 1024;
const LINE_LIMIT: usize = 256 * 1024;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TimelineStatus {
    Waiting,
    Reading,
    Complete,
    Incomplete,
    Unavailable,
    Conflict,
    Replaced,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TimelineKind {
    Task,
    Message,
    Command,
    Reply,
    Files,
    Tool,
}

pub struct TimelineItem {
    pub sequence: u64,
    pub kind: TimelineKind,
    pub text: String,
    pub exit_code: Option<i32>,
    pub succeeded: Option<bool>,
}

pub struct TimelineSnapshot<'a> {
    pub id: u64,
    pub subscription: u64,
    pub status: TimelineStatus,
    pub model: Option<&'a str>,
    pub effort: Option<&'a str>,
    pub tokens: Option<u64>,
    pub omitted: u64,
    pub items: &'a VecDeque<TimelineItem>,
}

#[derive(Default)]
struct Content {
    context: bool,
    task: bool,
    model: Option<String>,
    effort: Option<String>,
    tokens: Option<u64>,
    sequence: u64,
    omitted: u64,
    bytes: usize,
    items: VecDeque<TimelineItem>,
}

fn display_text(text: &str, limit: usize) -> String {
    let mut out = String::new();
    for ch in text
        .chars()
        .filter(|&c| (is_display_char(c) && c != '\u{061c}') || matches!(c, '\n' | '\t'))
    {
        if out.len() + ch.len_utf8() > limit {
            while out.len() + '…'.len_utf8() > limit && !out.is_empty() {
                out.pop();
            }
            out.push('…');
            break;
        }
        out.push(ch);
    }
    out
}

fn message(item: &Value) -> String {
    item["content"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|part| matches!(part["type"].as_str(), Some("text" | "Text")))
        .filter_map(|part| part["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

impl Content {
    fn push(
        &mut self,
        kind: TimelineKind,
        text: &str,
        exit_code: Option<i32>,
        succeeded: Option<bool>,
    ) {
        let text = display_text(text.trim(), MAX_TEXT);
        if text.is_empty() {
            return;
        }
        self.sequence += 1;
        self.bytes += text.len();
        self.items.push_back(TimelineItem {
            sequence: self.sequence,
            kind,
            text,
            exit_code,
            succeeded,
        });
        while self.items.len() > MAX_ITEMS || self.bytes > MAX_TOTAL {
            let Some(old) = self.items.pop_front() else {
                break;
            };
            self.bytes -= old.text.len();
            self.omitted += 1;
        }
    }

    // Only describe public, completed items. A file operation reports its
    // paths, never patch contents. MCP inputs and results stay private.
    fn tool(&mut self, item: &Value) {
        use TimelineKind::*;
        let success = match item["status"].as_str() {
            Some("completed") => Some(true),
            Some("failed" | "declined") => Some(false),
            _ => None,
        };
        match item["type"].as_str() {
            Some("CommandExecution") => {
                let command = item["command"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(" ");
                let output = item["aggregated_output"].as_str().unwrap_or_default();
                let exit = item["exit_code"]
                    .as_i64()
                    .and_then(|v| i32::try_from(v).ok());
                self.push(
                    Command,
                    &format!("{command}\n\n{output}"),
                    exit,
                    exit.map(|code| code == 0).or(success),
                );
            }
            Some("FileChange") => {
                if let Some(files) = item["changes"].as_object() {
                    let paths = files
                        .keys()
                        .map(|path| path.replace(['\n', '\r', '\t'], "�"))
                        .collect::<Vec<_>>()
                        .join("\n");
                    self.push(Files, &paths, None, success);
                }
            }
            Some("McpToolCall") => {
                if let (Some(server), Some(tool)) = (item["server"].as_str(), item["tool"].as_str())
                {
                    self.push(Tool, &format!("{server} · {tool}"), None, success);
                }
            }
            Some("ImageView") => {
                if let Some(path) = item["path"].as_str() {
                    self.push(Tool, path, None, None);
                }
            }
            _ => {}
        }
    }

    fn record(&mut self, line: &[u8], turn: &Turn, cwd: &str) -> ControlFlow<TimelineStatus> {
        use ControlFlow::{Break, Continue};
        use TimelineKind::*;
        let Ok(row) = serde_json::from_slice::<Value>(line) else {
            self.omitted += 1;
            return Continue(());
        };
        let data = &row["payload"];
        let same_turn = rollout::uuid(&data["turn_id"]) == Some(turn.id);
        let same_thread = rollout::uuid(&data["thread_id"]) == Some(turn.thread);
        if same_turn
            && (data.get("thread_id").is_some() && !same_thread
                || data.get("session_id").is_some()
                    && rollout::uuid(&data["session_id"]) != Some(turn.thread))
        {
            return Break(TimelineStatus::Conflict);
        }
        match row["type"].as_str() {
            Some("session_meta") => return Break(TimelineStatus::Conflict),
            Some("turn_context") if same_turn => {
                if !data["cwd"]
                    .as_str()
                    .is_some_and(|v| agents::same_cwd(v, cwd))
                {
                    return Break(TimelineStatus::Conflict);
                }
                self.context = true;
                self.model = data["model"].as_str().map(|s| display_text(s, 128));
                self.effort = data["effort"].as_str().map(|s| display_text(s, 32));
            }
            Some("token_usage_record") if same_turn && same_thread && self.task => {
                if let Some(tokens) = data["turn_token_usage"]["total_tokens"].as_u64() {
                    self.tokens = Some(tokens);
                }
            }
            Some("event_msg") => match data["type"].as_str() {
                Some("task_started") => return Break(TimelineStatus::Incomplete),
                Some("item_completed") if same_turn && same_thread && self.context => {
                    let item = &data["item"];
                    match item["type"].as_str() {
                        Some("UserMessage") if !self.task => {
                            self.task = true;
                            self.push(Task, &message(item), None, None);
                        }
                        Some("AgentMessage") if self.task => {
                            let kind = if item["phase"] == "final_answer" {
                                Reply
                            } else {
                                Message
                            };
                            self.push(kind, &message(item), None, None);
                        }
                        _ if self.task => self.tool(item),
                        _ => {}
                    }
                }
                Some("task_complete") if same_turn && self.task => {
                    if !self.items.back().is_some_and(|last| last.kind == Reply)
                        && let Some(text) = data["last_agent_message"].as_str()
                    {
                        self.push(Reply, text, None, None);
                    }
                    return Break(TimelineStatus::Complete);
                }
                _ => {}
            },
            _ => {}
        }
        Continue(())
    }
}

pub(super) struct Reader {
    pub id: u64,
    pub due: Option<Instant>,
    subscription: u64,
    lines: Option<Lines>,
    content: Content,
    last_status: Option<TimelineStatus>,
    final_reads: u8,
}

impl Reader {
    pub fn new(id: u64, subscription: u64, now: Instant) -> Self {
        Self {
            id,
            subscription,
            due: Some(now),
            lines: None,
            content: Content::default(),
            last_status: None,
            final_reads: 0,
        }
    }

    fn read(
        &mut self,
        turn: &Turn,
        cwd: &str,
        ended: bool,
        now: Instant,
        round: &mut transcripts::ReadRound,
    ) -> TimelineStatus {
        use TimelineStatus::*;
        let Some(path) = turn.file.path.to_str() else {
            return Replaced;
        };
        let Some(file) = rollout::checked_file(&turn.file) else {
            return Replaced;
        };
        let lines = self
            .lines
            .get_or_insert_with(|| Lines::resume(Some(turn.start)));
        let batch = lines.read_file(
            &file,
            round.limit(path),
            LINE_LIMIT,
            Some(round.deadline),
            |event| match event {
                LineEvent::Line(line) => self.content.record(line, turn, cwd),
                LineEvent::Skipped => {
                    self.content.omitted += 1;
                    ControlFlow::Continue(())
                }
                LineEvent::Reset => ControlFlow::Break(Replaced),
            },
        );
        round.consume(path, batch.read);
        if batch.failed {
            return Replaced;
        }
        if let Some(status) = batch.result {
            return status;
        }
        if batch.more {
            self.due = Some(now + Duration::from_millis(250));
        } else {
            if ended {
                self.final_reads += 1;
                if self.final_reads >= 2 {
                    return Incomplete;
                }
            }
            self.due = Some(now + SCAN_INTERVAL);
        }
        if self.content.task { Reading } else { Waiting }
    }

    // Return whether the call row lost its verified events entry.
    fn tick(
        &mut self,
        call: &mut Call,
        now: Instant,
        events: &Events,
        round: &mut transcripts::ReadRound,
    ) -> bool {
        use TimelineStatus::*;
        let mut revoked = false;
        let old = (
            self.content.sequence,
            self.content.omitted,
            self.content.tokens,
        );
        self.due = None;
        let status = if let Some(output) = call.agy_log.as_deref_mut() {
            match output.read(round) {
                Ok(content) => {
                    self.content = content;
                    Complete
                }
                Err(Waiting) if self.final_reads < 2 => {
                    self.final_reads += 1;
                    self.due = Some(now + Duration::from_millis(250));
                    Waiting
                }
                // A busy read round ends this subscription, but the
                // user can reopen it to verify the original receipt again.
                Err(Waiting) => Unavailable,
                Err(status) => {
                    revoked = output.revoke();
                    status
                }
            }
        } else {
            match &call.rollout {
                Link::Bound(turn) => self.read(
                    turn,
                    call.details
                        .cwd
                        .as_deref()
                        .and_then(|s| s.to_str())
                        .unwrap_or_default(),
                    call.ended.is_some(),
                    now,
                    round,
                ),
                Link::Seeking(_) if call.ended.is_none() => {
                    self.due = Some(now + SCAN_INTERVAL);
                    Waiting
                }
                Link::Conflict(_) => Conflict,
                Link::Unavailable | Link::Seeking(_) => Unavailable,
            }
        };
        if matches!(status, Conflict | Replaced | Unavailable) {
            self.content = Content::default();
        }
        let content = &self.content;
        if self.last_status == Some(status)
            && old == (content.sequence, content.omitted, content.tokens)
        {
            return revoked;
        }
        self.last_status = Some(status);
        events(Event::SubcallTimeline(TimelineSnapshot {
            id: self.id,
            subscription: self.subscription,
            status,
            model: content.model.as_deref(),
            effort: content.effort.as_deref(),
            tokens: content.tokens,
            omitted: content.omitted,
            items: &content.items,
        }));
        revoked
    }
}

impl Observer {
    pub(super) fn tick_timeline(
        &mut self,
        now: Instant,
        events: &Events,
        round: &mut transcripts::ReadRound,
    ) -> bool {
        let Some(reader) = &mut self.timeline else {
            return false;
        };
        let Some(call) = self.calls.iter_mut().find(|call| call.id == reader.id) else {
            self.timeline = None;
            return false;
        };
        if reader.due.is_some_and(|t| t <= now)
            || matches!(call.rollout, Link::Conflict(_))
                && reader.last_status != Some(TimelineStatus::Conflict)
        {
            if round.full()
                && (matches!(call.rollout, Link::Bound(_))
                    || call.agy_log.as_deref().is_some_and(AgyLog::available))
            {
                reader.due = Some(Instant::now() + Duration::from_millis(10));
                return false;
            }
            return reader.tick(call, now, events, round);
        }
        false
    }
}

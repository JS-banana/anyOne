//! Each provider has a separate allowlist. Structured tool output, prompt
//! wrappers, hidden reasoning and generated summaries are not message bodies.

use super::{AgentKind, MAX_TEXT, MAX_TRANSCRIPT_LINE, MAX_TURNS, Problem, Source, Turn};
use crate::agents::usage::iso_timestamp;
use serde_json::Value;

const MAX_RECORDS: usize = 8192;

pub(super) fn header(source: &Source, line: &[u8]) -> Result<(), Problem> {
    if source.kind == AgentKind::Codex {
        let meta = decode(line)?;
        let info = &meta["payload"];
        if info["source"] != "cli"
            || info
                .get("session_id")
                .is_some_and(|id| id != &source.vendor)
            || !info["parent_thread_id"].is_null()
            || !info["forked_from_id"].is_null()
        {
            return Err(Problem::Invalid);
        }
    }
    Ok(())
}

fn decode(line: &[u8]) -> Result<Value, Problem> {
    if line.len() > MAX_TRANSCRIPT_LINE {
        return Err(Problem::TooLong);
    }
    let row: Value = serde_json::from_slice(line).map_err(|_| Problem::Invalid)?;
    if !row["type"].is_string() {
        return Err(Problem::Invalid);
    }
    Ok(row)
}

fn text(value: &str) -> Result<Option<String>, Problem> {
    if value.len() > MAX_TEXT {
        return Err(Problem::TooLong);
    }
    if value.trim().is_empty() {
        return Ok(None);
    }
    if value.chars().any(|c| {
        !matches!(c, '\n' | '\t' | '\r') && (!crate::text::is_display_char(c) || c == '\u{061c}')
    }) {
        return Err(Problem::Invalid);
    }
    Ok(Some(value.into()))
}

fn prompt(value: &str) -> Result<Option<String>, Problem> {
    if [
        "# AGENTS.md instructions",
        "<environment_context>",
        "<user_instructions>",
        "<command-",
        "<local-command-",
        "<task-notification>",
        "<bash-",
        "<system-reminder>",
        "</system-reminder>",
        "<system_instruction>",
        "<internal_",
        "<subagent_notification>",
        "<turn_aborted>",
        "<ADDITIONAL_METADATA>",
    ]
    .iter()
    .any(|reserved| value.contains(reserved))
    {
        return Ok(None);
    }
    text(value)
}

fn hidden(record: &Value) -> bool {
    [
        "isMeta",
        "isSynthetic",
        "isSidechain",
        "isCompactSummary",
        "isVisibleInTranscriptOnly",
        "isApiErrorMessage",
        "hidden",
        "internal",
    ]
    .iter()
    .any(|key| record.get(*key).is_some_and(|value| value != false))
}

fn generated(value: &Value) -> bool {
    hidden(value) || !value["origin"].is_null() || !value["source"].is_null()
}

fn codex_origin(value: &Value, source: &Source, turn: &str) -> bool {
    [value, &value["internal_chat_message_metadata_passthrough"]]
        .into_iter()
        .all(|part| {
            (part.is_null() || part.is_object())
                && !generated(part)
                && ["thread_id", "session_id"]
                    .into_iter()
                    .all(|field| part.get(field).is_none_or(|v| v == &source.vendor))
                && ["turn_id", "root_turn_id"]
                    .into_iter()
                    .all(|field| part.get(field).is_none_or(|v| v == turn))
        })
}

fn blocks(value: &Value, user: bool) -> Result<Option<String>, Problem> {
    if let Some(raw) = value.as_str() {
        return if user { prompt(raw) } else { text(raw) };
    }
    let mut joined = String::new();
    for part in value.as_array().into_iter().flatten() {
        match part["type"].as_str() {
            Some("text") if !generated(part) => {
                let raw = part["text"].as_str().ok_or(Problem::Invalid)?;
                // A reminder is a separate, machine-supplied block in some
                // Claude prompts. Never copy the wrapper or its contents.
                if user
                    && raw.trim_start().starts_with("<system-reminder>")
                    && raw.trim_end().ends_with("</system-reminder>")
                {
                    continue;
                }
                if !joined.is_empty() {
                    joined.push('\n');
                }
                if joined.len().saturating_add(raw.len()) > MAX_TEXT {
                    return Err(Problem::TooLong);
                }
                joined.push_str(raw);
            }
            Some("image" | "local_image") if user => {}
            Some("thinking" | "redacted_thinking" | "reasoning") if !user => {}
            _ => return Ok(None),
        }
    }
    if user { prompt(&joined) } else { text(&joined) }
}

#[derive(Default)]
struct Dialog {
    turns: Vec<Turn>,
    // Whether a final assistant message may still belong to the last prompt.
    waiting: bool,
}

impl Dialog {
    fn ask(&mut self, raw: Option<String>, record: &Value) {
        self.waiting = raw.is_some();
        if let Some(prompt) = raw {
            if self.turns.len() == MAX_TURNS {
                self.turns.remove(0);
            }
            let time_ms = record["timestamp"]
                .as_str()
                .or_else(|| record["created_at"].as_str())
                .and_then(iso_timestamp);
            self.turns.push(Turn {
                time_ms,
                prompt,
                reply: None,
            });
        }
    }

    fn answer(&mut self, reply: Option<String>) {
        if self.waiting
            && let Some(turn) = self.turns.last_mut()
        {
            turn.reply = reply;
            self.waiting = false;
        }
    }
}

pub(super) fn read(
    source: &Source,
    data: &[u8],
    clipped: bool,
    check: impl Fn() -> Result<(), Problem>,
) -> Result<Vec<Turn>, Problem> {
    // Ignore an unterminated write in progress. Never accept part of a
    // prompt as a complete, copyable message.
    let Some(end) = data.iter().rposition(|b| *b == b'\n') else {
        return if data.len() > MAX_TRANSCRIPT_LINE {
            Err(Problem::TooLong)
        } else {
            Ok(Vec::new())
        };
    };
    let mut lines = data[..end]
        .rsplit(|b| *b == b'\n')
        .filter(|l| !l.is_empty())
        .take(MAX_RECORDS + 1)
        .collect::<Vec<_>>();
    let clipped = clipped || lines.len() > MAX_RECORDS;
    lines.truncate(MAX_RECORDS);
    if source.kind == AgentKind::Pi {
        lines = pi_branch(lines, clipped, &check)?;
    }
    let mut dialog = Dialog::default();
    let mut codex = Codex::default();
    let mut parent = None;
    let mut step = None;
    for bytes in lines.into_iter().rev() {
        check()?;
        let row = decode(bytes)?;
        match source.kind {
            AgentKind::Codex => codex.event(&mut dialog, source, &row)?,
            AgentKind::Claude => claude(&mut dialog, source, &row, &mut parent)?,
            AgentKind::Agy => agy(&mut dialog, &row, &mut step)?,
            AgentKind::Pi => pi(&mut dialog, &row)?,
            AgentKind::Shell => return Err(Problem::Invalid),
        }
    }
    dialog.turns.reverse();
    Ok(dialog.turns)
}

#[derive(Default)]
struct Codex {
    turn: Option<String>,
    user: Option<String>,
    final_text: Option<String>,
}

impl Codex {
    fn event(&mut self, dialog: &mut Dialog, source: &Source, row: &Value) -> Result<(), Problem> {
        if row["type"] == "session_meta" {
            if row["payload"]["id"] != source.vendor || row["payload"]["source"] != "cli" {
                return Err(Problem::Invalid);
            }
            self.turn = None;
            dialog.waiting = false;
            return Ok(());
        }
        if row["type"] == "response_item" && row["payload"]["role"] == "assistant" {
            self.final_text = None;
            let message = &row["payload"];
            if dialog.waiting
                && self.turn.is_some()
                && message["type"] == "message"
                && message["phase"] == "final_answer"
                && let Some(turn) = self.turn.as_deref()
                && codex_origin(row, source, turn)
                && codex_origin(message, source, turn)
                && (message["turn_id"] == turn
                    || message["internal_chat_message_metadata_passthrough"]["turn_id"] == turn)
                && let Some(parts) = message["content"].as_array()
                && parts.iter().all(|part| {
                    part["type"] == "output_text"
                        && part["text"].is_string()
                        && codex_origin(part, source, turn)
                })
            {
                let body = parts
                    .iter()
                    .filter_map(|part| part["text"].as_str())
                    .collect::<Vec<_>>()
                    .join("\n");
                self.final_text = text(&body)?;
            }
            return Ok(());
        }
        // A response_item with role=user can contain injected instructions.
        // Only accept a completed UserMessage in this interactive thread.
        if row["type"] != "event_msg" {
            return Ok(());
        }
        let event = &row["payload"];
        let id = event["turn_id"].as_str();
        let kind = event["type"].as_str();
        if kind == Some("task_started") {
            self.user = None;
            self.final_text = None;
            dialog.waiting = false;
            let attribution = &event["turn_attribution"];
            self.turn = id
                .filter(|id| {
                    !id.is_empty()
                        && codex_origin(row, source, id)
                        && codex_origin(event, source, id)
                        && codex_origin(attribution, source, id)
                        && event["root_turn_id"] == *id
                        && attribution["turn_id"] == *id
                        && attribution["turn_trigger"] == "user"
                        && attribution["parent_turn_id"].is_null()
                        && attribution["initiating_agent_path"].is_null()
                })
                .map(str::to_owned);
        } else if let Some(turn) = id
            && id == self.turn.as_deref()
        {
            if event
                .get("thread_id")
                .is_some_and(|key| key != &source.vendor)
            {
                return Err(Problem::Invalid);
            }
            if !codex_origin(row, source, turn) || !codex_origin(event, source, turn) {
                self.turn = None;
                dialog.waiting = false;
                return Ok(());
            }
            match kind {
                Some("item_completed") if event["item"]["type"] == "UserMessage" => {
                    if event["thread_id"] != source.vendor {
                        return Err(Problem::Invalid);
                    }
                    let item = &event["item"];
                    let key = item["id"]
                        .as_str()
                        .filter(|id| !id.is_empty())
                        .ok_or(Problem::Invalid)?;
                    if self.user.as_deref() != Some(key) {
                        self.final_text = None;
                        if !codex_origin(item, source, turn)
                            || item["content"].as_array().is_none_or(|parts| {
                                parts.iter().any(|part| !codex_origin(part, source, turn))
                            })
                        {
                            dialog.waiting = false;
                            return Ok(());
                        }
                        dialog.ask(blocks(&item["content"], true)?, row);
                        self.user = Some(key.to_owned());
                    }
                }
                Some("task_complete") => {
                    if dialog.waiting
                        && event["error"].is_null()
                        && event["root_turn_id"].as_str() == id
                    {
                        // Completion text by itself may be a tool preamble or commentary.
                        let reply = self
                            .final_text
                            .take()
                            .filter(|s| event["last_agent_message"].as_str() == Some(s));
                        dialog.answer(reply);
                    }
                    self.turn = None;
                    dialog.waiting = false;
                }
                Some("turn_aborted" | "turn_cancelled") => {
                    self.turn = None;
                    dialog.waiting = false;
                }
                _ => {}
            }
        }
        Ok(())
    }
}

fn claude(
    dialog: &mut Dialog,
    source: &Source,
    row: &Value,
    parent: &mut Option<String>,
) -> Result<(), Problem> {
    let kind = row["type"].as_str();
    if !matches!(kind, Some("user" | "assistant")) {
        return Ok(());
    }
    if row["isSidechain"] == true {
        return Ok(());
    }
    if row["sessionId"] != source.vendor {
        return Err(Problem::Invalid);
    }
    if row["isSidechain"] != false
        || row["cwd"] != source.cwd
        || hidden(row)
        || generated(&row["message"])
        || !row["agentId"].is_null()
        || !row["toolUseResult"].is_null()
    {
        dialog.waiting = false;
        return Ok(());
    }
    let message = &row["message"];
    if kind == Some("user") {
        dialog.waiting = false;
        if row["origin"]["kind"] == "human"
            && matches!(row["promptSource"].as_str(), Some("typed" | "user"))
            && message["role"] == "user"
        {
            *parent = row["uuid"].as_str().map(str::to_owned);
            dialog.ask(blocks(&message["content"], true)?, row);
        }
    } else if dialog.waiting
        && parent.is_some()
        && row["parentUuid"].as_str() == parent.as_deref()
        && row["origin"].is_null()
        && row["source"].is_null()
        && message["role"] == "assistant"
        && message["type"] == "message"
        && message["stop_reason"] == "end_turn"
        && message["model"]
            .as_str()
            .is_some_and(|m| !m.is_empty() && !m.starts_with('<'))
    {
        dialog.answer(blocks(&message["content"], false)?);
    }
    Ok(())
}

fn agy(dialog: &mut Dialog, row: &Value, previous: &mut Option<u64>) -> Result<(), Problem> {
    let index = row["step_index"].as_u64().ok_or(Problem::Invalid)?;
    if previous.replace(index).is_some_and(|last| index <= last) {
        return Err(Problem::Invalid);
    }
    if hidden(row) {
        dialog.waiting = false;
        return Ok(());
    }
    if row["type"] == "USER_INPUT" {
        dialog.waiting = false;
        if row["source"] != "USER_EXPLICIT" || row["status"] != "DONE" {
            return Ok(());
        }
        let Some((body, rest)) = row["content"]
            .as_str()
            .and_then(|s| s.strip_prefix("<USER_REQUEST>"))
            .and_then(|s| s.split_once("</USER_REQUEST>"))
        else {
            return Ok(());
        };
        if !(rest.trim().is_empty() || rest.trim_start().starts_with("<ADDITIONAL_METADATA>"))
            || body.contains("<USER_REQUEST>")
            || rest.contains("</USER_REQUEST>")
        {
            return Ok(());
        }
        let body = body.strip_prefix('\n').unwrap_or(body);
        dialog.ask(prompt(body.strip_suffix('\n').unwrap_or(body))?, row);
    } else if dialog.waiting
        && row["source"] == "MODEL"
        && row["status"] == "DONE"
        && row["type"] == "PLANNER_RESPONSE"
        && row["tool_calls"].is_null()
        && let Some(reply) = row["content"].as_str()
    {
        dialog.answer(text(reply)?);
    }
    Ok(())
}

// pi is append-only even when the user switches branches. Walk backwards
// from the active leaf, then process only its ancestors in forward order.
fn pi_branch(
    lines: Vec<&[u8]>,
    clipped: bool,
    check: impl Fn() -> Result<(), Problem>,
) -> Result<Vec<&[u8]>, Problem> {
    // Only the header carries session identity. A clipped tail cannot
    // exclude a second session inserted between that header and its leaf.
    if clipped {
        return Err(Problem::TooLong);
    }
    let total = lines.len();
    let mut rooted = false;
    let mut wanted: Option<String> = None;
    let mut chain = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for (index, line) in lines.into_iter().enumerate() {
        check()?;
        let row = decode(line)?;
        if row["type"] == "session" {
            if index + 1 != total {
                return Err(Problem::Invalid);
            }
            break;
        }
        let id = row["id"]
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 64)
            .ok_or(Problem::Invalid)?;
        if !seen.insert(id.to_owned()) {
            return Err(Problem::Invalid);
        }
        if rooted || wanted.as_deref().is_some_and(|parent| parent != id) {
            continue;
        }
        chain.push(line);
        match row.get("parentId") {
            Some(Value::Null) => rooted = true,
            Some(Value::String(parent)) if !parent.is_empty() && parent.len() <= 64 => {
                wanted = Some(parent.clone());
            }
            _ => return Err(Problem::Invalid),
        }
    }
    if !rooted && wanted.is_some() {
        return Err(Problem::Invalid);
    }
    Ok(chain)
}

fn pi(dialog: &mut Dialog, row: &Value) -> Result<(), Problem> {
    if row["type"] != "message" {
        if !matches!(
            row["type"].as_str(),
            Some("model_change" | "thinking_level_change")
        ) {
            dialog.waiting = false;
        }
        return Ok(());
    }
    let message = &row["message"];
    match message["role"].as_str() {
        Some("user") => {
            dialog.waiting = false;
            if !generated(row) && !generated(message) {
                dialog.ask(blocks(&message["content"], true)?, row);
            }
        }
        Some("assistant") if dialog.waiting && message["stopReason"] == "stop" => {
            let visible = !generated(row)
                && !generated(message)
                && message["content"].as_array().is_some_and(|parts| {
                    parts.iter().all(|part| {
                        if part["type"] != "text" {
                            return true;
                        }
                        part["textSignature"]
                            .as_str()
                            .and_then(|signature| serde_json::from_str::<Value>(signature).ok())
                            .is_some_and(|signature| signature["phase"] == "final_answer")
                    })
                });
            if visible {
                dialog.answer(blocks(&message["content"], false)?);
            } else {
                dialog.waiting = false;
            }
        }
        Some("toolResult" | "assistant") => {}
        _ => dialog.waiting = false,
    }
    Ok(())
}

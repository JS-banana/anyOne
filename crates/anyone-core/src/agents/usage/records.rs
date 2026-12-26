use super::{AgentKind, Tokens};
use crate::agents::lines::find_byte;
use crate::store::quotas::{Observation, Window, Windows, seconds_to_ms};
use serde::{Deserialize, de::IgnoredAny};
use std::sync::Once;

pub(super) enum Record {
    ClaudeStart {
        key: String,
        at: i64,
        request: bool,
    },
    ClaudeResponse {
        id: Option<String>,
        request: Option<String>,
        parent: Option<String>,
        anchor: Option<(String, i64)>,
        at: Option<i64>,
        model: Option<String>,
        usage: Option<Tokens>,
    },
    CodexInput {
        at: Option<i64>,
        model: Option<String>,
    },
    CodexOutput,
    CodexUsage {
        at: Option<i64>,
        usage: Tokens,
        total: Option<Tokens>,
    },
    CodexCount {
        at: Option<i64>,
        count: Option<(Tokens, Tokens)>,
        quotas: Windows,
    },
    PiModel {
        model: String,
        at: Option<i64>,
    },
    PiResponse {
        id: Option<String>,
        model: Option<String>,
        at: Option<i64>,
        usage: Option<Tokens>,
        duration: Option<i64>,
        cost_usd: Option<f64>,
    },
    AgyStep {
        index: u64,
        at: Option<i64>,
        response: Option<(Option<String>, Tokens, bool)>,
    },
}

pub(super) fn parse(kind: AgentKind, line: &[u8]) -> Option<Record> {
    match kind {
        AgentKind::Claude => claude(line),
        AgentKind::Codex => codex(line),
        AgentKind::Pi => pi(line),
        AgentKind::Agy => agy(line),
        AgentKind::Shell => None,
    }
}

fn contains(mut line: &[u8], needle: &[u8]) -> bool {
    while let Some(index) = find_byte(line, needle[0]) {
        if line[index..].starts_with(needle) {
            return true;
        }
        line = &line[index + 1..];
    }
    false
}

fn identifier(value: Option<String>) -> Option<String> {
    value.filter(|s| !s.is_empty() && s.len() <= 256 && !s.chars().any(char::is_control))
}

#[derive(Deserialize)]
struct ClaudeLine {
    #[serde(rename = "type")]
    kind: String,
    id: Option<String>,
    uuid: Option<String>,
    timestamp: Option<String>,
    #[serde(rename = "requestRef")]
    request: Option<String>,
    #[serde(rename = "parentUuid")]
    parent: Option<String>,
    message: Option<ClaudeMessage>,
}

#[derive(Deserialize)]
struct ClaudeMessage {
    id: Option<String>,
    model: Option<String>,
    usage: Option<ClaudeUsage>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct ClaudeUsage {
    input_tokens: u64,
    cache_read_input_tokens: u64,
    cache_creation_input_tokens: u64,
    output_tokens: u64,
    output_tokens_details: Option<ClaudeOutputDetails>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct ClaudeOutputDetails {
    thinking_tokens: u64,
}

fn claude(line: &[u8]) -> Option<Record> {
    if !(contains(line, b"\"assistant\"")
        || contains(line, b"\"api-request\"")
        || (contains(line, b"\"uuid\"") && contains(line, b"\"timestamp\"")))
    {
        return None;
    }
    let row: ClaudeLine = serde_json::from_slice(line).ok()?;
    let at = timestamp(row.timestamp.as_deref());
    match row.kind.as_str() {
        "api-request" => Some(Record::ClaudeStart {
            key: identifier(row.id)?,
            at: at?,
            request: true,
        }),
        "user" | "system" | "progress" | "attachment" => Some(Record::ClaudeStart {
            key: identifier(row.uuid)?,
            at: at?,
            request: false,
        }),
        "assistant" => {
            let msg = row.message?;
            if msg.model.as_deref() == Some("<synthetic>") {
                return None;
            }
            Some(Record::ClaudeResponse {
                id: identifier(msg.id),
                request: identifier(row.request),
                parent: identifier(row.parent),
                anchor: identifier(row.uuid).zip(at),
                at,
                model: identifier(msg.model),
                usage: msg.usage.map(|usage| {
                    Tokens::new(
                        usage.input_tokens,
                        usage.cache_read_input_tokens,
                        usage.cache_creation_input_tokens,
                        usage.output_tokens,
                        usage
                            .output_tokens_details
                            .unwrap_or_default()
                            .thinking_tokens,
                    )
                }),
            })
        }
        _ => None,
    }
}

#[derive(Deserialize)]
struct CodexLine {
    #[serde(rename = "type")]
    kind: String,
    timestamp: Option<String>,
    payload: CodexPayload,
}

#[derive(Deserialize)]
struct CodexPayload {
    #[serde(rename = "type")]
    kind: Option<String>,
    role: Option<String>,
    model: Option<String>,
    info: Option<CodexCount>,
    usage: Option<CodexTokens>,
    thread_token_usage: Option<CodexTokens>,
    rate_limits: Option<serde_json::Value>,
}

#[derive(Deserialize)]
struct CodexCount {
    total_token_usage: CodexTokens,
    last_token_usage: CodexTokens,
}

#[derive(Deserialize)]
struct CodexWindow {
    used_percent: f64,
    window_minutes: Option<u64>,
    resets_at: Option<i64>,
}

fn codex_quotas(limits: Option<serde_json::Value>, at: Option<i64>) -> Windows {
    let mut quotas = Windows::default();
    let (Some(serde_json::Value::Object(mut limits)), Some(at)) = (limits, at) else {
        return quotas;
    };
    if limits
        .get("limit_id")
        .is_some_and(|id| !id.is_null() && id.as_str() != Some("codex"))
    {
        static LOG_POOL: Once = Once::new();
        LOG_POOL.call_once(|| {
            crate::diag::note(
                crate::diag::Stage::Quota,
                &"ignored a non-default Codex pool",
            )
        });
        return quotas;
    }
    for name in ["primary", "secondary"] {
        let Some(window) = limits
            .remove(name)
            .and_then(|value| serde_json::from_value::<CodexWindow>(value).ok())
        else {
            continue;
        };
        let key = match window.window_minutes {
            Some(300) => Window::FiveHours,
            Some(10080) => Window::SevenDays,
            _ => {
                static LOG: Once = Once::new();
                LOG.call_once(|| {
                    crate::diag::note(
                        crate::diag::Stage::Quota,
                        &"ignored an unrecognized Codex window",
                    )
                });
                continue;
            }
        };
        if (0.0..=100.0).contains(&window.used_percent) && quotas[key as usize].is_none() {
            quotas[key as usize] = Some(Observation {
                used_percent: Some(window.used_percent),
                resets_at_ms: window.resets_at.and_then(seconds_to_ms),
                observed_at_ms: at,
            });
        }
    }
    quotas
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct CodexTokens {
    input_tokens: u64,
    cached_input_tokens: u64,
    cache_write_input_tokens: u64,
    output_tokens: u64,
    reasoning_output_tokens: u64,
}

impl CodexTokens {
    fn normalized(self) -> Tokens {
        Tokens::new(
            self.input_tokens.saturating_sub(self.cached_input_tokens),
            self.cached_input_tokens,
            self.cache_write_input_tokens,
            self.output_tokens,
            self.reasoning_output_tokens,
        )
    }
}

fn codex(line: &[u8]) -> Option<Record> {
    if ![
        b"\"turn_context\"".as_slice(),
        b"\"token_usage_record\"",
        b"\"response_item\"",
        b"\"token_count\"",
        b"\"task_started\"",
    ]
    .into_iter()
    .any(|needle| contains(line, needle))
    {
        return None;
    }
    let row: CodexLine = serde_json::from_slice(line).ok()?;
    let input = |model| Record::CodexInput {
        at: timestamp(row.timestamp.as_deref()),
        model,
    };
    let payload = row.payload;
    match (row.kind.as_str(), payload.kind.as_deref()) {
        ("turn_context", _) => Some(input(identifier(payload.model))),
        ("response_item", Some("message")) => match payload.role.as_deref() {
            Some("user" | "developer") => Some(input(None)),
            Some("assistant") => Some(Record::CodexOutput),
            _ => None,
        },
        ("response_item", Some(kind)) if kind.ends_with("_call_output") => Some(input(None)),
        ("response_item", Some(kind)) if kind == "reasoning" || kind.ends_with("_call") => {
            Some(Record::CodexOutput)
        }
        ("event_msg", Some("task_started")) => Some(input(None)),
        ("token_usage_record", _) => Some(Record::CodexUsage {
            at: timestamp(row.timestamp.as_deref()),
            usage: payload.usage?.normalized(),
            total: payload.thread_token_usage.map(CodexTokens::normalized),
        }),
        ("event_msg", Some("token_count")) => {
            let at = timestamp(row.timestamp.as_deref());
            Some(Record::CodexCount {
                at,
                count: payload.info.map(|count| {
                    (
                        count.last_token_usage.normalized(),
                        count.total_token_usage.normalized(),
                    )
                }),
                quotas: codex_quotas(payload.rate_limits, at),
            })
        }
        _ => None,
    }
}

#[derive(Deserialize)]
struct PiLine {
    #[serde(rename = "type")]
    kind: String,
    timestamp: Option<String>,
    #[serde(rename = "modelId")]
    model: Option<String>,
    message: Option<PiMessage>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PiMessage {
    role: String,
    model: Option<String>,
    response_id: Option<String>,
    usage: Option<PiUsage>,
    duration_ms: Option<i64>,
    timestamp: Option<i64>,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct PiUsage {
    input: u64,
    cache_read: u64,
    cache_write: u64,
    output: u64,
    reasoning: u64,
    cost: Option<serde_json::Value>,
}

fn pi(line: &[u8]) -> Option<Record> {
    if !(contains(line, b"\"assistant\"") || contains(line, b"\"model_change\"")) {
        return None;
    }
    let row: PiLine = serde_json::from_slice(line).ok()?;
    let at = timestamp(row.timestamp.as_deref());
    if row.kind == "model_change" {
        return Some(Record::PiModel {
            model: identifier(row.model)?,
            at,
        });
    }
    let msg = row.message?;
    if row.kind != "message" || msg.role != "assistant" {
        return None;
    }
    Some(Record::PiResponse {
        id: identifier(msg.response_id),
        model: identifier(msg.model),
        at: at.or(msg.timestamp),
        duration: msg.duration_ms.or_else(|| at?.checked_sub(msg.timestamp?)),
        cost_usd: msg
            .usage
            .as_ref()
            .and_then(|usage| usage.cost.as_ref()?.get("total")?.as_f64())
            .filter(|value| *value >= 0.0),
        usage: msg
            .usage
            .map(|u| Tokens::new(u.input, u.cache_read, u.cache_write, u.output, u.reasoning)),
    })
}

#[derive(Deserialize)]
struct AgyLine {
    #[serde(rename = "type")]
    kind: String,
    step_index: u64,
    status: Option<String>,
    created_at: Option<String>,
    model: Option<String>,
    tool_calls: Option<Vec<IgnoredAny>>,
    #[serde(default)]
    input_tokens: u64,
    #[serde(default)]
    cache_read_tokens: u64,
    #[serde(default)]
    output_tokens: u64,
}

fn agy(line: &[u8]) -> Option<Record> {
    if !contains(line, b"\"step_index\"") {
        return None;
    }
    let row: AgyLine = serde_json::from_slice(line).ok()?;
    let response = match row.kind.as_str() {
        "PLANNER_RESPONSE" if row.status.as_deref() != Some("ERROR") => Some((
            identifier(row.model),
            Tokens::new(
                row.input_tokens,
                row.cache_read_tokens,
                0,
                row.output_tokens,
                0,
            ),
            row.tool_calls.is_some_and(|calls| !calls.is_empty()),
        )),
        "PLANNER_RESPONSE" | "USER_INPUT" | "GENERIC" | "SYSTEM_MESSAGE" | "ERROR_MESSAGE" => None,
        _ => return None,
    };
    Some(Record::AgyStep {
        index: row.step_index,
        at: timestamp(row.created_at.as_deref()),
        response,
    })
}

// The vendors write ISO 8601 timestamps, with UTC or an explicit offset.
pub(super) fn timestamp(text: Option<&str>) -> Option<i64> {
    let text = text?;
    let bytes = text.as_bytes();
    if bytes.len() < 20 || [bytes[4], bytes[7], bytes[10], bytes[13], bytes[16]] != *b"--T::" {
        return None;
    }
    let digits = |start, end| {
        let part: &str = text.get(start..end)?;
        part.bytes()
            .all(|b| b.is_ascii_digit())
            .then(|| part.parse::<i32>().ok())
            .flatten()
    };
    // SAFETY: tm contains only integers and a pointer. Zero is valid for each.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    tm.tm_year = digits(0, 4)? - 1900;
    tm.tm_mon = digits(5, 7)? - 1;
    tm.tm_mday = digits(8, 10)?;
    tm.tm_hour = digits(11, 13)?;
    tm.tm_min = digits(14, 16)?;
    tm.tm_sec = digits(17, 19)?;
    let original = (
        tm.tm_year, tm.tm_mon, tm.tm_mday, tm.tm_hour, tm.tm_min, tm.tm_sec,
    );
    // SAFETY: timegm normalizes the supplied live tm in place, in UTC.
    let seconds = unsafe { libc::timegm(&mut tm) };
    if original
        != (
            tm.tm_year, tm.tm_mon, tm.tm_mday, tm.tm_hour, tm.tm_min, tm.tm_sec,
        )
    {
        return None;
    }
    let mut next = 19;
    let mut millis = 0;
    if bytes[next] == b'.' {
        next += 1;
        let first = next;
        for (digit, place) in bytes[next..]
            .iter()
            .zip([100, 10, 1].into_iter().chain(std::iter::repeat(0)))
        {
            if !digit.is_ascii_digit() {
                break;
            }
            millis += i64::from(digit - b'0') * place;
            next += 1;
        }
        if next == first {
            return None;
        }
    }
    let offset = match bytes.get(next..) {
        Some(b"Z") => 0,
        Some([sign @ (b'+' | b'-'), _, _, b':', _, _]) => {
            let (hours, minutes) = (digits(next + 1, next + 3)?, digits(next + 4, next + 6)?);
            if hours > 23 || minutes > 59 {
                return None;
            }
            i64::from(hours * 3600 + minutes * 60) * if *sign == b'+' { 1 } else { -1 }
        }
        _ => return None,
    };
    Some((seconds - offset) * 1000 + millis)
}

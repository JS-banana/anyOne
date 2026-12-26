//! Read-only transcript projections and per-file usage aggregation.

mod records;
#[cfg(test)]
mod tests;

use super::AgentKind;
use crate::store::quotas::Windows;
use records::{Record, parse};
use std::collections::VecDeque;

pub(crate) fn iso_timestamp(text: &str) -> Option<i64> {
    records::timestamp(Some(text))
}

const RECENT_RESPONSES: usize = 64;
const MIN_OUTPUT: u64 = 200;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct Tokens {
    pub input: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    pub output: u64,
    pub reasoning: u64,
}

impl Tokens {
    fn new(input: u64, cache_read: u64, cache_write: u64, output: u64, reasoning: u64) -> Self {
        Self {
            input: db_integer(input),
            cache_read: db_integer(cache_read),
            cache_write: db_integer(cache_write),
            output: db_integer(output),
            reasoning: db_integer(reasoning.min(output)),
        }
    }

    pub(crate) fn plus(self, other: Self) -> Self {
        Self::new(
            self.input.saturating_add(other.input),
            self.cache_read.saturating_add(other.cache_read),
            self.cache_write.saturating_add(other.cache_write),
            self.output.saturating_add(other.output),
            self.reasoning.saturating_add(other.reasoning),
        )
    }

    fn context(self) -> u64 {
        db_integer(
            self.input
                .saturating_add(self.cache_read)
                .saturating_add(self.cache_write),
        )
    }

    fn is_empty(self) -> bool {
        self == Self::default()
    }
}

fn db_integer(value: u64) -> u64 {
    value.min(i64::MAX as u64)
}

#[derive(Default)]
pub(crate) struct Usage {
    pub tokens: Tokens,
    pub model: Option<String>,
    pub model_at_ms: Option<i64>,
    pub context: u64,
    pub cost_usd: Option<f64>,
    pub quotas: Windows,
    speed: Speed,
    speed_since_ms: Option<i64>,
    claude: Claude,
    codex: Codex,
    pi_ids: VecDeque<String>,
    agy: Agy,
}

#[derive(Default)]
struct Speed {
    sequence: u64,
    samples: VecDeque<(u64, u64, i64)>,
}

impl Speed {
    fn next(&mut self) -> u64 {
        self.sequence += 1;
        self.sequence
    }

    fn add(&mut self, output: u64, duration: Option<i64>) {
        let sequence = self.next();
        self.record(sequence, output, duration);
    }

    fn record(&mut self, sequence: u64, output: u64, duration: Option<i64>) {
        let Some(duration) = duration.filter(|&ms| ms > 0 && output >= MIN_OUTPUT) else {
            return;
        };
        let index = self.samples.partition_point(|&(id, _, _)| id < sequence);
        if let Some(slot) = self
            .samples
            .get_mut(index)
            .filter(|slot| slot.0 == sequence)
        {
            slot.2 = slot.2.max(duration);
        } else {
            self.samples.insert(index, (sequence, output, duration));
            if self.samples.len() > 5 {
                self.samples.pop_front();
            }
        }
    }

    fn rate(&self) -> f64 {
        let (output, millis) = self
            .samples
            .iter()
            .fold((0.0, 0.0), |(out, ms), &(_, tokens, duration)| {
                (out + tokens as f64, ms + duration as f64)
            });
        if millis > 0.0 {
            1000.0 * output / millis
        } else {
            0.0
        }
    }
}

#[derive(Default)]
struct Claude {
    responses: VecDeque<ClaudeResponse>,
    anchors: VecDeque<(String, i64, bool)>,
}

struct ClaudeResponse {
    id: String,
    timing: Option<(u64, u64, i64)>, // sequence, output tokens, start in milliseconds
}

impl Claude {
    fn remember(&mut self, key: String, time: i64, request: bool) {
        if self.anchors.len() == RECENT_RESPONSES {
            self.anchors.pop_front();
        }
        self.anchors.push_back((key, time, request));
    }

    fn start(&self, request: Option<&str>, parent: Option<&str>) -> Option<i64> {
        let find = |id, request| {
            self.anchors.iter().rev().find_map(|(key, at, is_request)| {
                (*is_request == request && Some(key.as_str()) == id).then_some(*at)
            })
        };
        find(request, true).or_else(|| find(parent, false))
    }
}

#[derive(Default)]
struct Codex {
    latest_input: Option<i64>,
    first_output_seen: bool,
    start: Option<i64>,
    usage_record_seen: bool,
    timing_gap: bool,
    stale_context: bool,
}

impl Codex {
    fn finish(&mut self, end: Option<i64>) -> Option<i64> {
        self.first_output_seen = false;
        self.latest_input = None;
        let start = self.start.take();
        if std::mem::take(&mut self.timing_gap) || self.stale_context {
            return None;
        }
        end.zip(start)
            .and_then(|(end, start)| end.checked_sub(start))
    }
}

#[derive(Default)]
struct Agy {
    step: Option<u64>,
    pending: Option<(u64, i64)>,
}

impl Usage {
    pub(crate) fn restore_key(&mut self, kind: AgentKind, key: String) {
        match kind {
            AgentKind::Claude => self.claude.responses.push_back(ClaudeResponse {
                id: key,
                timing: None,
            }),
            AgentKind::Pi => self.pi_ids.push_back(key),
            AgentKind::Agy => self.agy.step = key.parse().ok(),
            _ => (),
        }
    }

    pub(crate) fn key(&self) -> Option<String> {
        self.claude
            .responses
            .back()
            .map(|r| r.id.clone())
            .or_else(|| self.pi_ids.back().cloned())
            .or_else(|| self.agy.step.map(|step| step.to_string()))
    }

    pub(crate) fn forget_timing(&mut self) {
        self.claude.anchors.clear();
        self.speed_since_ms = None;
        self.reset_speed();
    }

    pub(crate) fn model_switched(&mut self, at_ms: Option<i64>) {
        self.reset_speed();
        // A -> B -> A must not make late samples from the first A valid.
        // A later scan of the transcript cannot move a tap boundary backwards.
        self.speed_since_ms = self.speed_since_ms.max(at_ms);
    }

    pub(crate) fn reset_speed(&mut self) {
        // Claude identifies the model on the response, after its request
        // anchor. Keep those links but prevent late blocks from reviving a sample.
        self.speed = Speed::default();
        for response in &mut self.claude.responses {
            response.timing = None;
        }
        self.codex = Codex::default();
        self.agy.pending = None;
    }

    pub(crate) fn rate(&self) -> f64 {
        self.speed.rate()
    }

    // Late observations still contribute usage. They cannot contribute a
    // duration to the newer model shown in the workspace.
    fn model(&mut self, model: Option<String>, at_ms: Option<i64>) -> bool {
        let timely = at_ms
            .zip(self.speed_since_ms)
            .is_none_or(|(at, since)| at >= since);
        let Some(model) = model else { return timely };
        if at_ms
            .zip(self.model_at_ms)
            .is_some_and(|(at, previous)| at < previous)
        {
            return timely && self.model.as_deref() == Some(&model);
        }
        let changed = self.model.as_deref() != Some(&model);
        if changed {
            self.model_switched(self.model.as_ref().and(at_ms));
        }
        // Untimed records can still change the transcript model in file order.
        if at_ms.is_some() || changed {
            self.model = Some(model);
            self.model_at_ms = at_ms;
        }
        timely
    }

    pub(crate) fn skipped_line(&mut self, kind: AgentKind) {
        match kind {
            AgentKind::Codex => self.codex.timing_gap = true,
            AgentKind::Agy => self.agy.pending = None,
            // Pi timings are local to one line. Claude only uses explicitly
            // referenced anchors and cannot match an anchor it did not read.
            _ => (),
        }
    }

    pub(crate) fn observe(&mut self, kind: AgentKind, line: &[u8], primary: bool) {
        let Some(record) = parse(kind, line) else {
            return;
        };
        match record {
            Record::ClaudeStart { key, at, request } => {
                if primary {
                    self.claude.remember(key, at, request);
                }
            }
            Record::ClaudeResponse {
                id,
                request,
                parent,
                anchor,
                at,
                model,
                usage,
            } => {
                // Further blocks may extend the same response's duration, but
                // they cannot switch us back to a previous response's model.
                let known = id
                    .as_ref()
                    .and_then(|id| self.claude.responses.iter().position(|r| &r.id == id));
                let current = primary
                    && (known.is_none() || model.is_none() || self.model == model)
                    && self.model(model, at);
                if let Some((id, usage)) = id.zip(usage) {
                    let timing = if let Some(index) = known {
                        self.claude.responses[index].timing
                    } else {
                        self.tokens = self.tokens.plus(usage);
                        if self.claude.responses.len() == RECENT_RESPONSES {
                            self.claude.responses.pop_front();
                        }
                        if primary {
                            self.context = usage.context();
                        }
                        let timing = if current {
                            self.claude
                                .start(request.as_deref(), parent.as_deref())
                                .map(|start| (self.speed.next(), usage.output, start))
                        } else {
                            None
                        };
                        self.claude
                            .responses
                            .push_back(ClaudeResponse { id, timing });
                        timing
                    };
                    if current && let Some((sequence, output, start)) = timing {
                        self.speed.record(
                            sequence,
                            output,
                            at.and_then(|end| end.checked_sub(start)),
                        );
                    }
                }
                if primary && let Some((key, at)) = anchor {
                    self.claude.remember(key, at, false);
                }
            }
            Record::CodexInput { at, model } => {
                // An initial untimed turn_context can follow a timestamped
                // task_started. Only retain that anchor before the first output.
                let first_start = if self.model.is_none() && !self.codex.first_output_seen {
                    self.codex.latest_input
                } else {
                    None
                };
                // A single turn_context covers all its tool rounds.
                if model.is_some() {
                    let stale = !self.model(model, at);
                    if stale != self.codex.stale_context {
                        self.codex = Codex {
                            stale_context: stale,
                            ..Codex::default()
                        };
                    }
                }
                self.codex.latest_input = at.or(self.codex.latest_input).or(first_start);
            }
            Record::CodexOutput => {
                if !self.codex.first_output_seen {
                    self.codex.first_output_seen = true;
                    self.codex.usage_record_seen = false;
                    // Later tool rounds can begin without a new turn_context.
                    self.codex.start = self
                        .codex
                        .latest_input
                        .filter(|start| self.speed_since_ms.is_none_or(|since| *start >= since));
                }
            }
            Record::CodexUsage { at, usage, total } => {
                self.codex.usage_record_seen = true;
                let duration = self.codex.finish(at);
                if !usage.is_empty() {
                    self.tokens = total.unwrap_or_else(|| self.tokens.plus(usage));
                    self.context = usage.context();
                    self.speed.add(usage.output, duration);
                }
            }
            Record::CodexCount { at, count, quotas } => {
                for (slot, incoming) in self.quotas.iter_mut().zip(quotas) {
                    if let Some(obs) = incoming.filter(|obs| obs.newer_than(*slot)) {
                        *slot = Some(obs);
                    }
                }
                let Some((last, total)) = count else { return };
                if last.is_empty() {
                    self.codex.latest_input = at.or(self.codex.latest_input);
                    return;
                }
                self.tokens = total;
                self.context = last.context();
                if !std::mem::take(&mut self.codex.usage_record_seen) {
                    let duration = self.codex.finish(at);
                    self.speed.add(last.output, duration);
                }
                self.codex.latest_input = at.or(self.codex.latest_input);
            }
            Record::PiModel { model, at } => {
                self.model(Some(model), at);
            }
            Record::PiResponse {
                id,
                model,
                at,
                usage,
                duration,
                cost_usd,
            } => {
                if let Some(id) = id {
                    if self.pi_ids.contains(&id) {
                        return;
                    }
                    if usage.is_some() {
                        if self.pi_ids.len() == RECENT_RESPONSES {
                            self.pi_ids.pop_front();
                        }
                        self.pi_ids.push_back(id);
                    }
                }
                let current = self.model(model, at);
                if let Some(usage) = usage {
                    self.tokens = self.tokens.plus(usage);
                    self.context = usage.context();
                    if current {
                        self.speed.add(usage.output, duration);
                    }
                    if let Some(cost) = cost_usd {
                        let total = self.cost_usd.unwrap_or(0.0) + cost;
                        if total.is_finite() {
                            self.cost_usd = Some(total);
                        }
                    }
                }
            }
            Record::AgyStep {
                index,
                at,
                response,
            } => {
                if self.agy.step.is_some_and(|step| step >= index) {
                    return;
                }
                self.agy.step = Some(index);
                if let Some(((output, start), end)) = self.agy.pending.take().zip(at) {
                    self.speed.add(output, end.checked_sub(start));
                }
                if let Some((model, usage, has_tools)) = response {
                    let current = self.model(model, at);
                    self.tokens = self.tokens.plus(usage);
                    self.context = usage.context();
                    if current && has_tools && usage.output >= MIN_OUTPUT {
                        self.agy.pending = at.map(|start| (usage.output, start));
                    }
                }
            }
        }
    }
}

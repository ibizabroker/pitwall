use std::path::PathBuf;

use serde::Deserialize;
use serde_json::Value;

use crate::collector::Tail;
use crate::harness::parse_timestamp;
use crate::snapshot::{Reading, ReadingSource, ResetTime, TokenTotals, WindowKind};
use crate::units::{Percent, UnixMillis};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Rollout {
    pub session_id: Option<String>,
    pub cwd: Option<PathBuf>,
    pub model: Option<String>,
    pub first_record_at: Option<UnixMillis>,
    pub subagent: bool,
    pub tokens: TokenTotals,
    counted: TokenTotals,
    pub last_tokens: Option<TokenTotals>,
    pub context_window: Option<u64>,
    pub plan: Option<String>,
    pub readings: Vec<WindowReading>,
    phase: Phase,
    pending_calls: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct WindowReading {
    pub window: WindowKind,
    pub length_s: Option<u32>,
    pub reading: Reading,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Phase {
    #[default]
    Unknown,
    InProgress,
    TurnEnded,
}

#[derive(Deserialize)]
struct Line {
    timestamp: Option<String>,
    #[serde(rename = "type")]
    kind: Option<String>,
    payload: Option<Payload>,
}

#[derive(Deserialize)]
struct Payload {
    #[serde(rename = "type")]
    kind: Option<Value>,
    id: Option<Value>,
    cwd: Option<Value>,
    model: Option<Value>,
    source: Option<Value>,
    call_id: Option<Value>,
    info: Option<Value>,
    rate_limits: Option<Value>,
    thread_settings: Option<Value>,
}

impl Rollout {
    pub fn apply(&mut self, line: &str) {
        let Ok(line) = serde_json::from_str::<Line>(line) else {
            return;
        };
        let at = line.timestamp.as_deref().and_then(parse_timestamp);
        if self.first_record_at.is_none() {
            self.first_record_at = at;
        }
        let Some(payload) = line.payload else {
            return;
        };
        let item = payload.kind.as_ref().and_then(Value::as_str).unwrap_or("");
        match (line.kind.as_deref().unwrap_or(""), item) {
            ("session_meta", _) => self.apply_meta(&payload),
            ("turn_context", _) => {
                if let Some(model) = str_of(&payload.model) {
                    self.model = Some(model.to_owned());
                }
                if let Some(cwd) = str_of(&payload.cwd) {
                    self.cwd = Some(PathBuf::from(cwd));
                }
            }
            ("event_msg", "token_count") => self.apply_token_count(&payload, at),
            ("event_msg", "thread_settings_applied") => {
                let settings = payload.thread_settings.as_ref();
                if let Some(model) = settings
                    .and_then(|t| t.get("model"))
                    .and_then(Value::as_str)
                {
                    self.model = Some(model.to_owned());
                }
            }
            ("event_msg", "task_started" | "user_message") => self.phase = Phase::InProgress,
            ("event_msg", "task_complete" | "turn_aborted") => {
                self.phase = Phase::TurnEnded;
                self.pending_calls.clear();
            }
            ("response_item", kind) => {
                self.phase = Phase::InProgress;
                let call_id = str_of(&payload.call_id);
                match (kind, call_id) {
                    ("function_call" | "custom_tool_call" | "local_shell_call", Some(id)) => {
                        self.pending_calls.push(id.to_owned());
                    }
                    ("function_call_output" | "custom_tool_call_output", Some(id)) => {
                        self.pending_calls.retain(|pending| pending != id);
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    pub fn tail(&self) -> Tail {
        if !self.pending_calls.is_empty() {
            return Tail::ToolCallPending;
        }
        match self.phase {
            Phase::Unknown => Tail::Unknown,
            Phase::InProgress => Tail::InProgress,
            Phase::TurnEnded => Tail::TurnEnded,
        }
    }

    pub fn take_readings(&mut self) -> Vec<WindowReading> {
        std::mem::take(&mut self.readings)
    }

    fn apply_meta(&mut self, payload: &Payload) {
        if self.session_id.is_some() {
            return;
        }
        if let Some(id) = str_of(&payload.id) {
            self.session_id = Some(id.to_owned());
        }
        if let Some(cwd) = str_of(&payload.cwd) {
            self.cwd = Some(PathBuf::from(cwd));
        }
        self.subagent = payload
            .source
            .as_ref()
            .is_some_and(|source| source.get("subagent").is_some());
    }

    fn count_up_to(&mut self, total: TokenTotals) {
        let none = TokenTotals::default();
        let started_over = self.counted.saturating_sub(total) != none;
        let before = if started_over { none } else { self.counted };
        self.counted = total;
        let grown = total.saturating_sub(before);
        self.tokens = self.tokens.saturating_add(grown);
    }

    fn apply_token_count(&mut self, payload: &Payload, at: Option<UnixMillis>) {
        if let Some(info) = payload.info.as_ref().filter(|info| info.is_object()) {
            self.last_tokens = info.get("last_token_usage").and_then(token_totals);
            if let Some(total) = info.get("total_token_usage").and_then(token_totals) {
                self.count_up_to(total);
            }
            if let Some(window) = info.get("model_context_window").and_then(Value::as_u64) {
                self.context_window = Some(window);
            }
        }
        let (Some(limits), Some(at)) = (payload.rate_limits.as_ref(), at) else {
            return;
        };
        let limit_id = limits.get("limit_id").and_then(Value::as_str).unwrap_or("");
        if !matches!(limit_id, "" | "codex") {
            return;
        }
        if let Some(plan) = limits.get("plan_type").and_then(Value::as_str) {
            self.plan = Some(plan.to_owned());
        }
        let windows = [
            ("primary", WindowKind::CodexPrimary),
            ("secondary", WindowKind::CodexSecondary),
        ];
        for (key, window) in windows {
            if let Some(reading) = limits.get(key).and_then(|w| window_reading(window, w, at)) {
                self.readings.push(reading);
            }
        }
    }
}

fn str_of(value: &Option<Value>) -> Option<&str> {
    value.as_ref().and_then(Value::as_str)
}

fn token_totals(usage: &Value) -> Option<TokenTotals> {
    let field = |key| usage.get(key).and_then(Value::as_u64).unwrap_or(0);
    let input = usage.get("input_tokens")?.as_u64()?;
    let cache_read = field("cached_input_tokens");
    let cache_write = field("cache_write_input_tokens");
    Some(TokenTotals {
        input: input.saturating_sub(cache_read).saturating_sub(cache_write),
        output: field("output_tokens"),
        cache_read,
        cache_write,
        ..TokenTotals::default()
    })
}

fn window_reading(window: WindowKind, w: &Value, at: UnixMillis) -> Option<WindowReading> {
    let used = w.get("used_percent")?.as_f64()?;
    let length_s = w
        .get("window_minutes")
        .and_then(Value::as_u64)
        .and_then(|minutes| u32::try_from(minutes.checked_mul(60)?).ok());
    let resets_at = match w.get("resets_at").and_then(Value::as_u64) {
        Some(secs) => Some(secs.saturating_mul(1000)),
        None => w
            .get("resets_in_seconds")
            .and_then(Value::as_u64)
            .map(|secs| at.0.saturating_add(secs.saturating_mul(1000))),
    };
    Some(WindowReading {
        window,
        length_s,
        reading: Reading {
            used: Percent::new(used as f32),
            resets_at: resets_at.map(|ms| ResetTime::Reported { at: UnixMillis(ms) }),
            source: ReadingSource::CodexSessionLog,
            observed_at: at,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_total_that_falls_means_the_counter_started_over() {
        let mut rollout = Rollout::default();
        for total in [900, 1000, 0, 7] {
            rollout.apply(&count(total, total));
        }
        assert_eq!(rollout.tokens.input, 1007);
    }

    fn count(total: u64, last: u64) -> String {
        format!(
            r#"{{"timestamp":"2026-01-05T09:00:00Z","type":"event_msg","payload":{{"type":"token_count","info":{{"total_token_usage":{{"input_tokens":{total}}},"last_token_usage":{{"input_tokens":{last}}}}}}}}}"#
        )
    }
}

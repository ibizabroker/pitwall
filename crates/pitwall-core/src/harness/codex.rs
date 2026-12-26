use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::Value;

use crate::collector::{
    AccountInfo, CollectError, Collector, Ctx, Demand, Partial, ReadingUpdate, Tail,
    TranscriptState,
};
use crate::harness::{self, FileStamp, Homes, JsonlTail, parse_timestamp};
use crate::settings::DaemonSettings;
use crate::snapshot::{
    AccountId, Harness, Reading, ReadingSource, ResetTime, TokenTotals, WindowKind,
};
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

const HORIZON_MS: u64 = 7 * 24 * 3600 * 1000;
const SCAN_EVERY: Duration = Duration::from_secs(10);
const ARCHIVE_SCAN_EVERY: Duration = Duration::from_secs(300);

pub struct CodexReader {
    homes: Homes,
    files: HashMap<PathBuf, Followed>,
    scanned_at: Option<Instant>,
    archive_scanned_at: Option<Instant>,
    sent: HashMap<(PathBuf, WindowKind), UnixMillis>,
    plans: HashMap<PathBuf, String>,
    buf: Vec<u8>,
}

struct Followed {
    account: AccountId,
    archived: bool,
    tail: JsonlTail,
    stamp: Option<FileStamp>,
    rollout: Rollout,
    seen: Option<FileStamp>,
}

impl CodexReader {
    pub fn new(_settings: &DaemonSettings, homes: Homes) -> Self {
        Self {
            homes,
            files: HashMap::new(),
            scanned_at: None,
            archive_scanned_at: None,
            sent: HashMap::new(),
            plans: HashMap::new(),
            buf: Vec::new(),
        }
    }

    fn discover(&mut self, accounts: &[AccountId], ctx: &Ctx) {
        let due = |last: Option<Instant>, every| last.is_none_or(|at| ctx.now >= at + every);
        let cutoff = ctx.wall.0.saturating_sub(HORIZON_MS);
        if due(self.scanned_at, SCAN_EVERY) {
            self.scanned_at = Some(ctx.now);
            for account in accounts {
                for path in recent_day_files(&account.dir.join("sessions"), cutoff) {
                    self.follow(path, account, false, cutoff);
                }
            }
        }
        if due(self.archive_scanned_at, ARCHIVE_SCAN_EVERY) {
            self.archive_scanned_at = Some(ctx.now);
            for account in accounts {
                for path in rollouts_in(&account.dir.join("archived_sessions")) {
                    self.follow(path, account, true, cutoff);
                }
            }
        }
    }

    fn follow(&mut self, path: PathBuf, account: &AccountId, archived: bool, cutoff: u64) {
        if self.files.contains_key(&path) {
            return;
        }
        if harness::stamp(&path).is_ok_and(|stamp| stamp.mtime.0 >= cutoff) {
            let followed = Followed {
                account: account.clone(),
                archived,
                tail: JsonlTail::new(path.clone()),
                stamp: None,
                rollout: Rollout::default(),
                seen: None,
            };
            self.files.insert(path, followed);
        }
    }
}

impl Followed {
    fn refresh_and_keep(&mut self, path: &Path, cutoff: u64, buf: &mut Vec<u8>) -> bool {
        let Ok(stamp) = harness::stamp(path) else {
            return false;
        };
        if self.stamp != Some(stamp) {
            let only_appended = |old: FileStamp| {
                (old.dev, old.inode) == (stamp.dev, stamp.inode)
                    && old.len <= stamp.len
                    && self.tail.still_fits()
            };
            if !self.seen.is_none_or(only_appended) {
                self.tail = JsonlTail::new(path.to_path_buf());
                self.rollout = Rollout::default();
            }
            self.seen = Some(stamp);
            let rollout = &mut self.rollout;
            if self
                .tail
                .read_lines(buf, |line| rollout.apply(line))
                .is_err()
            {
                return false;
            }
            if !self.tail.capped() {
                self.stamp = Some(stamp);
            }
        }
        stamp.mtime.0 >= cutoff
    }

    fn transcript(&self, path: &Path) -> Option<TranscriptState> {
        let rollout = &self.rollout;
        if self.archived || rollout.subagent {
            return None;
        }
        Some(TranscriptState {
            account: self.account.clone(),
            session_id: rollout.session_id.clone()?,
            path: path.to_path_buf(),
            cwd: rollout.cwd.clone(),
            first_record_at: rollout.first_record_at,
            last_write: self.stamp?.mtime,
            tail: rollout.tail(),
            tail_at: None,
            tokens: rollout.tokens,
            tokens_by_model: Vec::new(),
            model: rollout.model.clone(),
            reported_cost: None,
            own_cost: None,
            reading: false,
            today: None,
        })
    }
}

impl Collector for CodexReader {
    fn name(&self) -> &'static str {
        "codex"
    }

    fn cadence(&self, demand: &Demand) -> Option<Duration> {
        demand.interval(Duration::from_secs(2), Duration::from_secs(10))
    }

    fn sample(&mut self, ctx: &Ctx, out: &mut Vec<Partial>) -> Result<(), CollectError> {
        let accounts = self.homes.accounts(Harness::Codex, ctx.agent_dirs);
        self.discover(&accounts, ctx);
        let cutoff = ctx.wall.0.saturating_sub(HORIZON_MS);
        let buf = &mut self.buf;
        self.files
            .retain(|path, followed| followed.refresh_and_keep(path, cutoff, buf));
        self.buf = Vec::new();

        let mut newest: HashMap<(PathBuf, WindowKind), (ReadingUpdate, Option<String>)> =
            HashMap::new();
        let mut transcripts = Vec::new();
        for (path, followed) in &mut self.files {
            for found in followed.rollout.take_readings() {
                let key = (followed.account.dir.clone(), found.window);
                let at = found.reading.observed_at;
                if self.sent.get(&key).is_some_and(|sent| *sent >= at)
                    || newest
                        .get(&key)
                        .is_some_and(|(u, _)| u.reading.observed_at >= at)
                {
                    continue;
                }
                let update = ReadingUpdate {
                    account: followed.account.clone(),
                    window: found.window,
                    length_s: found.length_s,
                    reading: found.reading,
                    extra: None,
                };
                newest.insert(key, (update, followed.rollout.plan.clone()));
            }
            transcripts.extend(followed.transcript(path));
        }
        transcripts.sort_by(|a, b| a.path.cmp(&b.path));

        let mut readings = Vec::new();
        for (key, (update, plan)) in newest {
            self.sent.insert(key, update.reading.observed_at);
            if let Some(plan) = plan {
                self.plans.insert(update.account.dir.clone(), plan);
            }
            readings.push(update);
        }
        let rows = accounts
            .into_iter()
            .map(|id| AccountInfo {
                plan: self.plans.get(&id.dir).cloned(),
                id,
                email: None,
                extra: None,
            })
            .collect();

        out.push(Partial::Transcripts {
            harness: Harness::Codex,
            rows: transcripts,
        });
        if !readings.is_empty() {
            out.push(Partial::Readings(readings));
        }
        out.push(Partial::Accounts {
            harness: Harness::Codex,
            rows,
        });
        Ok(())
    }
}

fn recent_day_files(sessions: &Path, cutoff: u64) -> Vec<PathBuf> {
    let oldest = civil_from_days(i64::try_from(cutoff / 86_400_000).unwrap_or(0) - 1);
    let mut files = Vec::new();
    for (year, year_dir) in numbered_dirs(sessions) {
        if year < oldest.0 {
            continue;
        }
        for (month, month_dir) in numbered_dirs(&year_dir) {
            if (year, month) < (oldest.0, oldest.1) {
                continue;
            }
            for (day, day_dir) in numbered_dirs(&month_dir) {
                if (year, month, day) >= oldest {
                    files.extend(rollouts_in(&day_dir));
                }
            }
        }
    }
    files
}

fn numbered_dirs(dir: &Path) -> Vec<(i64, PathBuf)> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter_map(|entry| {
            let number = entry.file_name().to_str()?.parse().ok()?;
            Some((number, entry.path()))
        })
        .collect()
}

fn rollouts_in(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter(|entry| {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            name.starts_with("rollout-") && name.ends_with(".jsonl")
        })
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
        .map(|entry| entry.path())
        .collect()
}

fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn following(path: &Path) -> Followed {
        Followed {
            account: AccountId {
                harness: Harness::Codex,
                dir: path.parent().unwrap().into(),
            },
            archived: false,
            tail: JsonlTail::new(path.to_path_buf()),
            stamp: None,
            rollout: Rollout::default(),
            seen: None,
        }
    }

    #[test]
    fn a_rollout_longer_than_one_read_is_read_to_the_end_while_idle() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("rollout-x.jsonl");
        let filler = format!(
            r#"{{"type":"response_item","payload":{{"type":"message","content":"{}"}}}}"#,
            "y".repeat(1 << 20)
        );
        let mut text = format!("{}\n", filler).repeat(20);
        text.push_str(r#"{"timestamp":"2026-01-05T09:00:00Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":1000,"output_tokens":10}}}}"#);
        text.push_str("\n{\"type\":\"event_msg\",\"payload\":{\"type\":\"task_complete\"}}\n");
        fs::write(&path, text).unwrap();
        let mut followed = following(&path);

        for _ in 0..3 {
            followed.refresh_and_keep(&path, 0, &mut Vec::new());
        }

        assert_eq!(followed.rollout.tokens.input, 1000);
        assert_eq!(followed.rollout.tail(), Tail::TurnEnded);
    }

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

    fn turn(model: &str) -> String {
        format!(r#"{{"type":"turn_context","payload":{{"model":"{model}"}}}}"#)
    }

    #[test]
    fn a_replaced_file_is_counted_once() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("rollout.jsonl");
        let copy = dir.path().join("copy.jsonl");
        let text = [turn("big"), count(500, 500), count(1000, 500)].join("\n") + "\n";
        fs::write(&path, &text).unwrap();
        let mut followed = following(&path);
        let mut read = || {
            followed.refresh_and_keep(&path, 0, &mut Vec::new());
            followed.rollout.tokens.input
        };
        assert_eq!(read(), 1000);

        fs::write(&copy, &text).unwrap();
        fs::rename(&copy, &path).unwrap();
        assert_eq!(read(), 1000, "a copy took its place");

        fs::write(&path, count(700, 700) + "\n").unwrap();
        assert_eq!(read(), 700, "it was cut short");
    }

    #[test]
    fn civil_dates_round_trip_through_day_numbers() {
        for days in [-1, 0, 59, 19_723, 20_415, 30_000] {
            let (y, m, d) = civil_from_days(days);
            assert_eq!(harness::days_from_civil(y, m, d), days);
        }
        assert_eq!(civil_from_days(20_415), (2025, 11, 23));
    }
}

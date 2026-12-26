use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Instant;

use pitwall_core::collector::{Ctx, Partial, ReadingUpdate, Tail, TranscriptState};
use pitwall_core::harness::codex::{CodexReader, Rollout, WindowReading};
use pitwall_core::harness::{Homes, parse_timestamp};
use pitwall_core::snapshot::{Harness, Reading, ReadingSource, ResetTime, TokenTotals, WindowKind};
use pitwall_core::units::{Percent, UnixMillis};
use pitwall_core::{Collector, DaemonSettings};

fn fixture(name: &str) -> String {
    let path = format!(
        "{}/tests/fixtures/harness-codex/{name}",
        env!("CARGO_MANIFEST_DIR")
    );
    fs::read_to_string(path).unwrap()
}

struct Sampled {
    transcripts: Vec<TranscriptState>,
    readings: Vec<ReadingUpdate>,
    plan: Option<String>,
}

fn sample(reader: &mut CodexReader, home: &Path, wall: UnixMillis) -> Sampled {
    let agent_dirs = [(Harness::Codex, home.to_path_buf())];
    let ctx = Ctx {
        now: Instant::now(),
        wall,
        dt: None,
        agent_dirs: &agent_dirs,
    };
    let mut out = Vec::new();
    reader.sample(&ctx, &mut out).unwrap();
    let mut sampled = Sampled {
        transcripts: Vec::new(),
        readings: Vec::new(),
        plan: None,
    };
    for partial in out {
        match partial {
            Partial::Transcripts {
                harness: Harness::Codex,
                rows,
            } => {
                sampled.transcripts = rows;
            }
            Partial::Readings(rows) => {
                sampled.readings = rows;
            }
            Partial::Accounts {
                harness: Harness::Codex,
                rows,
            } => {
                let [row] = rows.try_into().expect("only the test's account");
                sampled.plan = row.plan;
            }
            other => panic!("unexpected partial {other:?}"),
        }
    }
    sampled
}

#[test]
fn follows_live_rollouts_and_takes_readings_from_archived_ones() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join(".codex-test");
    let day = home.join("sessions/2026/01/05");
    let old_day = home.join("sessions/2025/06/01");
    fs::create_dir_all(&day).unwrap();
    fs::create_dir_all(&old_day).unwrap();
    fs::create_dir_all(home.join("archived_sessions")).unwrap();
    let live: PathBuf = day.join("rollout-2026-01-05T09-00-00-a.jsonl");
    fs::write(&live, fixture("turn-ended.jsonl")).unwrap();
    fs::write(
        old_day.join("rollout-2025-06-01T09-00-00-b.jsonl"),
        fixture("tool-pending.jsonl"),
    )
    .unwrap();
    fs::write(
        home.join("archived_sessions/rollout-2026-01-05T11-00-00-c.jsonl"),
        fixture("buckets.jsonl"),
    )
    .unwrap();
    let wall = parse_timestamp("2026-01-05T12:00:00Z").unwrap();
    let mut reader = CodexReader::new(&DaemonSettings::default(), Homes::default());

    let first = sample(&mut reader, &home, wall);

    assert_eq!(
        first.transcripts.len(),
        1,
        "only the live, recent rollout is a transcript"
    );
    let row = &first.transcripts[0];
    assert_eq!(row.path, live);
    assert_eq!(row.session_id, "0193a000-0000-7000-8000-000000000001");
    assert_eq!(row.tail, Tail::TurnEnded);
    assert_eq!(row.model.as_deref(), Some("model-a"));
    let mut windows: Vec<_> = first
        .readings
        .iter()
        .map(|r| (r.window, r.reading.used.get()))
        .collect();
    windows.sort_by_key(|(w, _)| *w as u8);
    assert_eq!(
        windows,
        vec![
            (WindowKind::CodexPrimary, 7.0),
            (WindowKind::CodexSecondary, 40.0)
        ]
    );
    assert_eq!(first.plan.as_deref(), Some("plus"));

    let second = sample(&mut reader, &home, wall);
    assert!(second.readings.is_empty(), "a Reading is sent once");
    assert_eq!(second.transcripts.len(), 1);

    let mut file = OpenOptions::new().append(true).open(&live).unwrap();
    writeln!(
        file,
        r#"{{"timestamp":"2026-01-05T12:00:00Z","type":"event_msg","payload":{{"type":"task_started","turn_id":"t2"}}}}"#
    )
    .unwrap();
    let third = sample(&mut reader, &home, wall);
    assert_eq!(third.transcripts[0].tail, Tail::InProgress);
}

fn rollout(name: &str) -> Rollout {
    let mut rollout = Rollout::default();
    for line in fixture(name).lines() {
        rollout.apply(line);
    }
    rollout
}

#[test]
fn a_finished_turn_gives_meta_and_turn_ended() {
    let r = rollout("turn-ended.jsonl");

    assert_eq!(
        r.session_id.as_deref(),
        Some("0193a000-0000-7000-8000-000000000001")
    );
    assert_eq!(r.cwd, Some(PathBuf::from("/work/demo")));
    assert_eq!(r.model.as_deref(), Some("model-a"));
    assert_eq!(r.first_record_at, parse_timestamp("2026-01-05T09:00:00Z"));
    assert!(!r.subagent);
    assert_eq!(r.tail(), Tail::TurnEnded);
}

#[test]
fn an_unanswered_tool_call_is_pending_and_a_torn_last_line_is_ignored() {
    let r = rollout("tool-pending.jsonl");

    assert_eq!(r.tail(), Tail::ToolCallPending);
    assert_eq!(r.cwd, Some(PathBuf::from("/work/other")));
    assert_eq!(r.model, None);
    assert_eq!(r.tokens, TokenTotals::default(), "its counts are null");
    assert!(r.readings.is_empty(), "its limits are null");
}

#[test]
fn thread_settings_name_the_model_before_the_first_turn() {
    let mut r = Rollout::default();
    r.apply(r#"{"timestamp":"2026-01-05T09:00:00Z","type":"event_msg","payload":{"type":"thread_settings_applied","thread_settings":{"model":"model-b","cwd":"/work/demo"}}}"#);

    assert_eq!(r.model.as_deref(), Some("model-b"));
    assert_eq!(r.tail(), Tail::Unknown);
}

fn at(s: &str) -> UnixMillis {
    parse_timestamp(s).unwrap()
}

fn reading(
    window: WindowKind,
    length_s: u32,
    used: f32,
    resets_ms: u64,
    observed: &str,
) -> WindowReading {
    WindowReading {
        window,
        length_s: Some(length_s),
        reading: Reading {
            used: Percent::new(used),
            resets_at: Some(ResetTime::Reported {
                at: UnixMillis(resets_ms),
            }),
            source: ReadingSource::CodexSessionLog,
            observed_at: at(observed),
        },
    }
}

#[test]
fn token_count_gives_tokens_without_cache_in_input_and_both_windows() {
    let mut r = rollout("turn-ended.jsonl");

    assert_eq!(
        r.tokens,
        TokenTotals {
            input: 300,
            output: 50,
            cache_read: 600,
            cache_write: 100,
            ..TokenTotals::default()
        }
    );
    assert_eq!(
        r.last_tokens,
        Some(TokenTotals {
            input: 100,
            output: 10,
            cache_read: 300,
            cache_write: 0,
            ..TokenTotals::default()
        })
    );
    assert_eq!(r.context_window, Some(200_000));
    assert_eq!(r.plan.as_deref(), Some("plus"));
    let observed = "2026-01-05T09:00:05Z";
    assert_eq!(
        r.take_readings(),
        vec![
            reading(
                WindowKind::CodexPrimary,
                18_000,
                12.5,
                1_767_618_000_000,
                observed
            ),
            reading(
                WindowKind::CodexSecondary,
                604_800,
                40.0,
                1_768_000_000_000,
                observed
            ),
        ]
    );
    assert!(r.take_readings().is_empty());
}

#[test]
fn only_the_main_bucket_counts_and_relative_resets_are_anchored_to_the_record() {
    let r = rollout("buckets.jsonl");

    assert!(r.subagent);
    assert_eq!(r.tail(), Tail::TurnEnded);
    let observed = at("2026-01-05T11:00:02Z");
    assert_eq!(
        r.readings,
        vec![reading(
            WindowKind::CodexPrimary,
            18_000,
            7.0,
            observed.0 + 3_600_000,
            "2026-01-05T11:00:02Z"
        )]
    );
}

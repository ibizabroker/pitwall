use std::fs;
use std::path::PathBuf;

use pitwall_core::collector::Tail;
use pitwall_core::harness::codex::{Rollout, WindowReading};
use pitwall_core::harness::parse_timestamp;
use pitwall_core::snapshot::{Reading, ReadingSource, ResetTime, TokenTotals, WindowKind};
use pitwall_core::units::{Percent, UnixMillis};

fn fixture(name: &str) -> String {
    let path = format!(
        "{}/tests/fixtures/harness-codex/{name}",
        env!("CARGO_MANIFEST_DIR")
    );
    fs::read_to_string(path).unwrap()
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

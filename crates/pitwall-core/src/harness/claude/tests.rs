use super::*;
use crate::snapshot::Harness;

const CONFIG: &str = include_str!("../../../tests/fixtures/harness-claude/claude.json");

fn account() -> AccountId {
    AccountId {
        harness: Harness::ClaudeCode,
        dir: PathBuf::from("/home/someone/.claude"),
    }
}

#[test]
fn config_file_sits_beside_the_default_dir_and_inside_any_other() {
    assert_eq!(
        config_file(Path::new("/home/someone/.claude")),
        PathBuf::from("/home/someone/.claude.json")
    );
    assert_eq!(
        config_file(Path::new("/home/someone/.claude-work")),
        PathBuf::from("/home/someone/.claude-work/.claude.json")
    );
}

#[test]
fn the_cached_limits_become_readings_of_when_they_were_fetched() {
    let facts = parse_config(CONFIG.as_bytes(), &account()).unwrap();

    let fetched_at = UnixMillis(1_766_271_600_000);
    assert_eq!(facts.fetched_at, Some(fetched_at));
    let of = |window, length_s, used, resets_at: Option<u64>| ReadingUpdate {
        account: account(),
        window,
        length_s: Some(length_s),
        reading: Reading {
            used: Percent::new(used),
            resets_at: resets_at.map(|at| ResetTime::Reported { at: UnixMillis(at) }),
            source: ReadingSource::ClaudeConfigCache,
            observed_at: fetched_at,
        },
        extra: None,
    };
    assert_eq!(
        facts.readings,
        [
            of(
                WindowKind::ClaudeFiveHour,
                18_000,
                12.9,
                Some(1_766_296_800_000)
            ),
            of(
                WindowKind::ClaudeSevenDay,
                604_800,
                50.3,
                Some(1_766_293_200_250)
            ),
            of(
                WindowKind::ClaudeSevenDaySonnet,
                604_800,
                100.0,
                Some(1_766_552_400_000)
            ),
        ]
    );
}

#[test]
fn account_info_keeps_only_email_plan_and_extra_usage() {
    let facts = parse_config(CONFIG.as_bytes(), &account()).unwrap();

    let expected = AccountInfo {
        id: account(),
        email: Some("someone@example.com".into()),
        plan: Some("default_claude_max_20x".into()),
        extra: Some(ExtraUsage {
            used: Usd(12_340_000),
            limit: Some(Usd(50_000_000)),
            resets_at: None,
        }),
    };
    assert_eq!(facts.info, expected);
}

#[test]
fn extra_usage_in_dollars_and_turned_off() {
    let dollars = br#"{"cachedUsageUtilization":{"fetchedAtMs":1,"utilization":
        {"extra_usage":{"used_dollars":3.5,"limit_dollars":20}}}}"#;
    let off = br#"{"cachedUsageUtilization":{"fetchedAtMs":1,"utilization":
        {"extra_usage":{"is_enabled":false,"used_credits":10}}}}"#;

    let extra = |bytes: &[u8]| parse_config(bytes, &account()).unwrap().info.extra;
    assert_eq!(
        extra(dollars),
        Some(ExtraUsage {
            used: Usd(3_500_000),
            limit: Some(Usd(20_000_000)),
            resets_at: None
        })
    );
    assert_eq!(extra(off), None);
}

#[test]
fn a_config_without_a_cache_has_no_readings() {
    let facts = parse_config(br#"{"oauthAccount":{"emailAddress":"a@b.c"}}"#, &account()).unwrap();
    assert_eq!(facts.fetched_at, None);
    assert!(facts.readings.is_empty());

    let no_time = br#"{"cachedUsageUtilization":{"utilization":{"five_hour":
        {"utilization":40,"resets_at":null}}}}"#;
    assert!(
        parse_config(no_time, &account())
            .unwrap()
            .readings
            .is_empty()
    );
    assert_eq!(parse_config(b"not json", &account()), None);
}

#[test]
fn a_key_in_an_unexpected_shape_does_not_hide_the_rest() {
    let bytes = br#"{"oauthAccount":"gone","cachedUsageUtilization":{"fetchedAtMs":5,
        "utilization":{"five_hour":[1,2],"seven_day":{"utilization":20},"extra_usage":7}}}"#;

    let facts = parse_config(bytes, &account()).unwrap();
    assert_eq!(facts.info.email, None);
    assert_eq!(facts.readings.len(), 1);
    assert_eq!(facts.readings[0].window, WindowKind::ClaudeSevenDay);
    assert_eq!(facts.readings[0].reading.used, Percent::new(20.0));
}

const SESSION: &str = include_str!("../../../tests/fixtures/harness-claude/session.jsonl");

fn parse(lines: &[&str]) -> TranscriptParse {
    let mut parse = TranscriptParse::default();
    for line in lines {
        parse.feed(line);
    }
    parse
}

fn assistant(id: &str, stop: &str, blocks: &str) -> String {
    format!(
        r#"{{"type":"assistant","message":{{"id":"{id}","model":"m","stop_reason":{stop},"content":[{blocks}]}}}}"#
    )
}

fn tool_use(id: &str, name: &str) -> String {
    format!(r#"{{"type":"tool_use","id":"{id}","name":"{name}","input":{{}}}}"#)
}

fn tool_result(id: &str) -> String {
    format!(
        r#"{{"type":"user","message":{{"content":[{{"type":"tool_result","tool_use_id":"{id}","content":"ok"}}]}}}}"#
    )
}

const PROMPT: &str = r#"{"type":"user","message":{"role":"user","content":"go on"}}"#;
const TEXT: &str = r#"{"type":"text","text":"done"}"#;

#[test]
fn transcript_tokens_count_each_message_once() {
    let parse = parse(&SESSION.lines().collect::<Vec<_>>());

    let expected = TokenTotals {
        input: 15,
        output: 27,
        cache_read: 2300,
        cache_write: 340,
        ..TokenTotals::default()
    };
    assert_eq!(parse.tokens(), expected);
}

#[test]
fn cache_writes_kept_for_an_hour_are_counted_apart() {
    let message = |id: &str, by_length: &str| {
        format!(
            r#"{{"type":"assistant","message":{{"id":"{id}","model":"m","usage":{{"cache_creation_input_tokens":50{by_length}}}}}}}"#
        )
    };
    let lines = [
        message(
            "a",
            r#","cache_creation":{"ephemeral_5m_input_tokens":20,"ephemeral_1h_input_tokens":30}"#,
        ),
        message("b", r#","cache_creation":{"ephemeral_1h_input_tokens":50}"#),
        message("c", r#","cache_creation":null"#),
        message("d", ""),
    ];
    let tokens = parse(&lines.each_ref().map(String::as_str)).tokens();
    assert_eq!((tokens.cache_write, tokens.cache_write_1h), (200, 80));
}

#[test]
fn transcript_keeps_last_real_model_first_cwd_and_first_time() {
    let parse = parse(&SESSION.lines().collect::<Vec<_>>());

    assert_eq!(parse.model(), Some("claude-sonnet-5-5"));
    assert_eq!(parse.cwd(), Some(Path::new("/home/someone/repo")));
    assert_eq!(parse.first_record_at(), Some(UnixMillis(1_766_224_800_000)));
    assert_eq!(parse.tail(), Tail::TurnEnded);
}

#[test]
fn the_tail_says_whether_the_agent_works_waits_or_has_ended_its_turn() {
    const SIDECHAIN: &str = r#"{"type":"user","isSidechain":true,"message":{"content":"sub"}}"#;
    const META: &str = r#"{"type":"user","isMeta":true,"message":{"content":"caveat"}}"#;
    const MARKER: &str = r#"{"type":"system","subtype":"turn_duration","durationMs":5}"#;
    const STARTED: &str = r#"{"type":"call-started","toolUseId":"t1","name":"Bash"}"#;
    const INTERRUPT: &str = r#"{"type":"user","message":{"content":[{"type":"text","text":"[Request interrupted by user for tool use]"}]}}"#;
    const COMMAND: &str =
        r#"{"type":"user","message":{"content":"<command-name>/model</command-name>"}}"#;
    const OUTPUT: &str = r#"{"type":"user","message":{"content":"<local-command-stdout>Set</local-command-stdout>"}}"#;
    const COMPACTED: &str =
        r#"{"type":"user","isCompactSummary":true,"message":{"content":"so far"}}"#;
    const SKILL: &str =
        r#"{"type":"user","message":{"content":"<command-message>pr</command-message>"}}"#;
    let answer = &assistant("a", r#""end_turn""#, TEXT);
    let later_answer = &assistant("b", r#""end_turn""#, TEXT);
    let streaming = &assistant("a", "null", TEXT);
    let calls = |blocks: &[String]| assistant("a", r#""tool_use""#, &blocks.join(","));
    let bash = &calls(&[tool_use("t1", "Bash")]);
    let subagent = &calls(&[tool_use("t1", "Agent")]);
    let subagent_and_edit = &calls(&[tool_use("t2", "Task"), tool_use("t3", "Edit")]);
    let answered = &tool_result("t1");

    let cases: [(Tail, &[&[&str]]); 4] = [
        (Tail::Unknown, &[&[], &["not json", r#"{"type":"mode"}"#]]),
        (
            Tail::InProgress,
            &[
                &[PROMPT],
                &[PROMPT, streaming],
                &[PROMPT, STARTED, bash],
                &[PROMPT, bash, answered],
                &[PROMPT, subagent],
                &[PROMPT, COMMAND, OUTPUT],
                &[PROMPT, COMPACTED],
                &[PROMPT, answer, SKILL],
            ],
        ),
        (
            Tail::ToolCallPending,
            &[
                &[PROMPT, bash],
                &[PROMPT, subagent_and_edit],
                &[PROMPT, bash, COMMAND],
            ],
        ),
        (
            Tail::TurnEnded,
            &[
                &[PROMPT, answer],
                &[PROMPT, MARKER],
                &[PROMPT, bash, INTERRUPT],
                &[PROMPT, bash, later_answer],
                &[PROMPT, answer, SIDECHAIN, META],
                &[PROMPT, answer, COMMAND, OUTPUT],
                &[COMMAND],
                &[PROMPT, COMPACTED, COMMAND],
            ],
        ),
    ];
    for (tail, transcripts) in cases {
        for lines in transcripts {
            assert_eq!(parse(lines).tail(), tail, "{lines:#?}");
        }
    }
}

#[test]
fn the_tail_is_as_old_as_the_record_that_decides_it() {
    let end = r#"{"type":"system","subtype":"turn_duration","timestamp":"1970-01-01T00:00:05Z"}"#;
    let command = r#"{"type":"user","timestamp":"1970-01-01T00:00:09Z","message":{"content":"<command-name>/model</command-name>"}}"#;
    let ledger = r#"{"type":"cost-state","timestamp":"1970-01-01T00:00:10Z"}"#;

    let parsed = parse(&[PROMPT, end, command, ledger]);
    assert_eq!(parsed.tail_at(), Some(UnixMillis(5_000)));
}

#[test]
fn a_line_longer_than_one_read_does_not_stop_the_transcript_early() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("s.jsonl");
    let call = assistant("a", r#""tool_use""#, &tool_use("t1", "Bash"));
    let huge = tool_result("t1").replace("\"ok\"", &format!("\"{}\"", "x".repeat(17 << 20)));
    let answer = assistant("b", r#""end_turn""#, TEXT);
    let marker = r#"{"type":"system","subtype":"turn_duration"}"#;
    std::fs::write(
        &path,
        format!("{PROMPT}\n{call}\n{huge}\n{answer}\n{marker}\n"),
    )
    .unwrap();

    let mut followed = Followed::from_top(path.as_path());
    for _ in 0..3 {
        followed.refresh(&path, &mut Vec::new()).unwrap();
    }

    assert!(followed.caught_up);
    assert_eq!(followed.parse.tail(), Tail::TurnEnded);
}

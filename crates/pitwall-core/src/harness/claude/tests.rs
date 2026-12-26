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
const SUBAGENT: &str = include_str!("../../../tests/fixtures/harness-claude/subagent.jsonl");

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
fn tokens_split_by_the_model_of_each_message_including_subagents() {
    let session = parse(&SESSION.lines().collect::<Vec<_>>());
    let subagent = parse(&SUBAGENT.lines().collect::<Vec<_>>());

    let split = session_tokens_by_model(&session, [&subagent]);
    let models: Vec<&str> = split.iter().map(|used| used.model.as_str()).collect();
    assert_eq!(
        models,
        ["claude-haiku-5-5", "claude-opus-5-5", "claude-sonnet-5-5"]
    );
    let sum = split.iter().fold(TokenTotals::default(), |total, used| {
        total.saturating_add(used.tokens)
    });
    assert_eq!(sum, session_tokens(&session, [&subagent]));
    assert_eq!(split[0].tokens.input, 100);
}

#[test]
fn usage_without_a_real_model_is_billed_at_the_main_model() {
    let session = parse(&SESSION.lines().collect::<Vec<_>>());
    let synthetic = r#"{"type":"assistant","isSidechain":true,"message":{"id":"m9","model":"<synthetic>","content":[],"usage":{"input_tokens":70}}}"#;
    let subagent = parse(&[synthetic]);

    let split = session_tokens_by_model(&session, [&subagent]);
    let sum = split.iter().fold(TokenTotals::default(), |total, used| {
        total.saturating_add(used.tokens)
    });
    assert_eq!(sum, session_tokens(&session, [&subagent]));
    let main = session_tokens_by_model(&session, []);
    let sonnet = |split: &[ModelUse]| {
        split
            .iter()
            .find(|used| used.model == "claude-sonnet-5-5")
            .unwrap()
            .tokens
            .input
    };
    assert_eq!(sonnet(&split), sonnet(&main) + 70);
}

const MIDNIGHT: UnixMillis = UnixMillis(1_797_897_600_000);

fn spent(id: &str, model: &str, time: &str, input: u64) -> String {
    format!(
        r#"{{"type":"assistant","timestamp":"{time}","message":{{"id":"{id}","model":"{model}","content":[],"usage":{{"input_tokens":{input}}}}}}}"#
    )
}

#[test]
fn today_counts_each_message_once_at_its_first_line_and_model() {
    let main = parse(&[
        &spent("a", "opus", "2026-12-21T23:59:58Z", 100),
        &spent("a", "opus", "2026-12-22T00:00:01Z", 150),
        &spent("b", "opus", "2026-12-22T00:00:02Z", 3),
        &spent("b", "opus", "2026-12-22T00:00:03Z", 7),
    ]);
    let subagent = parse(&[
        &spent("c", "haiku", "2026-12-22T01:00:00Z", 20),
        &spent("d", "<synthetic>", "2026-12-22T01:00:01Z", 1),
    ]);

    let day = session_today(&main, [&subagent], MIDNIGHT).unwrap();
    assert_eq!(day.since, MIDNIGHT);
    assert_eq!(day.tokens.input, 28);
    let split: Vec<(&str, u64)> = day
        .tokens_by_model
        .iter()
        .map(|used| (used.model.as_str(), used.tokens.input))
        .collect();
    assert_eq!(split, [("haiku", 20), ("opus", 8)]);
    assert_eq!(session_tokens(&main, [&subagent]).input, 178);
}

#[test]
fn a_session_that_started_today_has_the_same_usage_today_as_in_total() {
    let main = parse(&SESSION.lines().collect::<Vec<_>>());
    let subagent = parse(&SUBAGENT.lines().collect::<Vec<_>>());

    let day = session_today(&main, [&subagent], UnixMillis(0)).unwrap();
    assert_eq!(day.tokens, session_tokens(&main, [&subagent]));
    assert_eq!(
        day.tokens_by_model,
        session_tokens_by_model(&main, [&subagent])
    );
}

#[test]
fn a_model_that_used_nothing_is_in_neither_split() {
    let main = parse(&[
        &spent("a", "local", "2026-12-22T01:00:00Z", 0),
        &spent("b", "opus", "2026-12-22T01:00:01Z", 5),
    ]);
    let day = session_today(&main, [], MIDNIGHT).unwrap();
    assert_eq!(day.tokens_by_model, session_tokens_by_model(&main, []));
}

#[test]
fn long_prompts_are_kept_apart_even_when_the_length_is_corrected() {
    let time = "2026-12-22T01:00:00Z";
    let main = parse(&[
        &spent("a", "haiku", time, 60_000),
        &spent("b", "haiku", time, 90_000),
        &spent("b", "haiku", time, 100_001),
    ]);
    let split = session_tokens_by_model(&main, []);
    let lengths: Vec<_> = split.iter().map(|u| (u.prompt, u.tokens.input)).collect();
    let expected = [(Prompt::Short, 60_000), (Prompt::Over100K, 100_001)];
    assert_eq!(lengths, expected);
    let day = session_today(&main, [], MIDNIGHT).unwrap();
    assert_eq!(day.tokens_by_model, split);
}

#[test]
fn usage_without_a_time_makes_today_unknown() {
    let main = parse(&[&spent("a", "opus", "not a time", 5)]);
    assert_eq!(session_today(&main, [], MIDNIGHT), None);
}

#[test]
fn an_untouched_transcript_is_reported_again_when_the_day_changes() {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("projects/p");
    fs::create_dir_all(&project).unwrap();
    let line = spent("a", "opus", "2026-12-22T00:00:00Z", 5);
    let path = project.join("s.jsonl");
    fs::write(&path, format!("{line}\n")).unwrap();
    let used_at = parse_timestamp("2026-12-22T00:00:00Z").unwrap();
    fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(UNIX_EPOCH + Duration::from_millis(used_at.0))
        .unwrap();
    let agent_dirs = [(Harness::ClaudeCode, dir.path().to_path_buf())];
    let mut reader = ClaudeReader::new(&DaemonSettings::default(), Homes::default());
    let mut today = |wall: UnixMillis| {
        let ctx = Ctx {
            now: std::time::Instant::now(),
            wall,
            dt: None,
            agent_dirs: &agent_dirs,
        };
        let mut out = Vec::new();
        reader.sample(&ctx, &mut out).unwrap();
        out.into_iter().find_map(|partial| match partial {
            Partial::Transcripts { rows, .. } => rows
                .into_iter()
                .find(|row| row.path == path)
                .and_then(|row| Some(row.today?.tokens.input)),
            _ => None,
        })
    };

    assert_eq!(today(used_at), Some(5));
    let next_day = local_midnight(UnixMillis(local_midnight(used_at).0 + 26 * 3_600_000));
    assert_eq!(today(next_day), Some(0));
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
        let mut budget = ReadBudget::new(ReadLimits::default(), false, 1);
        followed
            .refresh(&path, &mut budget, &mut Vec::new())
            .unwrap();
    }

    assert!(followed.caught_up);
    assert_eq!(followed.parse.tail(), Tail::TurnEnded);
}

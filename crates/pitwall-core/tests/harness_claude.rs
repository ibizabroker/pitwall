use std::fs::{self, File, FileTimes, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use pitwall_core::collector::{Ctx, Partial, Tail, TranscriptClaim, TranscriptState};
use pitwall_core::harness::Homes;
use pitwall_core::harness::claude::{ClaudeReader, ReadLimits, SavedReads};
use pitwall_core::snapshot::Harness;
use pitwall_core::units::{UnixMillis, Usd};
use pitwall_core::{Collector, DaemonSettings};

const PROMPT: &str = r#"{"type":"user","timestamp":"2026-01-05T09:00:00Z","cwd":"/work/app","message":{"content":"go"}}"#;
const TURN_END: &str = r#"{"type":"system","subtype":"turn_duration"}"#;

fn reader(saved: SavedReads) -> ClaudeReader {
    ClaudeReader::resume(&DaemonSettings::default(), Homes::default(), saved).with_limits(limits(
        0,
        16,
        Duration::MAX,
    ))
}

fn limits(at_least_mib: u64, at_most_mib: u64, time: Duration) -> ReadLimits {
    ReadLimits {
        at_least: at_least_mib << 20,
        at_most: at_most_mib << 20,
        time,
    }
}

struct Account {
    dir: PathBuf,
    reader: ClaudeReader,
    rows: Vec<TranscriptState>,
    claims: Vec<TranscriptClaim>,
    _tmp: tempfile::TempDir,
}

impl Account {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("claude-test");
        fs::create_dir_all(dir.join("projects/-work-app")).unwrap();
        fs::create_dir_all(dir.join("sessions")).unwrap();
        Self {
            _tmp: tmp,
            dir,
            reader: reader(SavedReads::default()),
            rows: Vec::new(),
            claims: Vec::new(),
        }
    }

    fn start(&mut self) {
        let state = self.state_dir();
        if !state.exists() {
            fs::DirBuilder::new().mode(0o700).create(&state).unwrap();
        }
        self.reader = reader(SavedReads::open(&state));
    }

    fn stop(&mut self) {
        self.reader = reader(SavedReads::default());
    }

    fn restart(&mut self) {
        self.stop();
        self.start();
    }

    fn state_dir(&self) -> PathBuf {
        self.dir.with_file_name("state")
    }

    fn path(&self, id: &str) -> PathBuf {
        self.dir.join(format!("projects/-work-app/{id}.jsonl"))
    }

    fn write(&self, id: &str, lines: &[String]) -> PathBuf {
        let path = self.path(id);
        fs::write(&path, lines.join("\n") + "\n").unwrap();
        path
    }

    fn claim(&self, pid: u32, id: &str) {
        fs::write(
            self.dir.join(format!("sessions/{pid}.json")),
            format!(r#"{{"pid":{pid},"sessionId":"{id}","status":"idle"}}"#),
        )
        .unwrap();
    }

    fn sample(&mut self) {
        self.sample_at(UnixMillis::now());
    }

    fn sample_at(&mut self, wall: UnixMillis) {
        self.sample_with(&[], wall);
    }

    fn sample_with(&mut self, others: &[&Account], wall: UnixMillis) {
        let dirs = [&self.dir].into_iter().chain(others.iter().map(|o| &o.dir));
        let agent_dirs: Vec<_> = dirs.map(|d| (Harness::ClaudeCode, d.clone())).collect();
        let ctx = Ctx {
            now: Instant::now(),
            wall,
            dt: None,
            agent_dirs: &agent_dirs,
        };
        let mut out = Vec::new();
        self.reader.sample(&ctx, &mut out).unwrap();
        for partial in out {
            match partial {
                Partial::Transcripts { rows, .. } => self.rows = rows,
                Partial::TranscriptClaims(claims) => self.claims = claims,
                _ => {}
            }
        }
    }

    fn row(&self, id: &str) -> &TranscriptState {
        self.rows.iter().find(|row| row.session_id == id).unwrap()
    }

    fn claimed(&self) -> Vec<(u32, &str)> {
        self.claims
            .iter()
            .map(|claim| (claim.pid.0, claim.session_id.as_str()))
            .collect()
    }

    fn sample_until_read(&mut self, id: &str) {
        for _ in 0..20 {
            self.sample();
            if !self.row(id).reading {
                return;
            }
        }
        panic!("{id} is still being read");
    }
}

fn message(id: &str, stop: &str, input: u64, content: &str) -> String {
    format!(
        r#"{{"type":"assistant","message":{{"id":"{id}","model":"model-{id}","stop_reason":"{stop}","content":[{content}],"usage":{{"input_tokens":{input}}}}}}}"#
    )
}

fn dated(id: &str, at: &str, input: u64) -> String {
    message(id, "end_turn", input, "").replacen('{', &format!(r#"{{"timestamp":"{at}","#), 1)
}

fn append(path: &Path, line: &str) {
    let mut file = OpenOptions::new().append(true).open(path).unwrap();
    writeln!(file, "{line}").unwrap();
}

fn call(id: &str) -> String {
    format!(r#"{{"type":"tool_use","id":"{id}","name":"Bash"}}"#)
}

fn result(id: &str, len: usize) -> String {
    let text = "x".repeat(len);
    format!(
        r#"{{"type":"user","message":{{"content":[{{"type":"tool_result","tool_use_id":"{id}","content":"{text}"}}]}}}}"#
    )
}

fn long_transcript(turns: usize) -> Vec<String> {
    let mut lines = vec![PROMPT.to_owned()];
    for turn in 0..turns {
        let id = format!("m{turn}");
        lines.push(message(&id, "tool_use", 1, ""));
        lines.push(message(&id, "tool_use", 1, &call(&id)));
        lines.push(result(&id, 1 << 20));
    }
    lines
}

fn set_age(path: &Path, hours: u64) {
    let at = SystemTime::now() - Duration::from_secs(hours * 3600);
    let file = File::options().write(true).open(path).unwrap();
    file.set_times(FileTimes::new().set_modified(at)).unwrap();
}

fn set_dir_time(dir: &Path, at: SystemTime) {
    let times = FileTimes::new().set_modified(at);
    File::open(dir).unwrap().set_times(times).unwrap();
}

#[test]
fn a_file_added_in_the_same_time_step_as_a_listing_is_found_by_the_next() {
    let mut account = Account::new();
    let main = account.write("main", &[message("a", "end_turn", 1, "")]);
    let project = main.parent().unwrap();
    let subagents = main.with_extension("").join("subagents");
    fs::create_dir_all(&subagents).unwrap();
    let step = SystemTime::now() + Duration::from_secs(60);
    set_dir_time(project, step);
    set_dir_time(&subagents, step);
    account.sample();
    assert_eq!(
        (account.rows.len(), account.row("main").tokens.input),
        (1, 1)
    );

    account.write("other", &[message("b", "end_turn", 1, "")]);
    fs::write(
        subagents.join("agent-1.jsonl"),
        message("c", "end_turn", 5, "") + "\n",
    )
    .unwrap();
    set_dir_time(project, step);
    set_dir_time(&subagents, step);
    account.sample();
    assert_eq!(
        (account.rows.len(), account.row("main").tokens.input),
        (2, 6)
    );
}

#[test]
fn the_first_sample_knows_the_state_while_the_totals_are_still_being_read() {
    let mut account = Account::new();
    let mut lines = long_transcript(40);
    lines.push(message("end", "end_turn", 5, ""));
    account.write("long", &lines);

    account.sample();
    let row = account.row("long");
    assert!(row.reading);
    assert_eq!(row.tail, Tail::TurnEnded);
    assert_eq!(row.model.as_deref(), Some("model-end"));
    assert_eq!(row.cwd.as_deref(), Some(Path::new("/work/app")));
    assert!(row.first_record_at.is_some());
    assert!(row.tokens.input < 45, "{:?}", row.tokens);

    account.sample_until_read("long");
    let row = account.row("long");
    assert_eq!(row.tokens.input, 45);
    assert_eq!(row.tail, Tail::TurnEnded);
    let split: u64 = row
        .tokens_by_model
        .iter()
        .map(|used| used.tokens.input)
        .sum();
    assert_eq!(split, 45);
}

#[test]
fn claude_codes_own_total_is_not_used_for_a_conversation_and_its_branch() {
    let total = |usd: f64, start: u64| {
        format!(
            r#"{{"type":"cost-state","sessionId":"s","totalCostUSD":{usd},"startTime":{start},"hasUnknownModelCost":false}}"#
        )
    };
    let mut account = Account::new();
    let conversation = |usd| {
        vec![
            PROMPT.to_owned(),
            message("a", "end_turn", 1, ""),
            total(usd, 7),
        ]
    };
    account.write("parent", &conversation(2.0));
    let later = PROMPT.replace("09:00:00", "10:00:00");
    account.write("other", &[later, total(0.5, 8)]);
    account.sample_until_read("parent");
    let own = |account: &Account, id| account.row(id).own_cost.as_ref().map(|own| own.usd);
    assert_eq!(own(&account, "parent"), Some(Usd(2_000_000)));

    account.write("branch", &conversation(3.0));
    account.sample_until_read("branch");
    assert_eq!(own(&account, "parent"), None);
    assert_eq!(own(&account, "branch"), None);
    assert_eq!(own(&account, "other"), Some(Usd(500_000)));
}

#[test]
fn a_branch_is_recognised_when_its_parent_has_no_total_yet() {
    const NINE: u64 = 1_767_603_600_000;
    let total = |start: u64| {
        format!(
            r#"{{"type":"cost-state","totalCostUSD":3.0,"startTime":{start},"hasUnknownModelCost":false}}"#
        )
    };
    let mut account = Account::new();
    let begun = |time: &str| {
        let prompt = PROMPT.replace("09:00:00", time);
        vec![prompt, message("a", "end_turn", 1, "")]
    };
    let branch = [begun("09:00:00"), vec![total(NINE - 1000)]].concat();
    account.write("branch", &branch);
    account.write("newer", &begun("09:30:00"));
    account.write("older", &begun("08:30:00"));
    let elsewhere = account.dir.join("projects/-work-other");
    fs::create_dir(&elsewhere).unwrap();
    let text = begun("09:00:00").join("\n") + "\n";
    fs::write(elsewhere.join("elsewhere.jsonl"), text).unwrap();
    let late = [begun("08:45:00"), vec![total(NINE - 60_000)]].concat();
    account.write("late", &late);
    for id in ["newer", "older", "elsewhere", "late", "branch"] {
        account.sample_until_read(id);
    }
    assert!(account.row("branch").own_cost.is_some());
    assert_eq!(account.row("late").own_cost, None, "it misses earlier use");

    let parent = account.write("parent", &begun("09:00:00"));
    account.sample_until_read("parent");
    assert_eq!(account.row("branch").own_cost, None);
    append(&parent, &total(NINE + 60_000));
    account.sample_until_read("parent");
    assert_eq!(account.row("branch").own_cost, None, "resumed later");
}

#[test]
fn a_subagents_use_after_the_own_total_is_kept_for_as_long_as_it_counts() {
    const NINE: u64 = 1_767_603_600_000;
    const DAY: u64 = 24 * 3_600_000;
    let start = NINE - 1000;
    let total = format!(
        r#"{{"type":"cost-state","totalCostUSD":3.0,"startTime":{start},"hasUnknownModelCost":false}}"#
    );
    let mut account = Account::new();
    let later = dated("a", "2026-01-05T10:00:00Z", 3);
    let path = account.write("s", &[PROMPT.to_owned(), total, later]);
    account.claim(1, "s");
    let subagents = path.with_extension("").join("subagents");
    fs::create_dir_all(&subagents).unwrap();
    let before = dated("b", "2026-01-05T09:00:00Z", 100);
    let after = dated("c", "2026-01-05T10:30:00Z", 10);
    fs::write(
        subagents.join("agent-x.jsonl"),
        format!("{before}\n{after}\n"),
    )
    .unwrap();
    for wall in [NINE + DAY / 12, NINE + 4 * DAY] {
        account.sample_at(UnixMillis(wall));
        let own = account.row("s").own_cost.as_ref().unwrap();
        let since: u64 = own.since.iter().map(|used| used.tokens.input).sum();
        assert_eq!(since, 13, "at {wall}");
    }
}

#[test]
fn records_written_during_the_read_move_the_state_and_count_once() {
    let mut account = Account::new();
    let mut lines = long_transcript(80);
    lines.push(message("ask", "tool_use", 7, &call("ask")));
    let path = account.write("long", &lines);

    account.sample();
    assert_eq!(account.row("long").tail, Tail::ToolCallPending);

    let mut file = OpenOptions::new().append(true).open(&path).unwrap();
    let done = message("done", "end_turn", 9, "");
    writeln!(file, "{}\n{done}\n{TURN_END}", result("ask", 10)).unwrap();
    account.sample();
    let row = account.row("long");
    assert!(row.reading);
    assert_eq!(row.tail, Tail::TurnEnded);

    account.sample_until_read("long");
    assert_eq!(account.row("long").tokens.input, 80 + 7 + 9);
}

#[test]
fn a_file_replaced_or_truncated_during_the_read_restarts_the_totals() {
    for in_place in [false, true] {
        let mut account = Account::new();
        let path = account.write("long", &long_transcript(40));
        account.sample();
        assert!(account.row("long").tokens.input > 0);

        let mut lines = vec![PROMPT.to_owned()];
        lines.push(message("only", "end_turn", 3, ""));
        let text = lines.join("\n") + "\n";
        if in_place {
            fs::write(&path, text).unwrap();
        } else {
            let next = account.dir.join("next");
            fs::write(&next, text).unwrap();
            fs::rename(&next, &path).unwrap();
        }
        account.sample_until_read("long");

        let row = account.row("long");
        assert_eq!(row.tokens.input, 3, "in place: {in_place}");
        assert_eq!(row.tail, Tail::TurnEnded);
    }
}

#[test]
fn a_last_line_wider_than_the_first_window_still_gives_the_state() {
    let mut account = Account::new();
    let mut lines = long_transcript(40);
    lines.push(message("big", "tool_use", 1, &call("big")));
    lines.push(result("big", 6 << 20));
    account.write("long", &lines);

    account.sample();
    let row = account.row("long");
    assert!(row.reading);
    assert_eq!(row.tail, Tail::InProgress);
}

#[test]
fn only_a_running_process_keeps_an_old_transcript() {
    let mut account = Account::new();
    let lines = [PROMPT.to_owned(), message("a", "end_turn", 1, "")];
    set_age(&account.write("mine", &lines), 72);
    set_age(&account.write("ended", &lines), 72);
    set_age(&account.write("resumed", &lines), 72);
    account.claim(std::process::id(), "mine");

    account.sample();
    assert_eq!(account.rows.len(), 1);
    assert_eq!(account.row("mine").tail, Tail::TurnEnded);

    account.claim(std::process::id(), "resumed");
    account.sample();
    assert_eq!(account.claimed(), [(std::process::id(), "resumed")]);
    assert_eq!(account.rows.len(), 1);
    assert_eq!(account.row("resumed").tail, Tail::TurnEnded);
}

#[test]
fn records_of_dead_processes_and_other_files_claim_nothing() {
    let mut account = Account::new();
    let mut child = std::process::Command::new("true").spawn().unwrap();
    child.wait().unwrap();
    account.claim(child.id(), "gone");
    let own = std::process::id();
    let sessions = account.dir.join("sessions");
    fs::write(sessions.join("notes.json"), r#"{"pid":1,"sessionId":"x"}"#).unwrap();
    fs::write(sessions.join(format!("{own}.key")), "secret").unwrap();

    account.sample();
    assert!(account.claimed().is_empty());

    account.claim(own, "mine");
    account.sample();
    fs::write(sessions.join(format!("{own}.json")), "{\"pid\"").unwrap();
    account.sample();
    assert_eq!(account.claimed(), [(own, "mine")]);
}

#[test]
fn a_session_counts_its_subagents_of_any_age() {
    let mut account = Account::new();
    account.write("mine", &[message("a", "end_turn", 1, "")]);
    let subagents = account.path("mine").with_extension("").join("subagents");
    fs::create_dir_all(&subagents).unwrap();
    let old = subagents.join("agent-old.jsonl");
    fs::write(&old, message("b", "end_turn", 10, "") + "\n").unwrap();
    set_age(&old, 72);

    account.sample_until_read("mine");
    assert_eq!(account.row("mine").tokens.input, 11);
}

#[test]
fn final_totals_stay_final_when_a_restart_meets_new_lines() {
    let mut account = Account::new();
    account.start();
    let path = account.write("done", &[message("a", "end_turn", 1, "")]);
    account.sample_until_read("done");
    account.stop();

    append(&path, &message("b", "end_turn", 10, ""));
    set_age(&path, 1);
    account.write("long", &long_transcript(40));
    account.start();
    account.sample();
    assert!(account.row("long").reading, "the long one used the budget");
    assert!(!account.row("done").reading);
    assert_eq!(account.row("done").tokens.input, 11);
}

#[test]
fn many_finished_sessions_with_much_to_add_are_spread_over_samples() {
    let mut account = Account::new();
    let ids: Vec<String> = (0..12).map(|n| format!("s{n}")).collect();
    for id in &ids {
        account.write(id, &[message("a", "end_turn", 1, "")]);
    }
    for id in &ids {
        account.sample_until_read(id);
    }

    for id in &ids {
        append(&account.path(id), &result("t", 5 << 20));
        append(&account.path(id), &message("b", "end_turn", 10, ""));
    }
    account.sample();
    let reading = |account: &Account| ids.iter().filter(|id| account.row(id).reading).count();
    assert!(reading(&account) >= 4, "one sample read nearly all 60 MiB");
    for id in &ids {
        account.sample_until_read(id);
        assert_eq!(account.row(id).tokens.input, 11);
    }
}

#[test]
fn a_sample_reads_less_while_a_viewer_waits_for_the_first_snapshot() {
    let mut account = Account::new();
    account.reader = ClaudeReader::new(&DaemonSettings::default(), Homes::default())
        .with_limits(limits(64, 256, Duration::MAX));
    account.write("s", &long_transcript(120));
    let mut read_by_one_sample = |priming| {
        let before = account.rows.first().map_or(0, |row| row.tokens.input);
        account.reader.set_priming(priming);
        account.sample();
        account.row("s").tokens.input - before
    };
    assert!(read_by_one_sample(true) <= 32);
    assert!(read_by_one_sample(false) >= 70);
}

#[test]
fn accounts_share_what_one_sample_reads_and_finished_sessions_come_first() {
    let (mut account, other) = (Account::new(), Account::new());
    let done = other.write("done", &[message("a", "end_turn", 1, "")]);
    account.sample_with(&[&other], UnixMillis::now());
    append(&done, &message("b", "end_turn", 1, ""));
    account.write("long", &long_transcript(40));
    other.write("long2", &long_transcript(40));
    account.sample_with(&[&other], UnixMillis::now());
    assert_eq!(account.row("done").tokens.input, 2);
    assert!(!account.row("done").reading);
    let read = account.row("long").tokens.input + account.row("long2").tokens.input;
    assert!((1..=16).contains(&read), "read {read} MiB");
}

#[test]
fn a_slow_computer_reads_on_by_as_much_as_without_a_time_limit() {
    let slow = ReadLimits {
        time: Duration::ZERO,
        ..ReadLimits::default()
    };
    for line_mib in [1, 9] {
        let mut account = Account::new();
        account.reader =
            ClaudeReader::new(&DaemonSettings::default(), Homes::default()).with_limits(slow);
        let mut lines = vec![PROMPT.to_owned()];
        for turn in 0..108 / line_mib {
            let id = format!("m{turn}");
            lines.push(message(&id, "tool_use", 1, &call(&id)));
            lines.push(result(&id, line_mib << 20));
        }
        account.write("s", &lines);
        account.sample();
        assert!(account.row("s").reading);
        let read = account.row("s").tokens.input as usize * line_mib;
        assert!(read >= 64, "read {read} MiB of {line_mib} MiB lines");
    }
}

#[test]
fn a_sample_out_of_time_stops_after_one_read_and_the_next_goes_on() {
    let mut account = Account::new();
    account.reader = ClaudeReader::new(&DaemonSettings::default(), Homes::default())
        .with_limits(limits(0, 256, Duration::ZERO));
    account.write("s", &long_transcript(40));
    let mut read = 0;
    for _ in 0..2 {
        account.sample();
        let row = account.row("s");
        assert!(row.reading);
        assert!((1..=16).contains(&(row.tokens.input - read)));
        read = row.tokens.input;
    }
    account.sample_until_read("s");
    assert_eq!(account.row("s").tokens.input, 40);
}

#[test]
fn a_restart_goes_on_from_the_saved_place() {
    let mut account = Account::new();
    account.restart();
    let path = account.write("s", &long_transcript(40));
    account.sample();
    assert!(account.row("s").reading, "one sample cannot read it all");
    account.sample_until_read("s");
    assert_eq!(account.row("s").tokens.input, 40);

    append(&path, &message("m39", "end_turn", 5, ""));
    append(&path, &message("new", "end_turn", 7, ""));
    account.restart();
    account.sample();
    let row = account.row("s");
    assert!(!row.reading, "only the new lines were left to read");
    assert_eq!(row.tokens.input, 39 + 5 + 7);
    assert_eq!(row.tail, Tail::TurnEnded);
}

#[test]
fn a_restart_keeps_what_was_used_today() {
    let now = "2026-01-05T12:05:00Z";
    let wall = UnixMillis(1_767_614_701_000);
    let mut account = Account::new();
    account.start();
    let earlier = dated("old", "2026-01-02T12:00:00Z", 100);
    let path = account.write("s", &[earlier, dated("a", now, 2), dated("b", now, 3)]);
    account.sample_at(wall);

    append(&path, &dated("b", now, 5));
    append(&path, &dated("c", now, 7));
    account.restart();
    account.sample_at(wall);
    let row = account.row("s");
    assert_eq!(row.tokens.input, 100 + 2 + 5 + 7);
    assert_eq!(row.today.as_ref().unwrap().tokens.input, 2 + 5 + 7);
}

#[test]
fn a_restart_reads_a_file_that_is_not_the_saved_one_from_the_top() {
    type Change = fn(&Path, String);
    let changes: [(&str, Change); 3] = [
        ("replaced", |path, text| {
            let new = path.with_extension("new");
            fs::write(&new, text + &"\n".repeat(200)).unwrap();
            fs::rename(new, path).unwrap();
        }),
        ("rewritten", |path, text| {
            fs::write(path, text + &"\n".repeat(200)).unwrap();
        }),
        ("truncated", |path, text| fs::write(path, text).unwrap()),
    ];
    for (name, change) in changes {
        let mut account = Account::new();
        account.restart();
        let old = [PROMPT.to_owned(), message("old", "end_turn", 100_000, "")];
        let path = account.write("s", &old);
        account.sample_until_read("s");

        change(&path, message("n", "end_turn", 3, "") + "\n");
        account.restart();
        account.sample_until_read("s");
        assert_eq!(account.row("s").tokens.input, 3, "{name}");
    }
}

#[test]
fn a_file_rewritten_between_samples_is_read_from_the_top() {
    let mut account = Account::new();
    account.start();
    let old = [PROMPT.to_owned(), message("old", "end_turn", 100_000, "")];
    let path = account.write("s", &old);
    account.sample_until_read("s");

    fs::write(&path, message("n", "end_turn", 3, "") + &"\n".repeat(400)).unwrap();
    account.sample_until_read("s");
    assert_eq!(account.row("s").tokens.input, 3);
    account.restart();
    account.sample_until_read("s");
    assert_eq!(account.row("s").tokens.input, 3);
}

#[test]
fn saved_reads_are_private_and_hold_no_conversation() {
    let mut account = Account::new();
    account.restart();
    let said = r#"{"type":"text","text":"SECRET answer"}"#;
    let run = r#"{"type":"tool_use","id":"t","name":"Bash","input":{"command":"SECRET command"}}"#;
    let lines = [
        PROMPT.replace("go", "SECRET prompt"),
        message("a", "tool_use", 9, &format!("{said},{run}")),
        result("t", 1).replace(r#""x""#, r#""SECRET output""#),
        message("b", "tool_use", 9, &run.replace(r#""t""#, r#""u""#)),
    ];
    assert!(lines.iter().all(|line| line.contains("SECRET")));
    account.write("s", &lines);
    account.sample_until_read("s");

    account.stop();
    let file = account.state_dir().join("transcripts.jsonl");
    let saved = fs::read_to_string(&file).unwrap();
    assert!(saved.contains("model-a"));
    assert!(!saved.contains("SECRET"));
    assert_eq!(file.metadata().unwrap().permissions().mode() & 0o777, 0o600);
}

#[test]
fn what_was_saved_by_other_rules_is_not_used() {
    let mut account = Account::new();
    account.restart();
    account.write("s", &long_transcript(40));
    account.sample_until_read("s");

    account.stop();
    let file = account.state_dir().join("transcripts.jsonl");
    let saved = fs::read_to_string(&file).unwrap();
    let (_, entries) = saved.split_once('\n').unwrap();
    fs::write(&file, format!("rules 0123456789abcdef\n{entries}")).unwrap();
    account.start();
    account.sample();
    assert!(account.row("s").reading);
}

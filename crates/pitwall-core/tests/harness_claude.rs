use std::fs::{self, File, FileTimes};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use pitwall_core::collector::{Ctx, Partial, Tail, TranscriptState};
use pitwall_core::harness::Homes;
use pitwall_core::harness::claude::ClaudeReader;
use pitwall_core::snapshot::Harness;
use pitwall_core::units::UnixMillis;
use pitwall_core::{Collector, DaemonSettings};

const PROMPT: &str = r#"{"type":"user","timestamp":"2026-01-05T09:00:00Z","cwd":"/work/app","message":{"content":"go"}}"#;

fn reader() -> ClaudeReader {
    ClaudeReader::new(&DaemonSettings::default(), Homes::default())
}

struct Account {
    dir: PathBuf,
    reader: ClaudeReader,
    rows: Vec<TranscriptState>,
    _tmp: tempfile::TempDir,
}

impl Account {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("claude-test");
        fs::create_dir_all(dir.join("projects/-work-app")).unwrap();
        Self {
            _tmp: tmp,
            dir,
            reader: reader(),
            rows: Vec::new(),
        }
    }

    fn path(&self, id: &str) -> PathBuf {
        self.dir.join(format!("projects/-work-app/{id}.jsonl"))
    }

    fn write(&self, id: &str, lines: &[String]) -> PathBuf {
        let path = self.path(id);
        fs::write(&path, lines.join("\n") + "\n").unwrap();
        path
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
            if let Partial::Transcripts { rows, .. } = partial {
                self.rows = rows;
            }
        }
    }

    fn row(&self, id: &str) -> &TranscriptState {
        self.rows.iter().find(|row| row.session_id == id).unwrap()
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

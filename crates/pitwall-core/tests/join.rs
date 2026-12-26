use std::fs;
use std::net::IpAddr;
use std::path::{Path, PathBuf};

use pitwall_core::collector::{
    AgentProc, DayUsage, Listener, ModelUse, OwnCost, OwnToday, ProcessSample, Tail,
    TranscriptClaim, TranscriptState,
};
use pitwall_core::join::build_sessions;
use pitwall_core::prices::{Prices, Prompt};
use pitwall_core::snapshot::{
    AccountId, Activity, BindScope, Cost, CostBasis, Harness, ProcKey, Process, Repo, Session,
    SessionState, Today, TokenTotals, WaitReason,
};
use pitwall_core::units::{Bytes, Cores, Pid, UnixMillis, Usd};

const NOW: u64 = 1_800_000_000_000;

fn key(pid: u32) -> ProcKey {
    ProcKey {
        pid: Pid(pid),
        start: u64::from(pid) * 10,
    }
}

fn row(pid: u32, ppid: u32) -> Process {
    row_at(key(pid), ppid)
}

fn row_at(key: ProcKey, ppid: u32) -> Process {
    Process {
        key,
        ppid: Pid(ppid),
        pgid: Pid(ppid),
        uid: 501,
        started_at: UnixMillis(NOW - 600_000 + key.start * 100),
        exe: format!("p{}", key.pid.0),
        argc: 0,
        args: None,
        args_end: None,
        cpu: Cores(0.0),
        mem: Bytes(0),
        power: None,
        disk_read: None,
        disk_write: None,
    }
}

fn agent(pid: u32, harness: Harness, cwd: &str) -> AgentProc {
    AgentProc {
        key: key(pid),
        harness,
        cwd: PathBuf::from(cwd),
        config_dir: None,
        terminal: None,
    }
}

fn sample(rows: Vec<Process>, agents: Vec<AgentProc>) -> ProcessSample {
    let mut rows = rows;
    rows.sort_by_key(|row| row.key);
    ProcessSample {
        at: UnixMillis(NOW),
        rows,
        agents,
    }
}

struct Join<'a> {
    listeners: &'a [Listener],
    transcripts: &'a [TranscriptState],
    claims: &'a [TranscriptClaim],
    prev: &'a [Session],
    wall: u64,
}

impl Default for Join<'_> {
    fn default() -> Self {
        Self {
            listeners: &[],
            transcripts: &[],
            claims: &[],
            prev: &[],
            wall: NOW,
        }
    }
}

impl Join<'_> {
    fn run(&self, procs: &ProcessSample) -> Vec<Session> {
        build_sessions(
            procs,
            self.listeners,
            self.transcripts,
            self.claims,
            self.prev,
            &Prices::bundled(),
            UnixMillis(self.wall),
        )
    }
}

fn join(procs: &ProcessSample) -> Vec<Session> {
    Join::default().run(procs)
}

fn pids(keys: &[ProcKey]) -> Vec<u32> {
    let mut pids: Vec<u32> = keys.iter().map(|key| key.pid.0).collect();
    pids.sort();
    pids
}

fn find(sessions: &[Session], pid: u32) -> &Session {
    sessions
        .iter()
        .find(|session| session.agent.pid.0 == pid)
        .unwrap_or_else(|| panic!("no Session for agent {pid}"))
}

#[test]
fn descendants_include_grandchildren_but_not_unrelated_processes() {
    let procs = sample(
        vec![
            row(1, 0),
            row(100, 1),
            row(110, 100),
            row(111, 110),
            row(120, 100),
            row(200, 1),
        ],
        vec![agent(100, Harness::ClaudeCode, "/work/a")],
    );
    let sessions = join(&procs);

    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].cwd, PathBuf::from("/work/a"));
    assert!(matches!(sessions[0].state, SessionState::Live { .. }));
    assert_eq!(pids(&sessions[0].descendants), [110, 111, 120]);
}

#[test]
fn a_nested_agent_is_its_own_session_and_stops_the_walk() {
    let procs = sample(
        vec![
            row(1, 0),
            row(100, 1),
            row(110, 100),
            row(120, 110),
            row(130, 120),
            row(140, 100),
        ],
        vec![
            agent(100, Harness::ClaudeCode, "/work/a"),
            agent(120, Harness::Codex, "/work/a/sub"),
        ],
    );
    let sessions = join(&procs);

    assert_eq!(sessions.len(), 2);
    assert_eq!(pids(&find(&sessions, 100).descendants), [110, 140]);
    assert_eq!(pids(&find(&sessions, 120).descendants), [130]);
}

#[test]
fn a_child_older_than_its_parent_belongs_to_an_earlier_holder_of_the_pid() {
    let stale_child = row_at(
        ProcKey {
            pid: Pid(150),
            start: 5,
        },
        100,
    );
    let procs = sample(
        vec![row(1, 0), row(100, 1), row(110, 100), stale_child],
        vec![agent(100, Harness::ClaudeCode, "/work/a")],
    );

    assert_eq!(pids(&join(&procs)[0].descendants), [110]);
}

#[test]
fn opencode_sessions_have_no_descendants() {
    let procs = sample(
        vec![row(1, 0), row(100, 1), row(110, 100)],
        vec![agent(100, Harness::OpenCode, "/work/a")],
    );

    assert!(join(&procs)[0].descendants.is_empty());
}

#[test]
fn an_agent_missing_from_the_process_rows_is_not_a_session() {
    let procs = sample(
        vec![row(1, 0)],
        vec![agent(100, Harness::ClaudeCode, "/work/a")],
    );

    assert!(join(&procs).is_empty());
}

fn prev_round() -> Vec<Session> {
    let procs = sample(
        vec![
            row(1, 0),
            row(100, 1),
            row(110, 100),
            row(111, 110),
            row(120, 100),
        ],
        vec![agent(100, Harness::ClaudeCode, "/work/a")],
    );
    join(&procs)
}

#[test]
fn descendants_reparented_to_init_after_the_agent_dies_are_orphans() {
    let prev = prev_round();
    let procs = sample(vec![row(1, 0), row(110, 1), row(111, 110)], vec![]);
    let sessions = Join {
        prev: &prev,
        wall: NOW + 2_000,
        ..Join::default()
    }
    .run(&procs);

    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].agent, key(100));
    assert_eq!(
        sessions[0].state,
        SessionState::Ended {
            ended_at: UnixMillis(NOW + 2_000)
        }
    );
    assert_eq!(pids(&sessions[0].descendants), [110, 111]);

    let later = Join {
        prev: &sessions,
        wall: NOW + 4_000,
        ..Join::default()
    }
    .run(&procs);
    assert_eq!(later[0].state, sessions[0].state);
}

#[test]
fn an_ended_session_without_orphans_is_dropped() {
    let prev = prev_round();
    let procs = sample(vec![row(1, 0), row(300, 1)], vec![]);

    assert!(
        Join {
            prev: &prev,
            ..Join::default()
        }
        .run(&procs)
        .is_empty()
    );
}

#[test]
fn a_reused_pid_is_not_mistaken_for_an_orphan() {
    let prev = prev_round();
    let reused = row_at(
        ProcKey {
            pid: Pid(110),
            start: 99_999,
        },
        1,
    );
    let procs = sample(vec![row(1, 0), reused, row(120, 1)], vec![]);
    let sessions = Join {
        prev: &prev,
        ..Join::default()
    }
    .run(&procs);

    assert_eq!(pids(&sessions[0].descendants), [120]);
}

#[test]
fn processes_started_by_an_orphan_are_orphans_too() {
    let prev = prev_round();
    let procs = sample(vec![row(1, 0), row(120, 1), row(130, 120)], vec![]);
    let sessions = Join {
        prev: &prev,
        ..Join::default()
    }
    .run(&procs);

    assert_eq!(pids(&sessions[0].descendants), [120, 130]);
}

#[test]
fn a_daemonized_descendant_stays_with_its_live_session() {
    let prev = prev_round();
    let procs = sample(
        vec![row(1, 0), row(100, 1), row(110, 1), row(120, 100)],
        vec![agent(100, Harness::ClaudeCode, "/work/a")],
    );
    let sessions = Join {
        prev: &prev,
        ..Join::default()
    }
    .run(&procs);

    assert!(matches!(sessions[0].state, SessionState::Live { .. }));
    assert_eq!(pids(&sessions[0].descendants), [110, 120]);
}

#[test]
fn an_empty_process_table_keeps_the_previous_sessions() {
    let prev = prev_round();
    let procs = sample(vec![], vec![]);

    assert_eq!(
        Join {
            prev: &prev,
            ..Join::default()
        }
        .run(&procs),
        prev
    );
}

fn listener(port: u16, addr: &str, owner: u32) -> Listener {
    Listener {
        port,
        addr: addr.parse::<IpAddr>().unwrap(),
        owner: key(owner),
    }
}

fn scopes(session: &Session) -> Vec<(u16, u32, BindScope)> {
    session
        .ports
        .iter()
        .map(|port| (port.port, port.owner.pid.0, port.scope))
        .collect()
}

#[test]
fn ports_of_the_agent_and_its_descendants_are_listed_with_their_bind_scope() {
    let procs = sample(
        vec![row(1, 0), row(100, 1), row(110, 100), row(200, 1)],
        vec![agent(100, Harness::Codex, "/work/a")],
    );
    let listeners = [
        listener(5173, "0.0.0.0", 110),
        listener(5173, "::", 110),
        listener(9229, "127.0.0.1", 100),
        listener(8080, "192.168.1.4", 110),
        listener(5432, "0.0.0.0", 200),
    ];
    let sessions = Join {
        listeners: &listeners,
        ..Join::default()
    }
    .run(&procs);

    assert_eq!(
        scopes(&sessions[0]),
        [
            (5173, 110, BindScope::AllInterfaces),
            (5173, 110, BindScope::AllInterfaces),
            (8080, 110, BindScope::OneInterface),
            (9229, 100, BindScope::Loopback),
        ]
    );
}

#[test]
fn two_sessions_listening_on_one_port_each_report_it() {
    let procs = sample(
        vec![
            row(1, 0),
            row(100, 1),
            row(110, 100),
            row(200, 1),
            row(210, 200),
        ],
        vec![
            agent(100, Harness::ClaudeCode, "/work/a"),
            agent(200, Harness::ClaudeCode, "/work/b"),
        ],
    );
    let listeners = [listener(3000, "127.0.0.1", 110), listener(3000, "::1", 210)];
    let sessions = Join {
        listeners: &listeners,
        ..Join::default()
    }
    .run(&procs);

    assert_eq!(
        scopes(find(&sessions, 100)),
        [(3000, 110, BindScope::Loopback)]
    );
    assert_eq!(
        scopes(find(&sessions, 200)),
        [(3000, 210, BindScope::Loopback)]
    );
}

#[test]
fn an_orphan_keeps_its_port() {
    let prev = prev_round();
    let procs = sample(vec![row(1, 0), row(120, 1)], vec![]);
    let listeners = [listener(3000, "0.0.0.0", 120)];
    let sessions = Join {
        listeners: &listeners,
        prev: &prev,
        ..Join::default()
    }
    .run(&procs);

    assert_eq!(
        scopes(&sessions[0]),
        [(3000, 120, BindScope::AllInterfaces)]
    );
}

fn repo_of(cwd: &Path) -> Option<Repo> {
    let procs = sample(
        vec![row(1, 0), row(100, 1)],
        vec![agent(100, Harness::ClaudeCode, cwd.to_str().unwrap())],
    );
    join(&procs).remove(0).repo
}

fn write(path: PathBuf, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

#[test]
fn repo_is_the_nearest_enclosing_git_work_tree_with_its_branch() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("app");
    write(root.join(".git/HEAD"), "ref: refs/heads/feat/join\n");
    let cwd = root.join("src/deep");
    fs::create_dir_all(&cwd).unwrap();

    assert_eq!(
        repo_of(&cwd),
        Some(Repo {
            root: root.clone(),
            branch: Some("feat/join".into())
        })
    );
}

#[test]
fn a_linked_worktree_reads_the_head_its_git_file_points_at() {
    let dir = tempfile::tempdir().unwrap();
    let tree = dir.path().join("wt");
    write(
        dir.path().join("main/.git/worktrees/wt/HEAD"),
        "ref: refs/heads/fix/ports\n",
    );
    write(tree.join(".git"), "gitdir: ../main/.git/worktrees/wt\n");

    assert_eq!(
        repo_of(&tree),
        Some(Repo {
            root: tree.clone(),
            branch: Some("fix/ports".into())
        })
    );
}

#[test]
fn a_detached_head_has_no_branch_and_a_plain_directory_has_no_repo() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path().join("r/.git/HEAD"), "4f1c0a7e9b\n");
    let plain = dir.path().join("plain");
    fs::create_dir_all(&plain).unwrap();

    assert_eq!(repo_of(&dir.path().join("r")).unwrap().branch, None);
    assert_eq!(repo_of(&plain), None);
}

#[test]
fn a_fifo_planted_as_git_is_no_repo_and_does_not_block() {
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path().join("work");
    let linked = dir.path().join("linked");
    write(linked.join(".git"), "gitdir: ../fake\n");
    fs::create_dir_all(&cwd).unwrap();
    fs::create_dir_all(dir.path().join("fake")).unwrap();
    for fifo in [dir.path().join(".git"), dir.path().join("fake/HEAD")] {
        let made = std::process::Command::new("mkfifo").arg(fifo).status();
        assert!(made.unwrap().success());
    }

    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || tx.send((repo_of(&cwd), repo_of(&linked))).unwrap());
    let (plain, linked_repo) = rx
        .recv_timeout(std::time::Duration::from_secs(2))
        .expect("no open blocked");
    assert_eq!(plain, None);
    assert_eq!(linked_repo.unwrap().branch, None);
}

fn started(pid: u32) -> u64 {
    NOW - 600_000 + u64::from(pid) * 1_000
}

fn transcript(id: &str, cwd: &str, first: Option<u64>, last: u64) -> TranscriptState {
    TranscriptState {
        account: AccountId {
            harness: Harness::ClaudeCode,
            dir: PathBuf::from("/home/u/.claude"),
        },
        session_id: id.into(),
        path: PathBuf::from(format!("/home/u/.claude/projects/x/{id}.jsonl")),
        cwd: Some(PathBuf::from(cwd)),
        first_record_at: first.map(UnixMillis),
        last_write: UnixMillis(last),
        tail: Tail::InProgress,
        tail_at: None,
        tokens: TokenTotals::default(),
        tokens_by_model: Vec::new(),
        model: None,
        reported_cost: None,
        own_cost: None,
        reading: false,
        today: None,
    }
}

fn session_ids(sessions: &[Session]) -> Vec<(u32, Option<String>)> {
    sessions
        .iter()
        .map(|session| {
            let id = session.transcript.as_ref().map(|t| t.session_id.clone());
            (session.agent.pid.0, id)
        })
        .collect()
}

fn two_agents_in(cwd: &str) -> ProcessSample {
    sample(
        vec![row(1, 0), row(100, 1), row(200, 1)],
        vec![
            agent(100, Harness::ClaudeCode, cwd),
            agent(200, Harness::ClaudeCode, cwd),
        ],
    )
}

#[test]
fn a_session_gets_the_transcript_of_its_harness_and_cwd_written_since_it_started() {
    let procs = sample(
        vec![row(1, 0), row(100, 1)],
        vec![agent(100, Harness::ClaudeCode, "/work/a")],
    );
    let mut codex = transcript("codex", "/work/a", None, NOW);
    codex.account.harness = Harness::Codex;
    let mut mine = transcript("mine", "/work/a", Some(started(100) + 5_000), NOW - 1_000);
    mine.model = Some("model-x".into());
    mine.reading = true;
    mine.reported_cost = Some(Usd(1_500_000));
    let transcripts = [
        transcript("elsewhere", "/work/b", None, NOW),
        transcript("stale", "/work/a", None, started(100) - 60_000),
        codex,
        mine,
    ];
    let sessions = Join {
        transcripts: &transcripts,
        ..Join::default()
    }
    .run(&procs);

    let found = sessions[0].transcript.as_ref().unwrap();
    assert_eq!(found.session_id, "mine");
    assert_eq!(found.model.as_deref(), Some("model-x"));
    assert!(sessions[0].reading_transcript, "its totals are not final");
    assert_eq!(
        found.cost,
        Some(Cost {
            usd: Usd(1_500_000),
            basis: CostBasis::Reported
        })
    );
    assert_eq!(sessions[0].account, Some(transcripts[0].account.clone()));
}

#[test]
fn a_session_alone_in_its_cwd_follows_its_newest_transcript() {
    let procs = sample(
        vec![row(1, 0), row(100, 1)],
        vec![agent(100, Harness::ClaudeCode, "/work/a")],
    );
    let transcripts = [
        transcript("before-clear", "/work/a", Some(started(100)), NOW - 9_000),
        transcript("after-clear", "/work/a", Some(NOW - 8_000), NOW - 1_000),
    ];
    let sessions = Join {
        transcripts: &transcripts,
        ..Join::default()
    }
    .run(&procs);

    assert_eq!(session_ids(&sessions), [(100, Some("after-clear".into()))]);
}

#[test]
fn two_sessions_in_one_cwd_split_transcripts_by_first_record() {
    let transcripts = [
        transcript("second", "/work/a", Some(started(200) + 3_000), NOW - 2_000),
        transcript("first", "/work/a", Some(started(100) + 3_000), NOW - 1_000),
    ];
    let sessions = Join {
        transcripts: &transcripts,
        ..Join::default()
    }
    .run(&two_agents_in("/work/a"));

    assert_eq!(
        session_ids(&sessions),
        [(100, Some("first".into())), (200, Some("second".into()))]
    );
}

#[test]
fn an_ambiguous_match_leaves_the_transcript_empty() {
    let transcripts = [
        transcript("no-first-record", "/work/a", None, NOW - 2_000),
        transcript("second", "/work/a", Some(started(200) + 3_000), NOW - 1_000),
        transcript(
            "second-again",
            "/work/a",
            Some(started(200) + 9_000),
            NOW - 500,
        ),
    ];
    let sessions = Join {
        transcripts: &transcripts,
        ..Join::default()
    }
    .run(&two_agents_in("/work/a"));

    assert_eq!(session_ids(&sessions), [(100, None), (200, None)]);
}

#[test]
fn a_config_dir_from_the_environment_picks_the_account() {
    let mut work = agent(100, Harness::ClaudeCode, "/work/a");
    work.config_dir = Some(PathBuf::from("/home/u/.claude-work"));
    let procs = sample(vec![row(1, 0), row(100, 1)], vec![work]);
    let mut other = transcript("work", "/work/a", None, NOW - 3_000);
    other.account.dir = PathBuf::from("/home/u/.claude-work");
    let transcripts = [transcript("personal", "/work/a", None, NOW - 1_000), other];
    let sessions = Join {
        transcripts: &transcripts,
        ..Join::default()
    }
    .run(&procs);

    assert_eq!(session_ids(&sessions), [(100, Some("work".into()))]);
    assert_eq!(
        sessions[0].account.as_ref().unwrap().dir,
        PathBuf::from("/home/u/.claude-work")
    );
}

#[test]
fn an_ended_session_keeps_its_transcript_and_sees_new_totals() {
    let procs = sample(
        vec![row(1, 0), row(100, 1), row(110, 100)],
        vec![agent(100, Harness::ClaudeCode, "/work/a")],
    );
    let mut state = transcript("mine", "/work/a", None, NOW - 1_000);
    let prev = Join {
        transcripts: &[state.clone()],
        ..Join::default()
    }
    .run(&procs);

    state.tokens.output = 42;
    let orphaned = sample(vec![row(1, 0), row(110, 1)], vec![]);
    let sessions = Join {
        transcripts: &[state],
        prev: &prev,
        ..Join::default()
    }
    .run(&orphaned);

    assert_eq!(sessions[0].transcript.as_ref().unwrap().tokens.output, 42);
}

fn activity_with(
    tail: Tail,
    last_write: u64,
    cpu: f32,
    prev: &[Session],
    wall: u64,
) -> Vec<Session> {
    let mut tool = row(110, 100);
    tool.cpu = Cores(cpu);
    let procs = sample(
        vec![row(1, 0), row(100, 1), tool],
        vec![agent(100, Harness::ClaudeCode, "/work/a")],
    );
    let mut state = transcript("mine", "/work/a", None, last_write);
    state.tail = tail;
    Join {
        transcripts: &[state],
        prev,
        wall,
        ..Join::default()
    }
    .run(&procs)
}

fn activity(sessions: &[Session]) -> Activity {
    match &sessions[0].state {
        SessionState::Live { activity } => activity.clone(),
        other => panic!("expected a live Session, got {other:?}"),
    }
}

#[test]
fn a_busy_descendant_means_working_even_after_the_turn_ended() {
    let sessions = activity_with(Tail::TurnEnded, NOW - 4_000, 0.9, &[], NOW);

    assert_eq!(
        activity(&sessions),
        Activity::Working {
            since: UnixMillis(NOW)
        }
    );
}

#[test]
fn a_pending_tool_call_waits_for_permission_only_after_a_grace_period() {
    let fresh = activity_with(Tail::ToolCallPending, NOW - 1_000, 0.0, &[], NOW);
    assert_eq!(
        activity(&fresh),
        Activity::Working {
            since: UnixMillis(NOW)
        }
    );

    let stuck = activity_with(Tail::ToolCallPending, NOW - 1_000, 0.0, &fresh, NOW + 5_000);
    assert_eq!(
        activity(&stuck),
        Activity::Waiting {
            since: UnixMillis(NOW - 1_000),
            reason: WaitReason::Permission
        }
    );
}

#[test]
fn since_carries_over_while_the_guess_holds() {
    let first = activity_with(Tail::InProgress, NOW - 500, 0.5, &[], NOW);
    let second = activity_with(Tail::InProgress, NOW + 1_500, 0.5, &first, NOW + 2_000);
    assert_eq!(
        activity(&second),
        Activity::Working {
            since: UnixMillis(NOW)
        }
    );

    let waiting = activity_with(Tail::TurnEnded, NOW + 3_000, 0.0, &second, NOW + 4_000);
    let still = activity_with(Tail::TurnEnded, NOW + 3_000, 0.0, &waiting, NOW + 9_000);
    assert_eq!(
        activity(&still),
        Activity::Waiting {
            since: UnixMillis(NOW + 3_000),
            reason: WaitReason::TurnDone
        }
    );
}

#[test]
fn without_a_transcript_signal_the_activity_is_unknown() {
    let procs = sample(
        vec![row(1, 0), row(100, 1)],
        vec![agent(100, Harness::OpenCode, "/work/a")],
    );
    assert_eq!(activity(&join(&procs)), Activity::Unknown);

    let sessions = activity_with(Tail::Unknown, NOW - 4_000, 0.0, &[], NOW);
    assert_eq!(activity(&sessions), Activity::Unknown);
}

#[test]
fn each_model_of_a_session_is_priced_at_its_own_rate() {
    let procs = sample(
        vec![row(1, 0), row(100, 1)],
        vec![agent(100, Harness::ClaudeCode, "/work/a")],
    );
    let million = |model: &str| {
        let tokens = TokenTotals {
            input: 1_000_000,
            ..TokenTotals::default()
        };
        ModelUse {
            model: model.to_owned(),
            prompt: Prompt::Short,
            tokens,
        }
    };
    let priced = |split: Vec<ModelUse>| {
        let mut state = transcript("mine", "/work/a", None, NOW);
        state.model = Some("claude-opus-5-5".into());
        state.tokens.input = split.iter().map(|used| used.tokens.input).sum();
        state.tokens_by_model = split;
        let transcripts = [state];
        let sessions = Join {
            transcripts: &transcripts,
            ..Join::default()
        }
        .run(&procs);
        let found = sessions[0].transcript.clone().unwrap();
        let listed = |cost: Cost| {
            assert_eq!(cost.basis, CostBasis::PriceTable);
            cost.usd.0
        };
        (found.cost.map(listed), found.unpriced)
    };
    let (haiku, opus) = (million("claude-haiku-5-5"), million("claude-opus-5-5"));
    let (new, newer) = (million("new-model"), million("newer-model"));
    let unused = ModelUse {
        tokens: TokenTotals::default(),
        ..million("unused-model")
    };
    let long = ModelUse {
        prompt: Prompt::Over100K,
        ..haiku.clone()
    };

    assert_eq!(
        priced(vec![haiku.clone(), opus.clone()]),
        (Some(4_100_000), vec![])
    );
    assert_eq!(priced(vec![haiku, long]), (Some(600_000), vec![]));
    assert_eq!(
        priced(vec![opus, unused, new.clone(), newer.clone()]),
        (
            Some(4_000_000),
            vec!["new-model".into(), "newer-model".into()]
        ),
        "the known part is not hidden, and the rest is named"
    );
    assert_eq!(priced(vec![new]), (None, vec!["new-model".into()]));
    assert_eq!(
        priced(Vec::new()),
        (Some(0), vec![]),
        "no split falls back to the one model"
    );
}

fn claim(pid: u32, id: &str) -> TranscriptClaim {
    TranscriptClaim {
        account: AccountId {
            harness: Harness::ClaudeCode,
            dir: PathBuf::from("/home/u/.claude"),
        },
        pid: Pid(pid),
        session_id: id.into(),
        written_at: UnixMillis(NOW - 1_000),
    }
}

fn claimed_ids(claims: &[TranscriptClaim]) -> Vec<(u32, Option<String>)> {
    let transcripts = [
        transcript("resumed", "/work/first", Some(1_000), NOW - 5_000),
        transcript("new", "/work/a", Some(started(200) + 5_000), NOW - 1_000),
    ];
    let sessions = Join {
        transcripts: &transcripts,
        claims,
        ..Join::default()
    }
    .run(&two_agents_in("/work/a"));
    session_ids(&sessions)
}

#[test]
fn a_transcript_goes_to_the_one_process_that_claims_it() {
    let mut reused_pid = claim(100, "resumed");
    reused_pid.written_at = UnixMillis(started(100) - 60_000);
    let mut other_harness = claim(100, "resumed");
    other_harness.account.harness = Harness::Codex;
    let cases = [
        (
            "each claims its own",
            vec![claim(100, "new"), claim(200, "resumed")],
            Some("new"),
            Some("resumed"),
        ),
        (
            "a claimed one is not guessed for the other",
            vec![claim(100, "new")],
            Some("new"),
            None,
        ),
        (
            "both claim one",
            vec![claim(100, "new"), claim(200, "new")],
            None,
            None,
        ),
        (
            "an old claim and one of another harness do not count",
            vec![reused_pid, other_harness],
            None,
            Some("new"),
        ),
    ];
    for (name, claims, first, second) in cases {
        let expected = [(100, first.map(Into::into)), (200, second.map(Into::into))];
        assert_eq!(claimed_ids(&claims), expected, "{name}");
    }
}

#[test]
fn a_session_whose_claimed_transcript_is_missing_gets_no_other() {
    let transcripts = [transcript("ended", "/work/a", None, NOW - 1_000)];
    let procs = sample(
        vec![row(1, 0), row(100, 1)],
        vec![agent(100, Harness::ClaudeCode, "/work/a")],
    );
    let claims = [claim(100, "not-written-yet")];
    let sessions = Join {
        transcripts: &transcripts,
        claims: &claims,
        ..Join::default()
    }
    .run(&procs);

    assert_eq!(session_ids(&sessions), [(100, None)]);
}

#[test]
fn a_turn_cut_off_before_its_session_was_resumed_is_not_still_running() {
    let procs = sample(
        vec![row(1, 0), row(100, 1)],
        vec![agent(100, Harness::ClaudeCode, "/work/a")],
    );
    let activity = |tail, tail_at| {
        let mut state = transcript("mine", "/work/a", Some(1_000), NOW - 1_000);
        state.tail = tail;
        state.tail_at = Some(UnixMillis(tail_at));
        let sessions = Join {
            transcripts: &[state],
            claims: &[claim(100, "mine")],
            ..Join::default()
        }
        .run(&procs);
        sessions[0].state.clone()
    };
    let before = started(100) - 60_000;
    let after = started(100) + 60_000;
    let live = |reason, since| SessionState::Live {
        activity: Activity::Waiting {
            since: UnixMillis(since),
            reason,
        },
    };

    for tail in [Tail::InProgress, Tail::ToolCallPending, Tail::TurnEnded] {
        assert_eq!(activity(tail, before), live(WaitReason::TurnDone, before));
    }
    assert_eq!(
        activity(Tail::ToolCallPending, after),
        live(WaitReason::Permission, after)
    );
    assert!(matches!(
        activity(Tail::InProgress, after),
        SessionState::Live {
            activity: Activity::Working { .. }
        }
    ));
}

#[test]
fn a_harness_own_total_is_used_where_it_is_the_higher_one() {
    let procs = sample(
        vec![row(1, 0), row(100, 1)],
        vec![agent(100, Harness::ClaudeCode, "/work/a")],
    );
    let haiku = |millions: u64| ModelUse {
        model: "claude-haiku-5-5".into(),
        prompt: Prompt::Short,
        tokens: TokenTotals {
            input: millions * 1_000_000,
            ..TokenTotals::default()
        },
    };
    let costs = |usd: u64, today: Option<(u64, u64)>, model: &str, since: &[ModelUse]| {
        let used = |millions| {
            vec![ModelUse {
                model: model.into(),
                ..haiku(millions)
            }]
        };
        let mut state = transcript("mine", "/work/a", None, NOW);
        state.tokens = haiku(5).tokens;
        state.tokens_by_model = used(5);
        state.today = Some(DayUsage {
            since: UnixMillis(NOW - 1),
            tokens: haiku(2).tokens,
            tokens_by_model: used(2),
            reported_cost: None,
        });
        state.own_cost = Some(OwnCost {
            usd: Usd(usd),
            since: since.to_vec(),
            today: today.map(|(grown, shown)| OwnToday {
                grown: Usd(grown),
                shown: used(shown),
            }),
        });
        let transcripts = [state];
        let sessions = Join {
            transcripts: &transcripts,
            ..Join::default()
        }
        .run(&procs);
        let found = sessions[0].transcript.clone().unwrap();
        let today = found
            .today
            .unwrap()
            .cost
            .map(|cost| (cost.usd.0, cost.basis));
        let whole = found.cost.map(|cost| (cost.usd.0, cost.basis)).unwrap();
        assert!(today.is_none_or(|today| today.0 <= whole.0));
        (whole, today)
    };
    let own = |usd| (usd, CostBasis::ReportedThenPriced);
    let ours = |usd| (usd, CostBasis::PriceTable);
    let listed = "claude-haiku-5-5";
    let known = |usd, today| costs(usd, today, listed, &[haiku(1)]);
    assert_eq!(known(600_000, None), (own(700_000), Some(ours(200_000))));
    let hidden = Some((150_000, 1));
    assert_eq!(known(600_000, hidden), (own(700_000), Some(own(350_000))));
    let none_hidden = Some((0, 2));
    assert_eq!(
        known(600_000, none_hidden),
        (own(700_000), Some(ours(200_000)))
    );
    let too_much = Some((900_000, 0));
    assert_eq!(
        known(300_000, too_much),
        (ours(500_000), Some(own(500_000)))
    );

    let unlisted = costs(600_000, Some((0, 0)), "no-such-model", &[]);
    assert_eq!(unlisted, (own(600_000), None), "no made-up $0 for today");
}

#[test]
fn a_day_without_any_use_costs_nothing_even_on_a_model_without_a_price() {
    let procs = sample(
        vec![row(1, 0), row(100, 1)],
        vec![agent(100, Harness::ClaudeCode, "/work/a")],
    );
    let mut state = transcript("mine", "/work/a", None, NOW);
    state.model = Some("no-such-model".into());
    state.tokens.input = 5;
    state.today = Some(DayUsage {
        since: UnixMillis(NOW - 1),
        tokens: TokenTotals::default(),
        tokens_by_model: Vec::new(),
        reported_cost: None,
    });
    let transcripts = [state];
    let sessions = Join {
        transcripts: &transcripts,
        ..Join::default()
    }
    .run(&procs);

    let found = sessions[0].transcript.as_ref().unwrap();
    assert_eq!((&found.cost, found.unpriced.len()), (&None, 1));
    let today = found.today.as_ref().unwrap();
    assert_eq!(today.cost.as_ref().unwrap().usd, Usd(0));
}

#[test]
fn todays_part_is_priced_like_the_whole_and_leaves_out_other_days() {
    let procs = sample(
        vec![row(1, 0), row(100, 1)],
        vec![agent(100, Harness::ClaudeCode, "/work/a")],
    );
    let million = TokenTotals {
        input: 1_000_000,
        ..TokenTotals::default()
    };
    let used = |model: &str| ModelUse {
        model: model.to_owned(),
        prompt: Prompt::Short,
        tokens: million,
    };
    let haiku = used("claude-haiku-5-5");
    let mut state = transcript("mine", "/work/a", None, NOW);
    state.model = Some("claude-opus-5-5".into());
    state.tokens_by_model = vec![haiku.clone(), used("no-such-model")];
    state.today = Some(DayUsage {
        since: UnixMillis(NOW - 1),
        tokens: million,
        tokens_by_model: vec![haiku],
        reported_cost: None,
    });
    let transcripts = [state];
    let sessions = Join {
        transcripts: &transcripts,
        ..Join::default()
    }
    .run(&procs);

    let found = sessions[0].transcript.as_ref().unwrap();
    assert_eq!(found.unpriced, ["no-such-model"], "used yesterday");
    let expected = Today {
        since: UnixMillis(NOW - 1),
        tokens: million,
        cost: Some(Cost {
            usd: Usd(100_000),
            basis: CostBasis::PriceTable,
        }),
        unpriced: Vec::new(),
    };
    assert_eq!(found.today, Some(expected));
}

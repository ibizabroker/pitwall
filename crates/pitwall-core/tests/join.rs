use std::fs;
use std::net::IpAddr;
use std::path::{Path, PathBuf};

use pitwall_core::collector::{AgentProc, Listener, ProcessSample};
use pitwall_core::join::build_sessions;
use pitwall_core::snapshot::{BindScope, Harness, ProcKey, Process, Repo, Session, SessionState};
use pitwall_core::units::{Bytes, Cores, Pid, UnixMillis};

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
    prev: &'a [Session],
    wall: u64,
}

impl Default for Join<'_> {
    fn default() -> Self {
        Self {
            listeners: &[],
            prev: &[],
            wall: NOW,
        }
    }
}

impl Join<'_> {
    fn run(&self, procs: &ProcessSample) -> Vec<Session> {
        build_sessions(procs, self.listeners, self.prev, UnixMillis(self.wall))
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

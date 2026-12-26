use std::path::PathBuf;

use pitwall_core::collector::{AgentProc, ProcessSample};
use pitwall_core::join::build_sessions;
use pitwall_core::snapshot::{Harness, ProcKey, Process, Session, SessionState};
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

fn join(procs: &ProcessSample) -> Vec<Session> {
    build_sessions(procs, &[], UnixMillis(NOW))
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
    let sessions = build_sessions(&procs, &prev, UnixMillis(NOW + 2_000));

    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].agent, key(100));
    assert_eq!(
        sessions[0].state,
        SessionState::Ended {
            ended_at: UnixMillis(NOW + 2_000)
        }
    );
    assert_eq!(pids(&sessions[0].descendants), [110, 111]);

    let later = build_sessions(&procs, &sessions, UnixMillis(NOW + 4_000));
    assert_eq!(later[0].state, sessions[0].state);
}

#[test]
fn an_ended_session_without_orphans_is_dropped() {
    let prev = prev_round();
    let procs = sample(vec![row(1, 0), row(300, 1)], vec![]);

    assert!(build_sessions(&procs, &prev, UnixMillis(NOW)).is_empty());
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
    let sessions = build_sessions(&procs, &prev, UnixMillis(NOW));

    assert_eq!(pids(&sessions[0].descendants), [120]);
}

#[test]
fn processes_started_by_an_orphan_are_orphans_too() {
    let prev = prev_round();
    let procs = sample(vec![row(1, 0), row(120, 1), row(130, 120)], vec![]);
    let sessions = build_sessions(&procs, &prev, UnixMillis(NOW));

    assert_eq!(pids(&sessions[0].descendants), [120, 130]);
}

#[test]
fn a_daemonized_descendant_stays_with_its_live_session() {
    let prev = prev_round();
    let procs = sample(
        vec![row(1, 0), row(100, 1), row(110, 1), row(120, 100)],
        vec![agent(100, Harness::ClaudeCode, "/work/a")],
    );
    let sessions = build_sessions(&procs, &prev, UnixMillis(NOW));

    assert!(matches!(sessions[0].state, SessionState::Live { .. }));
    assert_eq!(pids(&sessions[0].descendants), [110, 120]);
}

#[test]
fn an_empty_process_table_keeps_the_previous_sessions() {
    let prev = prev_round();
    let procs = sample(vec![], vec![]);

    assert_eq!(build_sessions(&procs, &prev, UnixMillis(NOW)), prev);
}

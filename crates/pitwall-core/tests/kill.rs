use std::io::{BufRead, BufReader};
use std::os::unix::process::ExitStatusExt;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use pitwall_core::kill::{GRACE, kill, process_key};
use pitwall_core::protocol::ProtoError;
use pitwall_core::snapshot::{ProcKey, SessionState, Snapshot};
use pitwall_core::units::Pid;

const FIXTURE: &str = include_str!("fixtures/snapshot-v1.json");

fn snapshot(rows: &[(ProcKey, Pid)], agents: &[ProcKey]) -> Snapshot {
    let mut snapshot: Snapshot = serde_json::from_str(FIXTURE).unwrap();
    let template = snapshot.processes.rows[0].clone();
    let mut table: Vec<_> = rows
        .iter()
        .map(|&(key, ppid)| {
            let mut row = template.clone();
            row.key = key;
            row.ppid = ppid;
            row
        })
        .collect();
    table.sort_by_key(|row| row.key);
    snapshot.processes.rows = table;

    let live = snapshot
        .sessions
        .iter()
        .find(|session| matches!(session.state, SessionState::Live { .. }))
        .unwrap()
        .clone();
    snapshot.sessions = Arc::new(
        agents
            .iter()
            .map(|&agent| {
                let mut session = live.clone();
                session.agent = agent;
                session.descendants.clear();
                session
            })
            .collect(),
    );
    snapshot
}

fn spawn(script: &str) -> (Child, ProcKey) {
    let child = Command::new("sh")
        .args(["-c", script])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    thread::sleep(Duration::from_millis(200));
    let key = process_key(Pid(child.id())).expect("the child is running");
    (child, key)
}

fn exit_within(child: &mut Child, limit: Duration) -> Option<ExitStatus> {
    let deadline = Instant::now() + limit;
    while Instant::now() < deadline {
        if let Some(status) = child.try_wait().unwrap() {
            return Some(status);
        }
        thread::sleep(Duration::from_millis(50));
    }
    None
}

fn me() -> Pid {
    Pid(std::process::id())
}

#[test]
fn a_target_gets_sigterm() {
    let (mut child, key) = spawn("exec sleep 30");
    let killed = kill(&snapshot(&[(key, me())], &[]), &[key], false, false, &[])
        .unwrap()
        .killed;
    assert_eq!(killed.signaled, vec![key]);
    assert!(killed.stale.is_empty());

    let status = exit_within(&mut child, Duration::from_secs(2)).expect("sleep exits");
    assert_eq!(status.signal(), Some(libc::SIGTERM));
}

#[test]
fn a_reused_pid_is_stale_and_left_alone() {
    let (mut child, key) = spawn("exec sleep 30");
    let reused = ProcKey {
        pid: key.pid,
        start: key.start + 1,
    };
    let killed = kill(&snapshot(&[(key, me())], &[]), &[reused], false, false, &[])
        .unwrap()
        .killed;
    assert!(killed.signaled.is_empty());
    assert_eq!(killed.stale, vec![reused]);
    assert!(exit_within(&mut child, Duration::from_millis(300)).is_none());
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn a_process_that_ignores_sigterm_gets_sigkill_after_the_grace_period() {
    let (mut child, key) = spawn("trap '' TERM; exec sleep 30");
    let started = Instant::now();
    kill(&snapshot(&[(key, me())], &[]), &[key], false, false, &[]).unwrap();

    let status = exit_within(&mut child, GRACE * 2).expect("sleep is killed");
    assert_eq!(status.signal(), Some(libc::SIGKILL));
    assert!(started.elapsed() >= GRACE);
}

#[test]
fn a_live_agent_process_is_refused_unless_allowed() {
    let (mut child, key) = spawn("exec sleep 30");
    let view = snapshot(&[(key, me())], &[key]);

    assert_eq!(
        kill(&view, &[key], false, false, &[]).err(),
        Some(ProtoError::AgentGuard)
    );
    assert!(exit_within(&mut child, Duration::from_millis(300)).is_none());

    assert_eq!(
        kill(&view, &[key], false, true, &[])
            .unwrap()
            .killed
            .signaled,
        vec![key]
    );
    assert!(exit_within(&mut child, Duration::from_secs(2)).is_some());
}

#[test]
fn a_tree_kill_signals_descendants_by_pid() {
    let (mut child, parent) = spawn("sleep 30 & echo $!; wait");
    let mut line = String::new();
    BufReader::new(child.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    let grandchild = process_key(Pid(line.trim().parse().unwrap())).unwrap();

    let view = snapshot(&[(parent, me()), (grandchild, parent.pid)], &[]);
    let killed = kill(&view, &[parent], true, false, &[]).unwrap().killed;
    assert_eq!(killed.signaled, vec![parent, grandchild]);

    exit_within(&mut child, Duration::from_secs(2)).expect("sh exits");
    let deadline = Instant::now() + Duration::from_secs(2);
    while process_key(grandchild.pid) == Some(grandchild) {
        assert!(Instant::now() < deadline, "the Descendant is still running");
        thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn a_tree_kill_spares_the_daemon_the_viewer_and_older_processes() {
    let (mut stranger, older) = spawn("exec sleep 30");
    let (mut child, parent) = spawn("sleep 30 & echo $!; sleep 30 & echo $!; wait");
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let mut next_key =
        || process_key(Pid(lines.next().unwrap().unwrap().parse().unwrap())).unwrap();
    let (viewer, other) = (next_key(), next_key());
    let daemon = process_key(me()).unwrap();

    let view = snapshot(
        &[
            (parent, me()),
            (older, parent.pid),
            (viewer, parent.pid),
            (other, parent.pid),
            (daemon, parent.pid),
        ],
        &[],
    );
    let killed = kill(&view, &[parent], true, false, &[viewer.pid])
        .unwrap()
        .killed;
    assert_eq!(killed.signaled, vec![parent, other]);
    assert_eq!(process_key(viewer.pid), Some(viewer));
    assert_eq!(process_key(older.pid), Some(older));
    stranger.kill().unwrap();
    stranger.wait().unwrap();

    exit_within(&mut child, Duration::from_secs(2)).expect("sh exits");
    let viewer = libc::pid_t::try_from(viewer.pid.0).unwrap();
    unsafe { libc::kill(viewer, libc::SIGKILL) };
}

#[test]
fn a_zombie_has_no_key() {
    let mut child = Command::new("true").spawn().unwrap();
    let pid = Pid(child.id());
    let deadline = Instant::now() + Duration::from_secs(2);
    while process_key(pid).is_some() {
        assert!(
            Instant::now() < deadline,
            "the unreaped child still has a key"
        );
        thread::sleep(Duration::from_millis(20));
    }
    child.wait().unwrap();
}

#[test]
fn init_and_pitwall_itself_are_not_permitted() {
    let init = process_key(Pid(1)).unwrap_or(ProcKey {
        pid: Pid(1),
        start: 0,
    });
    let own = process_key(me()).unwrap();
    let view = snapshot(&[], &[]);
    for target in [init, own] {
        assert_eq!(
            kill(&view, &[target], false, true, &[]).err(),
            Some(ProtoError::NotPermitted)
        );
    }
}

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use pitwall_core::client::{Client, ClientError, Starter};
use pitwall_core::collector::{Attention, CollectError, Collector, Ctx, Demand, Partial};
use pitwall_core::daemon::{Bound, DaemonError, Source};
use pitwall_core::kill::process_key;
use pitwall_core::protocol::{
    Envelope, PROTOCOL, ProtoError, Reply, Request, Response, ViewDemand, write_msg,
};
use pitwall_core::scheduler::Engine;
use pitwall_core::snapshot::{ProcKey, ProcScope, Snapshot};
use pitwall_core::units::{Pid, UnixMillis};
use pitwall_core::{DaemonConfig, DaemonSettings};

const FIXTURE: &str = include_str!("fixtures/snapshot-v1.json");
const IDLE: Duration = Duration::from_secs(60);

#[derive(Default)]
struct Inner {
    snapshot: Option<Arc<Snapshot>>,
    demands: Vec<Demand>,
    settings: Vec<DaemonSettings>,
    clients: u16,
    stopped: bool,
}

#[derive(Clone, Default)]
struct Fixture(Arc<(Mutex<Inner>, Condvar)>);

impl Fixture {
    fn published() -> Self {
        let fixture = Self::default();
        fixture.publish();
        fixture
    }

    fn publish(&self) -> u64 {
        let mut inner = self.0.0.lock().unwrap();
        let mut snapshot = inner
            .snapshot
            .as_deref()
            .cloned()
            .unwrap_or_else(unpublished_fixture);
        snapshot.seq += 1;
        let seq = snapshot.seq;
        inner.snapshot = Some(Arc::new(snapshot));
        self.0.1.notify_all();
        seq
    }

    fn demand(&self) -> Demand {
        let inner = self.0.0.lock().unwrap();
        inner.demands.last().copied().unwrap_or_default()
    }

    fn intervals(&self) -> Vec<u64> {
        let inner = self.0.0.lock().unwrap();
        let seconds = inner.settings.iter().map(|s| s.interval.as_secs());
        seconds.collect()
    }

    fn clients(&self) -> u16 {
        self.0.0.lock().unwrap().clients
    }

    fn stopped(&self) -> bool {
        self.0.0.lock().unwrap().stopped
    }
}

fn scoped(snapshot: &Snapshot, scope: ProcScope) -> Arc<Snapshot> {
    let mut snapshot = snapshot.clone();
    snapshot.processes.scope = scope;
    Arc::new(snapshot)
}

impl Source for Fixture {
    fn latest(&self, scope: ProcScope) -> Arc<Snapshot> {
        let inner = self.0.0.lock().unwrap();
        match &inner.snapshot {
            Some(snapshot) => scoped(snapshot, scope),
            None => scoped(&unpublished_fixture(), scope),
        }
    }

    fn wait_newer(&self, after: u64, scope: ProcScope, timeout: Duration) -> Option<Arc<Snapshot>> {
        let inner = self.0.0.lock().unwrap();
        let (inner, _) = self
            .0
            .1
            .wait_timeout_while(inner, timeout, |inner| {
                inner.snapshot.as_ref().is_none_or(|s| s.seq <= after)
            })
            .unwrap();
        let snapshot = inner.snapshot.as_ref()?;
        (snapshot.seq > after).then(|| scoped(snapshot, scope))
    }

    fn set_demand(&self, demand: Demand) {
        self.0.0.lock().unwrap().demands.push(demand);
    }

    fn configure(&self, settings: DaemonSettings) {
        self.0.0.lock().unwrap().settings.push(settings);
    }

    fn set_clients(&self, clients: u16) {
        self.0.0.lock().unwrap().clients = clients;
    }

    fn shutdown(&self) {
        self.0.0.lock().unwrap().stopped = true;
    }
}

fn unpublished_fixture() -> Snapshot {
    let mut snapshot: Snapshot = serde_json::from_str(FIXTURE).unwrap();
    snapshot.seq = 0;
    snapshot
}

fn config() -> DaemonConfig {
    config_with_idle(IDLE)
}

fn config_with_idle(idle_exit: Duration) -> DaemonConfig {
    let settings = DaemonSettings {
        idle_exit,
        ..DaemonSettings::default()
    };
    DaemonConfig::new(settings, None, UnixMillis(1_000))
}

fn saved_later(interval: u64, read_at: u64) -> DaemonConfig {
    let settings = DaemonSettings {
        interval: Duration::from_secs(interval),
        ..config().settings
    };
    DaemonConfig::new(settings, None, UnixMillis(read_at))
}

fn connect(path: &Path, config: &DaemonConfig) -> Client {
    Client::connect_with(path, config, no_start()).unwrap()
}

fn serve(path: &Path, source: &Fixture, idle: Duration) -> JoinHandle<Result<(), DaemonError>> {
    let bound = Bound::bind(path, config_with_idle(idle)).unwrap();
    let source = source.clone();
    thread::spawn(move || bound.serve(source))
}

fn socket_in(dir: &tempfile::TempDir) -> PathBuf {
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
    dir.path().join("daemon.sock")
}

fn no_start() -> Starter {
    Arc::new(|| panic!("a daemon was already running"))
}

fn client(path: &Path) -> Client {
    connect(path, &config())
}

fn raw(path: &Path, line: &str) -> BufReader<UnixStream> {
    let mut stream = UnixStream::connect(path).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    stream.write_all(line.as_bytes()).unwrap();
    BufReader::new(stream)
}

fn read_line(reader: &mut BufReader<UnixStream>) -> String {
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    line
}

fn read_reply(reader: &mut BufReader<UnixStream>) -> Reply {
    serde_json::from_str(&read_line(reader)).unwrap()
}

fn watching(focused: bool, processes: ProcScope) -> ViewDemand {
    ViewDemand {
        focused,
        processes,
        usage_visible: false,
    }
}

fn eventually(what: &str, mut check: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !check() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn get_returns_the_published_snapshot_stamped_with_the_config_hash() {
    let dir = tempfile::tempdir().unwrap();
    let path = socket_in(&dir);
    let source = Fixture::published();
    let _daemon = serve(&path, &source, IDLE);

    let snapshot = client(&path).get(ProcScope::All).unwrap();
    assert_eq!(snapshot.seq, 1);
    assert_eq!(snapshot.processes.scope, ProcScope::All);
    assert_eq!(snapshot.pitwall.config_hash, config().config_hash());
    assert_eq!(snapshot.sessions, unpublished_fixture().sessions);

    let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&path), 0o600);
    assert_eq!(mode(path.parent().unwrap()), 0o700);
    assert_eq!(source.demand().attention, Attention::Polled);
}

#[test]
fn a_get_before_the_first_publish_waits_for_it() {
    let dir = tempfile::tempdir().unwrap();
    let path = socket_in(&dir);
    let source = Fixture::default();
    let _daemon = serve(&path, &source, IDLE);

    let publisher = source.clone();
    thread::spawn(move || {
        thread::sleep(Duration::from_millis(2500));
        publisher.publish();
    });
    assert_eq!(client(&path).get(ProcScope::SessionsOnly).unwrap().seq, 1);
}

#[test]
fn a_get_that_outwaits_the_first_publish_gets_an_error_not_an_empty_reply() {
    let dir = tempfile::tempdir().unwrap();
    let path = socket_in(&dir);
    let _daemon = serve(&path, &Fixture::default(), IDLE);

    match client(&path).get(ProcScope::All) {
        Err(ClientError::Refused(ProtoError::BadRequest { detail })) => {
            assert!(detail.contains("no snapshot yet"), "{detail}");
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn watch_streams_each_publish_and_folds_demand() {
    let dir = tempfile::tempdir().unwrap();
    let path = socket_in(&dir);
    let source = Fixture::published();
    let _daemon = serve(&path, &source, IDLE);

    let mut watch = client(&path)
        .watch(watching(false, ProcScope::SessionsOnly))
        .unwrap();
    assert_eq!(watch.recv().unwrap().seq, 1);
    assert_eq!(source.clients(), 1);
    eventually("an unfocused demand", || {
        source.demand().attention == Attention::Unfocused
    });

    watch.set_demand(watching(true, ProcScope::All)).unwrap();
    eventually("a focused demand for every process", || {
        source.demand()
            == Demand {
                attention: Attention::Focused,
                processes: ProcScope::All,
                usage_visible: false,
            }
    });

    let seq = source.publish();
    let next = watch.recv().unwrap();
    assert_eq!(next.seq, seq);
    assert_eq!(next.processes.scope, ProcScope::All);

    drop(watch);
    eventually("no demand once the watcher left", || {
        source.demand().attention == Attention::None
    });
    assert_eq!(source.clients(), 0);
}

#[test]
fn a_watcher_that_stops_reading_is_dropped_without_stalling_others() {
    let dir = tempfile::tempdir().unwrap();
    let path = socket_in(&dir);
    let source = Fixture::published();
    let _daemon = serve(&path, &source, IDLE);

    let watch = r#"{"v":1,"req":{"op":"watch","demand":{"focused":false,"processes":"all","usage_visible":false}}}"#;
    let mut stuck = raw(&path, &format!("{watch}\n"));
    let mut live = client(&path).watch(watching(true, ProcScope::All)).unwrap();
    live.recv().unwrap();

    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(12) {
        let seq = source.publish();
        assert_eq!(live.recv().unwrap().seq, seq);
        thread::sleep(Duration::from_millis(20));
    }

    let mut rest = Vec::new();
    let _ = stuck
        .get_mut()
        .set_read_timeout(Some(Duration::from_secs(20)));
    stuck.read_to_end(&mut rest).unwrap();
    assert!(!rest.is_empty(), "the stuck watcher got its first lines");
}

#[test]
fn bad_lines_and_other_protocol_versions_get_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let path = socket_in(&dir);
    let _daemon = serve(&path, &Fixture::published(), IDLE);

    let reply = read_reply(&mut raw(&path, "{\"v\":2,\"req\":{\"op\":\"teleport\"}}\n"));
    assert_eq!(
        reply.body,
        Response::Error {
            error: ProtoError::VersionMismatch { daemon: 1 }
        }
    );

    for line in ["not json\n", "{\"v\":1,\"req\":{\"op\":\"teleport\"}}\n"] {
        let reply = read_reply(&mut raw(&path, line));
        assert!(
            matches!(
                reply.body,
                Response::Error {
                    error: ProtoError::BadRequest { .. }
                }
            ),
            "{line}"
        );
    }
}

#[test]
fn kill_runs_on_its_own_connection() {
    let dir = tempfile::tempdir().unwrap();
    let path = socket_in(&dir);
    let _daemon = serve(&path, &Fixture::published(), IDLE);

    let mut child = std::process::Command::new("sleep")
        .arg("30")
        .spawn()
        .unwrap();
    let key = process_key(Pid(child.id())).unwrap();
    let gone = ProcKey {
        pid: key.pid,
        start: key.start + 1,
    };
    let killed = client(&path).kill(vec![key, gone], false, false).unwrap();
    assert_eq!(killed.signaled, vec![key]);
    assert_eq!(killed.stale, vec![gone]);
    child.wait().unwrap();

    let init = ProcKey {
        pid: Pid(1),
        start: 0,
    };
    match client(&path).kill(vec![init], false, true) {
        Err(ClientError::Refused(ProtoError::NotPermitted)) => {}
        other => panic!("{other:?}"),
    }
}

#[test]
fn kill_is_refused_until_a_snapshot_can_check_the_agent_guard() {
    let dir = tempfile::tempdir().unwrap();
    let path = socket_in(&dir);
    let _daemon = serve(&path, &Fixture::default(), IDLE);

    let mut child = std::process::Command::new("sleep")
        .arg("30")
        .spawn()
        .unwrap();
    let key = process_key(Pid(child.id())).unwrap();
    match client(&path).kill(vec![key], false, false) {
        Err(ClientError::Refused(ProtoError::BadRequest { .. })) => {}
        other => panic!("{other:?}"),
    }
    assert!(child.try_wait().unwrap().is_none());
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn a_shutdown_during_the_grace_period_still_sends_sigkill() {
    let dir = tempfile::tempdir().unwrap();
    let path = socket_in(&dir);
    let daemon = serve(&path, &Fixture::published(), IDLE);

    let mut child = std::process::Command::new("sh")
        .args(["-c", "trap '' TERM; exec sleep 30"])
        .spawn()
        .unwrap();
    thread::sleep(Duration::from_millis(200));
    let key = process_key(Pid(child.id())).unwrap();
    let killed = client(&path).kill(vec![key], false, false).unwrap();
    assert_eq!(killed.signaled, vec![key]);

    let mut rest = String::new();
    raw(&path, "{\"v\":1,\"req\":{\"op\":\"shutdown\"}}\n")
        .read_to_string(&mut rest)
        .unwrap();
    daemon.join().unwrap().unwrap();
    let deadline = Instant::now() + Duration::from_millis(500);
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        assert!(
            Instant::now() < deadline,
            "the daemon exited before its SIGKILL"
        );
        thread::sleep(Duration::from_millis(20));
    };
    assert_eq!(status.signal(), Some(libc::SIGKILL));
}

#[test]
fn shutdown_closes_the_socket_and_stops_the_source() {
    let dir = tempfile::tempdir().unwrap();
    let path = socket_in(&dir);
    let source = Fixture::published();
    let daemon = serve(&path, &source, IDLE);

    let mut watch = client(&path).watch(watching(true, ProcScope::All)).unwrap();
    watch.recv().unwrap();

    let mut rest = String::new();
    raw(&path, "{\"v\":1,\"req\":{\"op\":\"shutdown\"}}\n")
        .read_to_string(&mut rest)
        .unwrap();
    daemon.join().unwrap().unwrap();
    assert!(!path.exists());
    assert!(source.stopped());
    assert!(watch.recv().is_err());
}

struct Hung(Arc<AtomicUsize>);

impl Collector for Hung {
    fn name(&self) -> &'static str {
        "hung"
    }

    fn cadence(&self, demand: &Demand) -> Option<Duration> {
        demand.interval(Duration::from_secs(1), Duration::from_secs(1))
    }

    fn sample(&mut self, _: &Ctx, _: &mut Vec<Partial>) -> Result<(), CollectError> {
        self.0.fetch_add(1, Ordering::SeqCst);
        loop {
            thread::park();
        }
    }
}

#[test]
fn a_reading_that_hangs_ends_the_daemon_while_the_client_still_waits() {
    let dir = tempfile::tempdir().unwrap();
    let path = socket_in(&dir);
    let readings = Arc::new(AtomicUsize::new(0));
    let hung = Hung(Arc::clone(&readings));
    let settings = DaemonSettings::default();
    let host = (*unpublished_fixture().host).clone();
    let engine = Engine::start_with(&settings, host, vec![Box::new(hung)], None);
    engine.set_demand(Demand {
        attention: Attention::Focused,
        ..Demand::default()
    });
    eventually("a hung reading", || readings.load(Ordering::SeqCst) == 1);
    let bound = Bound::bind(&path, config()).unwrap();
    let daemon = thread::spawn(move || bound.serve(engine));
    let asked = Instant::now();
    raw(&path, "{\"v\":1,\"req\":{\"op\":\"shutdown\"}}\n")
        .read_to_end(&mut Vec::new())
        .unwrap();
    let waited = asked.elapsed();
    assert!(!path.exists(), "not stopped after {waited:?}");
    assert!(waited < Duration::from_secs(5), "{waited:?}");
    daemon.join().unwrap().unwrap();
}

#[test]
fn a_watch_that_meets_a_dying_daemon_starts_the_next_one() {
    let dir = tempfile::tempdir().unwrap();
    let path = socket_in(&dir);
    let dying = std::os::unix::net::UnixListener::bind(&path).unwrap();
    let starts = Arc::new(AtomicUsize::new(0));
    let client = Client::connect_with(&path, &config(), counting_starter(&path, &starts)).unwrap();
    drop(dying);

    let mut watch = client.watch(watching(true, ProcScope::All)).unwrap();
    assert_eq!(watch.recv().unwrap().seq, 1);
    assert_eq!(starts.load(Ordering::SeqCst), 1);
}

#[test]
fn an_idle_daemon_exits_but_not_while_a_watcher_is_connected() {
    let dir = tempfile::tempdir().unwrap();
    let path = socket_in(&dir);
    let source = Fixture::published();
    let idle = Duration::from_millis(300);
    let daemon = serve(&path, &source, idle);

    let mut watch = connect(&path, &config_with_idle(idle))
        .watch(watching(false, ProcScope::SessionsOnly))
        .unwrap();
    watch.recv().unwrap();
    thread::sleep(idle * 3);
    assert!(!daemon.is_finished());

    let left = Instant::now();
    drop(watch);
    daemon.join().unwrap().unwrap();
    assert!(left.elapsed() >= idle);
    assert!(!path.exists());
}

#[test]
fn one_daemon_per_socket_and_a_stale_socket_is_replaced() {
    let dir = tempfile::tempdir().unwrap();
    let path = socket_in(&dir);
    drop(std::os::unix::net::UnixListener::bind(&path).unwrap());
    assert!(path.exists());

    let _daemon = serve(&path, &Fixture::published(), IDLE);
    assert!(matches!(
        Bound::bind(&path, config()),
        Err(DaemonError::AlreadyRunning)
    ));
    assert_eq!(client(&path).get(ProcScope::All).unwrap().seq, 1);
}

#[test]
fn a_daemon_leaves_the_socket_of_the_one_that_replaced_its_folder() {
    let dir = tempfile::tempdir().unwrap();
    let run = dir.path().join("run");
    let path = run.join("daemon.sock");
    let old = serve(&path, &Fixture::published(), IDLE);
    let mut to_old = UnixStream::connect(&path).unwrap();
    fs::remove_dir_all(&run).unwrap();
    let _new = serve(&path, &Fixture::published(), IDLE);

    to_old
        .write_all(b"{\"v\":1,\"req\":{\"op\":\"shutdown\"}}\n")
        .unwrap();
    old.join().unwrap().unwrap();
    assert!(path.exists(), "the new daemon lost its socket");
    assert_eq!(client(&path).get(ProcScope::All).unwrap().seq, 1);
}

#[test]
fn a_file_that_is_not_a_socket_is_left_alone() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("notes.txt");
    fs::write(&path, "keep me").unwrap();
    assert!(Bound::bind(&path, config()).is_err());
    assert_eq!(fs::read_to_string(&path).unwrap(), "keep me");
}

#[test]
fn a_socket_dir_that_is_a_link_or_open_to_others_is_refused_and_left_as_it_was() {
    let dir = tempfile::tempdir().unwrap();
    let shared = dir.path().join("shared");
    fs::create_dir(&shared).unwrap();
    fs::set_permissions(&shared, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(matches!(
        Bound::bind(&shared.join("daemon.sock"), config()),
        Err(DaemonError::UnsafeSocketDir)
    ));
    let mode = fs::metadata(&shared).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o755);

    let private = dir.path().join("private");
    fs::create_dir(&private).unwrap();
    fs::set_permissions(&private, fs::Permissions::from_mode(0o700)).unwrap();
    let link = dir.path().join("link");
    std::os::unix::fs::symlink(&private, &link).unwrap();
    assert!(matches!(
        Bound::bind(&link.join("daemon.sock"), config()),
        Err(DaemonError::UnsafeSocketDir)
    ));
}

fn counting_starter(path: &Path, starts: &Arc<AtomicUsize>) -> Starter {
    let path = path.to_path_buf();
    let starts = Arc::clone(starts);
    Arc::new(move || {
        starts.fetch_add(1, Ordering::SeqCst);
        let source = Fixture::published();
        drop(serve(&path, &source, IDLE));
        Ok(())
    })
}

#[test]
fn racing_clients_start_one_daemon() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("fresh").join("daemon.sock");
    let starts = Arc::new(AtomicUsize::new(0));

    let clients: Vec<_> = (0..6)
        .map(|_| {
            let path = path.clone();
            let start = counting_starter(&path, &starts);
            thread::spawn(move || {
                Client::connect_with(&path, &config(), start)
                    .unwrap()
                    .get(ProcScope::All)
                    .unwrap()
                    .seq
            })
        })
        .collect();
    for client in clients {
        assert_eq!(client.join().unwrap(), 1);
    }
    assert_eq!(starts.load(Ordering::SeqCst), 1);
    let mode = fs::metadata(path.parent().unwrap())
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o700);
}

#[test]
fn a_changed_config_file_reaches_the_running_daemon_and_drops_no_viewer() {
    let dir = tempfile::tempdir().unwrap();
    let path = socket_in(&dir);
    let source = Fixture::published();
    let _daemon = serve(&path, &source, IDLE);
    let mut other = client(&path)
        .watch(watching(false, ProcScope::SessionsOnly))
        .unwrap();
    other.recv().unwrap();

    let saved = saved_later(2, 2_000);
    let first = connect(&path, &saved).get(ProcScope::All).unwrap();
    let mut watch = connect(&path, &saved)
        .watch(watching(true, ProcScope::All))
        .unwrap();
    assert_eq!(first.seq, watch.recv().unwrap().seq);
    let now = connect(&path, &saved).get(ProcScope::All).unwrap();
    assert_eq!(now.pitwall.config_hash, saved.config_hash());
    assert_eq!(source.intervals(), [2], "told once, not by every client");

    let seq = source.publish();
    assert_eq!(watch.recv().unwrap().seq, seq);
    assert_eq!(other.recv().unwrap().seq, seq);
    assert!(!source.stopped());
}

#[test]
fn a_viewer_that_read_the_file_before_the_last_save_does_not_undo_it() {
    let dir = tempfile::tempdir().unwrap();
    let path = socket_in(&dir);
    let source = Fixture::published();
    let _daemon = serve(&path, &source, IDLE);

    connect(&path, &saved_later(2, 3_000))
        .get(ProcScope::All)
        .unwrap();
    for stale in [config(), saved_later(5, 2_999)] {
        connect(&path, &stale).get(ProcScope::All).unwrap();
    }
    assert_eq!(source.intervals(), [2]);
}

#[test]
fn a_time_from_a_clock_that_was_ahead_does_not_block_later_saves() {
    let dir = tempfile::tempdir().unwrap();
    let path = socket_in(&dir);
    let source = Fixture::published();
    let _daemon = serve(&path, &source, IDLE);

    let tomorrow = UnixMillis::now().0 + 24 * 3_600_000;
    for config in [saved_later(2, tomorrow), saved_later(3, tomorrow / 2)] {
        connect(&path, &config).get(ProcScope::All).unwrap();
    }
    assert_eq!(source.intervals(), [2, 3]);
}

#[test]
fn a_shorter_idle_exit_applies_to_the_running_daemon() {
    let dir = tempfile::tempdir().unwrap();
    let path = socket_in(&dir);
    let daemon = serve(&path, &Fixture::published(), IDLE);

    let mut shorter = config_with_idle(Duration::from_millis(100));
    shorter.saved.read_at = UnixMillis(2_000);
    connect(&path, &shorter).get(ProcScope::All).unwrap();
    eventually("the idle exit", || daemon.is_finished());
}

#[test]
fn a_save_that_meets_a_dying_daemon_finds_nobody_there() {
    let dir = tempfile::tempdir().unwrap();
    let path = socket_in(&dir);
    let dying = std::os::unix::net::UnixListener::bind(&path).unwrap();
    thread::spawn(move || {
        while let Ok((stream, _)) = dying.accept() {
            drop(stream);
        }
    });
    for _ in 0..3000 {
        assert!(!Client::configure(&path, &config().saved).unwrap());
    }
}

#[test]
fn an_interval_that_would_break_the_daemon_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let path = socket_in(&dir);
    let source = Fixture::published();
    let _daemon = serve(&path, &source, IDLE);

    for interval in [0, u64::MAX] {
        let mut line = Vec::new();
        let saved = saved_later(interval, 2_000).saved;
        let req = Request::Configure { saved };
        write_msg(&mut line, &Envelope { v: PROTOCOL, req }).unwrap();
        let reply = read_reply(&mut raw(&path, std::str::from_utf8(&line).unwrap()));
        assert!(matches!(
            reply.body,
            Response::Error {
                error: ProtoError::BadRequest { .. }
            }
        ));
    }
    assert!(source.intervals().is_empty());
}

#[test]
fn a_daemon_with_other_flags_another_file_or_a_newer_version_is_kept() {
    let dir = tempfile::tempdir().unwrap();
    let path = socket_in(&dir);
    let source = Fixture::published();
    let _daemon = serve(&path, &source, IDLE);
    for interval in [2, 3] {
        let with_flags = DaemonConfig {
            settings: saved_later(interval, 0).settings,
            ..config()
        };
        connect(&path, &with_flags).get(ProcScope::All).unwrap();
    }
    let other_file = DaemonConfig::new(
        saved_later(4, 0).settings,
        Some(Path::new("/other.toml")),
        UnixMillis(2_000),
    );
    connect(&path, &other_file).get(ProcScope::All).unwrap();
    assert!(!source.stopped());
    assert!(source.intervals().is_empty());

    let flag_on_the_saved_key = DaemonConfig {
        settings: saved_later(30, 0).settings,
        ..saved_later(2, 3_000)
    };
    connect(&path, &flag_on_the_saved_key)
        .get(ProcScope::All)
        .unwrap();
    assert_eq!(source.intervals(), [2], "the file's value, not the flag's");

    let newer = tempfile::tempdir().unwrap();
    let newer_path = socket_in(&newer);
    let listener = std::os::unix::net::UnixListener::bind(&newer_path).unwrap();
    let server = thread::spawn(move || {
        let mut snapshot = unpublished_fixture();
        snapshot.seq = 9;
        let reply = Reply {
            daemon_version: "999.0.0".into(),
            schema: 1,
            body: Response::Snapshot {
                snapshot: Box::new(snapshot),
            },
        };
        let (stream, _) = listener.accept().unwrap();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        read_line(&mut reader);
        let mut stream = stream;
        writeln!(stream, "{}", serde_json::to_string(&reply).unwrap()).unwrap();
        drop(stream);
        listener.set_nonblocking(true).unwrap();
        thread::sleep(Duration::from_millis(300));
        listener.accept().is_err()
    });
    let snapshot = connect(&newer_path, &saved_later(2, 2_000))
        .get(ProcScope::All)
        .unwrap();
    assert_eq!(snapshot.seq, 9);
    assert!(server.join().unwrap(), "the client sent no shutdown");
}

#[test]
fn demand_changes_while_another_thread_waits_in_recv() {
    let dir = tempfile::tempdir().unwrap();
    let path = socket_in(&dir);
    let source = Fixture::published();
    let _daemon = serve(&path, &source, IDLE);

    let mut watch = client(&path)
        .watch(watching(false, ProcScope::SessionsOnly))
        .unwrap();
    watch.recv().unwrap();
    let sender = watch.demand_sender().unwrap();
    let reader = thread::spawn(move || watch.recv().map(|snapshot| snapshot.seq));

    sender.set(watching(true, ProcScope::All)).unwrap();
    eventually("a focused demand with no publish in between", || {
        source.demand().attention == Attention::Focused
    });
    assert!(!reader.is_finished());

    let seq = source.publish();
    assert_eq!(reader.join().unwrap().unwrap(), seq);
}

#[test]
fn a_viewer_that_left_before_the_first_sample_stops_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let path = socket_in(&dir);
    let fixture = Fixture::default();
    let _daemon = serve(&path, &fixture, IDLE);
    let mut child = std::process::Command::new("sleep")
        .arg("30")
        .spawn()
        .unwrap();
    let key = process_key(Pid(child.id())).unwrap();
    let ask = format!(
        "{{\"v\":1,\"req\":{{\"op\":\"kill\",\"targets\":[{{\"pid\":{},\"start\":{}}}],\"tree\":false,\"allow_agent\":false}}}}\n",
        key.pid.0, key.start
    );
    let viewer = raw(&path, &ask);
    thread::sleep(Duration::from_millis(500));
    drop(viewer);
    fixture.publish();
    thread::sleep(Duration::from_millis(500));
    let ended = child.try_wait().unwrap();
    child.kill().ok();
    child.wait().unwrap();
    assert_eq!(ended, None, "it was stopped for a viewer that had left");
}

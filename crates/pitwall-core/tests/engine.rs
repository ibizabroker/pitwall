use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use pitwall_core::assemble::Assembler;
use pitwall_core::client::Client;
use pitwall_core::collector::{
    AgentProc, Attention, CollectError, Collector, Ctx, Demand, Partial, ProcessSample,
};
use pitwall_core::daemon::Bound;
use pitwall_core::protocol::ViewDemand;
use pitwall_core::scheduler::{Engine, EngineHandle};
use pitwall_core::snapshot::{
    Arch, Gpu, GpuVendor, Harness, Host, Network, Os, ProcKey, ProcScope, Process, SCHEMA, SelfCost,
};
use pitwall_core::units::{Bytes, BytesPerSec, Cores, Percent, Pid, UnixMillis};
use pitwall_core::{DaemonConfig, DaemonSettings};

type Runs = Arc<Mutex<Vec<Option<Duration>>>>;

struct RateCollector {
    runs: Runs,
    focused: Duration,
}

impl Collector for RateCollector {
    fn name(&self) -> &'static str {
        "rate"
    }

    fn cadence(&self, demand: &Demand) -> Option<Duration> {
        demand.interval(self.focused, Duration::from_secs(60))
    }

    fn set_interval(&mut self, interval: Duration) {
        self.focused = interval;
    }

    fn sample(&mut self, ctx: &Ctx, out: &mut Vec<Partial>) -> Result<(), CollectError> {
        let mut runs = self.runs.lock().unwrap();
        runs.push(ctx.dt);
        if ctx.dt.is_some() {
            out.push(Partial::Network(Network {
                at: ctx.wall,
                rx: BytesPerSec(runs.len() as u64),
                tx: BytesPerSec(0),
            }));
        }
        Ok(())
    }
}

struct Slow;

impl Collector for Slow {
    fn name(&self) -> &'static str {
        "slow"
    }

    fn cadence(&self, demand: &Demand) -> Option<Duration> {
        demand.interval(Duration::from_secs(1), Duration::from_secs(60))
    }

    fn sample(&mut self, _ctx: &Ctx, _out: &mut Vec<Partial>) -> Result<(), CollectError> {
        thread::sleep(Duration::from_millis(20));
        Ok(())
    }
}

struct NotesPriming(Arc<Mutex<Vec<bool>>>, bool);

impl Collector for NotesPriming {
    fn name(&self) -> &'static str {
        "notes_priming"
    }

    fn cadence(&self, demand: &Demand) -> Option<Duration> {
        demand.interval(Duration::from_millis(20), Duration::from_secs(60))
    }

    fn set_priming(&mut self, priming: bool) {
        self.1 = priming;
    }

    fn sample(&mut self, _ctx: &Ctx, _out: &mut Vec<Partial>) -> Result<(), CollectError> {
        self.0.lock().unwrap().push(self.1);
        Ok(())
    }
}

struct Missing {
    runs: Runs,
}

impl Collector for Missing {
    fn name(&self) -> &'static str {
        "missing"
    }

    fn cadence(&self, _demand: &Demand) -> Option<Duration> {
        Some(Duration::from_millis(10))
    }

    fn sample(&mut self, ctx: &Ctx, _out: &mut Vec<Partial>) -> Result<(), CollectError> {
        self.runs.lock().unwrap().push(ctx.dt);
        Err(CollectError::Unsupported)
    }
}

fn host() -> Host {
    Host {
        os: Os::Linux,
        os_version: "6.8.0".into(),
        arch: Arch::X86_64,
        cpu_model: "Test CPU".into(),
        logical_cores: 4,
    }
}

fn demand(attention: Attention) -> Demand {
    Demand {
        attention,
        ..Demand::default()
    }
}

fn start(focused: Duration) -> (EngineHandle, Runs) {
    let runs = Runs::default();
    let collector = RateCollector {
        runs: Arc::clone(&runs),
        focused,
    };
    let handle = Engine::start_with(
        &DaemonSettings::default(),
        host(),
        vec![Box::new(collector)],
        None,
    );
    (handle, runs)
}

const WAIT: Duration = Duration::from_secs(5);

fn wait_until(done: impl Fn() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < WAIT, "gave up waiting");
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn nothing_is_sampled_or_published_until_someone_asks() {
    let (engine, runs) = start(Duration::from_millis(10));

    let latest = engine.latest(ProcScope::SessionsOnly);
    assert_eq!(latest.seq, 0);
    assert_eq!(*latest.host, host());
    assert!(
        engine
            .wait_newer(0, ProcScope::SessionsOnly, Duration::from_millis(100))
            .is_none()
    );
    assert!(runs.lock().unwrap().is_empty());
    engine.shutdown();
}

#[test]
fn the_first_publish_waits_for_a_second_sample_about_250_ms_later() {
    let (engine, runs) = start(Duration::from_secs(60));
    let asked = Instant::now();
    engine.set_demand(demand(Attention::Polled));

    let first = engine
        .wait_newer(0, ProcScope::SessionsOnly, WAIT)
        .expect("a publish");
    let waited = asked.elapsed();

    assert_eq!(first.seq, 1);
    assert_eq!(
        first.system.network.as_ref().map(|n| n.rx),
        Some(BytesPerSec(2))
    );
    let runs = runs.lock().unwrap().clone();
    assert_eq!(runs.len(), 2);
    assert_eq!(runs[0], None);
    let gap = runs[1].expect("the second run knows its dt");
    assert!(
        (Duration::from_millis(240)..Duration::from_millis(1000)).contains(&gap),
        "{gap:?}"
    );
    assert!(waited >= Duration::from_millis(240), "{waited:?}");
    engine.shutdown();
}

#[test]
fn collectors_know_when_a_viewer_waits_for_the_first_snapshot() {
    let noted = Arc::default();
    let collector = NotesPriming(Arc::clone(&noted), false);
    let settings = DaemonSettings::default();
    let engine = Engine::start_with(&settings, host(), vec![Box::new(collector)], None);
    for _ in 0..2 {
        engine.set_demand(demand(Attention::Focused));
        wait_until(|| noted.lock().unwrap().last() == Some(&false));
        engine.set_demand(demand(Attention::None));
        wait_until(|| engine.demand_cell().get().attention == Attention::None);
        let samples = std::mem::take(&mut *noted.lock().unwrap());
        assert_eq!(samples[..2], [true, true]);
    }
    engine.shutdown();
}

#[test]
fn collectors_keep_their_cadence_and_pause_when_demand_drops() {
    let (engine, runs) = start(Duration::from_millis(20));
    engine.set_demand(demand(Attention::Focused));

    let first = engine.wait_newer(0, ProcScope::All, WAIT).expect("primed");
    let later = engine
        .wait_newer(first.seq + 3, ProcScope::All, WAIT)
        .expect("cadence keeps publishing");
    assert!(later.system.network.as_ref().unwrap().rx.0 >= 5);

    engine.set_demand(demand(Attention::None));
    thread::sleep(Duration::from_millis(60));
    let paused_at = runs.lock().unwrap().len();
    thread::sleep(Duration::from_millis(100));
    assert_eq!(runs.lock().unwrap().len(), paused_at);
    engine.shutdown();
}

#[test]
fn the_first_publish_has_the_rate_of_a_collector_that_ran_after_a_slow_one() {
    let runs = Runs::default();
    let rate = RateCollector {
        runs: Arc::clone(&runs),
        focused: Duration::from_secs(1),
    };
    let engine = Engine::start_with(
        &DaemonSettings::default(),
        host(),
        vec![Box::new(Slow), Box::new(rate)],
        None,
    );
    engine.set_demand(demand(Attention::Focused));

    let first = engine
        .wait_newer(0, ProcScope::SessionsOnly, WAIT)
        .expect("a first publish");
    assert!(first.system.network.is_some());
    engine.shutdown();
}

#[test]
fn an_unsupported_collector_runs_once_and_the_engine_still_publishes() {
    let runs = Runs::default();
    let engine = Engine::start_with(
        &DaemonSettings::default(),
        host(),
        vec![Box::new(Missing {
            runs: Arc::clone(&runs),
        })],
        None,
    );
    engine.set_demand(demand(Attention::Focused));

    let first = engine
        .wait_newer(0, ProcScope::SessionsOnly, WAIT)
        .expect("a publish with no samples");
    assert_eq!(first.seq, 1);
    assert_eq!(first.system.network, None);
    thread::sleep(Duration::from_millis(80));
    assert_eq!(runs.lock().unwrap().len(), 1);
    engine.shutdown();
}

#[test]
fn the_snapshot_reports_what_pitwall_itself_costs() {
    let engine = Engine::start_with(&DaemonSettings::default(), host(), Vec::new(), None);
    engine.set_clients(3);
    engine.set_demand(demand(Attention::Polled));
    let snapshot = engine
        .wait_newer(0, ProcScope::SessionsOnly, WAIT)
        .expect("a publish");

    let cost = &snapshot.pitwall;
    assert_eq!(cost.pid, Pid(std::process::id()));
    assert_eq!(cost.version, env!("CARGO_PKG_VERSION"));
    assert_eq!(cost.config_hash, DaemonSettings::default().config_hash());
    assert_eq!(cost.clients, 3);
    assert!(cost.rss.0 > 0);
    assert!(cost.cpu.0 >= 0.0);
    engine.shutdown();
}

#[cfg(target_os = "macos")]
#[test]
fn pitwalls_own_memory_is_what_the_footprint_tool_says() {
    let engine = Engine::start_with(&DaemonSettings::default(), host(), Vec::new(), None);
    engine.set_demand(demand(Attention::Polled));
    let daemon = engine
        .wait_newer(0, ProcScope::SessionsOnly, WAIT)
        .expect("a publish")
        .pitwall
        .rss
        .0;
    let viewer = pitwall_core::scheduler::own_use().1.0;
    let tool = footprint_of(std::process::id());
    engine.shutdown();

    for own in [daemon, viewer] {
        assert!(own.abs_diff(tool) < 1 << 20, "{own} against {tool} bytes");
    }
}

#[cfg(target_os = "macos")]
fn footprint_of(pid: u32) -> u64 {
    let output = std::process::Command::new("/usr/bin/footprint")
        .args(["--format", "bytes", "--noCategories", &pid.to_string()])
        .output()
        .expect("footprint runs");
    let text = String::from_utf8_lossy(&output.stdout);
    text.lines()
        .find_map(|line| {
            line.trim()
                .strip_prefix("phys_footprint: ")?
                .strip_suffix(" B")
        })
        .and_then(|bytes| bytes.parse().ok())
        .unwrap_or_else(|| panic!("no figure in {text:?}"))
}

#[test]
fn a_new_interval_applies_at_once_and_keeps_what_was_sampled() {
    let (engine, runs) = start(Duration::from_secs(60));
    engine.set_demand(demand(Attention::Focused));
    let primed = engine
        .wait_newer(0, ProcScope::SessionsOnly, WAIT)
        .expect("a publish");
    assert_eq!(runs.lock().unwrap().len(), 2);

    engine.configure(DaemonSettings {
        interval: Duration::from_millis(10),
        ..DaemonSettings::default()
    });
    let next = engine
        .wait_newer(primed.seq, ProcScope::SessionsOnly, WAIT)
        .expect("a publish long before the old interval is over");
    assert!(next.system.network.is_some());
    assert!(runs.lock().unwrap()[2].is_some(), "a fresh start has no dt");
    engine.shutdown();
}

#[test]
fn a_saved_interval_reaches_the_engine_through_the_socket() {
    let dir = tempfile::tempdir().unwrap();
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let socket = dir.path().join("daemon.sock");
    let every = |interval| {
        let settings = DaemonSettings {
            interval,
            ..DaemonSettings::default()
        };
        DaemonConfig::new(settings, None, UnixMillis::now())
    };
    let slow = every(Duration::from_secs(60));
    let (engine, _) = start(slow.interval);
    let bound = Bound::bind(&socket, slow.clone()).unwrap();
    let source = engine.clone();
    thread::spawn(move || bound.serve(source));
    let _watch = Client::connect_at(&socket, &slow, None)
        .unwrap()
        .watch(ViewDemand {
            focused: true,
            processes: ProcScope::SessionsOnly,
            usage_visible: false,
        })
        .unwrap();
    let seq = engine.latest(ProcScope::SessionsOnly).seq;

    let fast = every(Duration::from_millis(10));
    assert!(Client::configure(&socket, &fast.saved).unwrap());
    let next = engine.wait_newer(seq, ProcScope::SessionsOnly, WAIT);
    assert!(next.is_some(), "still sampling at the old interval");
    engine.shutdown();
}

fn cost() -> SelfCost {
    SelfCost {
        version: "0.0.0".into(),
        config_hash: 0,
        pid: Pid(1),
        cpu: Cores(0.0),
        rss: Bytes(0),
        uptime_ms: 0,
        clients: 0,
    }
}

fn key(pid: u32) -> ProcKey {
    ProcKey {
        pid: Pid(pid),
        start: u64::from(pid) * 10,
    }
}

fn process(pid: u32) -> Process {
    Process {
        key: key(pid),
        ppid: Pid(1),
        pgid: Pid(pid),
        uid: 501,
        started_at: UnixMillis(1_000),
        exe: format!("proc{pid}"),
        argc: 0,
        args: None,
        args_end: None,
        cpu: Cores(0.1),
        mem: Bytes(1 << 20),
        power: None,
        disk_read: None,
        disk_write: None,
    }
}

fn gpu(vendor: GpuVendor, index: u8) -> Gpu {
    Gpu {
        at: UnixMillis(5),
        vendor,
        index,
        name: format!("{vendor:?} {index}"),
        usage: Percent::new(10.0),
        memory: None,
        power: None,
        temp: None,
        freq_mhz: None,
        fan: None,
    }
}

fn network(rx: u64) -> Network {
    Network {
        at: UnixMillis(5),
        rx: BytesPerSec(rx),
        tx: BytesPerSec(0),
    }
}

#[test]
fn a_publish_carries_the_latest_section_values_and_counts_up() {
    let settings = DaemonSettings::default();
    let mut assembler = Assembler::new(host(), &settings);

    assembler.apply(Partial::Network(network(1)));
    assembler.apply(Partial::Network(network(2)));
    let first = assembler.publish(UnixMillis(10), ProcScope::SessionsOnly, cost());

    assert_eq!(first.schema, SCHEMA);
    assert_eq!(first.seq, 1);
    assert_eq!(first.taken_at, UnixMillis(10));
    assert_eq!(*first.host, host());
    assert_eq!(first.system.network, Some(network(2)));
    assert_eq!(first.system.cpu, None);
    assert_eq!(first.processes.at, None);
    assert_eq!(first.pitwall.config_hash, settings.config_hash());

    let second = assembler.publish(UnixMillis(20), ProcScope::SessionsOnly, cost());
    assert_eq!(second.seq, 2);
    assert_eq!(second.system.network, Some(network(2)));
}

#[test]
fn gpus_of_one_vendor_replace_only_that_vendor() {
    let mut assembler = Assembler::new(host(), &DaemonSettings::default());

    assembler.apply(Partial::Gpus {
        vendor: GpuVendor::Apple,
        gpus: vec![gpu(GpuVendor::Apple, 0)],
    });
    assembler.apply(Partial::Gpus {
        vendor: GpuVendor::Nvidia,
        gpus: vec![gpu(GpuVendor::Nvidia, 0), gpu(GpuVendor::Nvidia, 1)],
    });
    assembler.apply(Partial::Gpus {
        vendor: GpuVendor::Nvidia,
        gpus: vec![gpu(GpuVendor::Nvidia, 1)],
    });
    let snapshot = assembler.publish(UnixMillis(10), ProcScope::All, cost());

    assert_eq!(
        snapshot.system.gpus,
        vec![gpu(GpuVendor::Apple, 0), gpu(GpuVendor::Nvidia, 1)]
    );
}

#[test]
fn processes_are_sorted_by_key_and_filtered_by_scope() {
    let mut assembler = Assembler::new(host(), &DaemonSettings::default());
    assembler.apply(Partial::Processes(ProcessSample {
        at: UnixMillis(7),
        rows: vec![process(30), process(10), process(20)],
        agents: Vec::new(),
    }));

    let published = assembler.publish_scopes(UnixMillis(10), cost());
    let all = published.get(ProcScope::All);
    let keys: Vec<ProcKey> = all.processes.rows.iter().map(|row| row.key).collect();
    assert_eq!(keys, vec![key(10), key(20), key(30)]);
    assert_eq!(all.processes.scope, ProcScope::All);
    assert_eq!(all.processes.at, Some(UnixMillis(7)));

    let sessions_only = published.get(ProcScope::SessionsOnly);
    assert_eq!(sessions_only.processes.scope, ProcScope::SessionsOnly);
    assert!(
        sessions_only.processes.rows.is_empty(),
        "no Session, so no process belongs to one"
    );
    assert_eq!(sessions_only.seq, all.seq);
}

#[test]
fn agent_dirs_come_from_the_latest_process_sample_without_duplicates() {
    let mut assembler = Assembler::new(host(), &DaemonSettings::default());
    let agent = |pid, harness, dir: Option<&str>| AgentProc {
        key: key(pid),
        harness,
        cwd: PathBuf::from("/work"),
        config_dir: dir.map(PathBuf::from),
        terminal: None,
    };
    assembler.apply(Partial::Processes(ProcessSample {
        at: UnixMillis(7),
        rows: vec![process(10), process(20), process(30), process(40)],
        agents: vec![
            agent(10, Harness::Codex, Some("/home/u/.codex-work")),
            agent(20, Harness::ClaudeCode, Some("/home/u/.claude-work")),
            agent(30, Harness::Codex, Some("/home/u/.codex-work")),
            agent(40, Harness::ClaudeCode, None),
        ],
    }));

    assert_eq!(
        assembler.agent_dirs(),
        [
            (Harness::ClaudeCode, PathBuf::from("/home/u/.claude-work")),
            (Harness::Codex, PathBuf::from("/home/u/.codex-work")),
        ]
    );

    assembler.apply(Partial::Processes(ProcessSample {
        at: UnixMillis(8),
        rows: Vec::new(),
        agents: Vec::new(),
    }));
    assert!(assembler.agent_dirs().is_empty());
}

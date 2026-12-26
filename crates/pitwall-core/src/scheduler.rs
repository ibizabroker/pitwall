use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::ops::ControlFlow;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU8, AtomicU16, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle, Thread};
use std::time::{Duration, Instant};

use crate::assemble::{Assembler, Published};
use crate::collector::{Attention, CollectError, Collector, Ctx, Demand, Partial};
use crate::harness::claude::SavedReads;
use crate::history::{self, Past, Store};
use crate::settings::DaemonSettings;
use crate::snapshot::{Harness, Host, ProcScope, SelfCost, Snapshot};
use crate::units::{Bytes, Cores, Pid, UnixMillis};
use crate::{livecheck, platform};

pub enum Msg {
    Partial(Partial),
    Demand(Demand),
    Settings(DaemonSettings),
    Shutdown,
}

pub type Inbox = Sender<Msg>;

pub type AgentDirs = Mutex<Vec<(Harness, PathBuf)>>;

pub type LiveSettings = Mutex<DaemonSettings>;

#[derive(Default)]
pub struct DemandCell(AtomicU8);

impl DemandCell {
    const ALL_PROCESSES: u8 = 1 << 2;
    const USAGE_VISIBLE: u8 = 1 << 3;

    pub fn new(demand: Demand) -> Self {
        let cell = Self::default();
        cell.set(demand);
        cell
    }

    pub fn set(&self, demand: Demand) {
        let mut bits = match demand.attention {
            Attention::None => 0,
            Attention::Polled => 1,
            Attention::Unfocused => 2,
            Attention::Focused => 3,
        };
        if demand.processes == ProcScope::All {
            bits |= Self::ALL_PROCESSES;
        }
        if demand.usage_visible {
            bits |= Self::USAGE_VISIBLE;
        }
        self.0.store(bits, Ordering::Relaxed);
    }

    pub fn get(&self) -> Demand {
        let bits = self.0.load(Ordering::Relaxed);
        Demand {
            attention: match bits & 0b11 {
                0 => Attention::None,
                1 => Attention::Polled,
                2 => Attention::Unfocused,
                _ => Attention::Focused,
            },
            processes: if bits & Self::ALL_PROCESSES != 0 {
                ProcScope::All
            } else {
                ProcScope::SessionsOnly
            },
            usage_visible: bits & Self::USAGE_VISIBLE != 0,
        }
    }
}

const SAME_WAKE_WITHIN: Duration = Duration::from_millis(5);
const PRIME_GAP: Duration = Duration::from_millis(250);

pub struct Engine;

impl Engine {
    pub fn start(settings: DaemonSettings, saved: Option<(Store, Past)>) -> EngineHandle {
        let reads = match &saved {
            Some((store, _)) => SavedReads::open(store.dir()),
            None => history::state_dir()
                .map_or_else(Default::default, |dir| SavedReads::read_only(&dir)),
        };
        let collectors = platform::collectors(&settings, reads);
        let handle = Self::start_with(&settings, host::detect(), collectors, saved);
        let live = &handle.shared.settings;
        let mut blocking =
            platform::spawn_blocking(handle.inbox(), handle.demand_cell(), Arc::clone(live));
        blocking.push(livecheck::spawn(
            handle.inbox(),
            handle.demand_cell(),
            Arc::clone(&handle.shared.agent_dirs),
            Arc::clone(live),
        ));
        lock(&handle.shared.blocking).extend(blocking.iter().map(|t| t.thread().clone()));
        handle
    }

    pub fn start_with(
        settings: &DaemonSettings,
        host: Host,
        collectors: Vec<Box<dyn Collector>>,
        saved: Option<(Store, Past)>,
    ) -> EngineHandle {
        let (inbox, rx) = mpsc::channel();
        let mut assembler = Assembler::new(host, settings);
        let store = saved.map(|(store, past)| {
            assembler.restore(past);
            store
        });
        let mut meter = SelfMeter::new(settings.config_hash());
        let first = assembler.unpublished(UnixMillis::now(), meter.measure(0));
        let shared = Arc::new(Shared {
            latest: Mutex::new(Arc::new(first)),
            published: Condvar::new(),
            demand: Arc::new(DemandCell::default()),
            agent_dirs: Arc::new(Mutex::new(Vec::new())),
            settings: Arc::new(Mutex::new(settings.clone())),
            clients: AtomicU16::new(0),
            blocking: Mutex::new(Vec::new()),
            scheduler: Mutex::new(None),
        });
        let scheduler = Scheduler {
            slots: collectors.into_iter().map(Slot::new).collect(),
            heap: BinaryHeap::new(),
            assembler,
            shared: Arc::clone(&shared),
            rx,
            demand: Demand::default(),
            prime: Prime::Done,
            dirty: false,
            out: Vec::new(),
            meter,
            store,
        };
        let thread = thread::Builder::new()
            .name("pitwall-scheduler".into())
            .spawn(move || scheduler.run())
            .expect("the scheduler thread starts");
        *lock(&shared.scheduler) = Some(thread);
        EngineHandle { shared, inbox }
    }
}

struct Shared {
    latest: Mutex<Arc<Published>>,
    published: Condvar,
    demand: Arc<DemandCell>,
    agent_dirs: Arc<AgentDirs>,
    settings: Arc<LiveSettings>,
    clients: AtomicU16,
    blocking: Mutex<Vec<Thread>>,
    scheduler: Mutex<Option<JoinHandle<()>>>,
}

#[derive(Clone)]
pub struct EngineHandle {
    shared: Arc<Shared>,
    inbox: Inbox,
}

impl EngineHandle {
    pub fn latest(&self, scope: ProcScope) -> Arc<Snapshot> {
        self.published().get(scope)
    }

    pub fn published(&self) -> Arc<Published> {
        Arc::clone(&lock(&self.shared.latest))
    }

    pub fn wait_newer(
        &self,
        after: u64,
        scope: ProcScope,
        timeout: Duration,
    ) -> Option<Arc<Snapshot>> {
        let guard = lock(&self.shared.latest);
        let (guard, _) = self
            .shared
            .published
            .wait_timeout_while(guard, timeout, |latest| latest.seq() <= after)
            .unwrap_or_else(PoisonError::into_inner);
        let latest = Arc::clone(&guard);
        drop(guard);
        (latest.seq() > after).then(|| latest.get(scope))
    }

    pub fn set_demand(&self, demand: Demand) {
        let _ = self.inbox.send(Msg::Demand(demand));
    }

    pub fn configure(&self, settings: DaemonSettings) {
        *lock(&self.shared.settings) = settings.clone();
        let _ = self.inbox.send(Msg::Settings(settings));
    }

    pub fn set_clients(&self, clients: u16) {
        self.shared.clients.store(clients, Ordering::Relaxed);
    }

    pub fn inbox(&self) -> Inbox {
        self.inbox.clone()
    }

    pub fn demand_cell(&self) -> Arc<DemandCell> {
        Arc::clone(&self.shared.demand)
    }

    pub fn shutdown(&self) {
        let _ = self.inbox.send(Msg::Shutdown);
        let scheduler = lock(&self.shared.scheduler).take();
        if let Some(scheduler) = scheduler
            && scheduler.thread().id() != thread::current().id()
        {
            let _ = scheduler.join();
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

struct Slot {
    collector: Box<dyn Collector>,
    interval: Option<Duration>,
    last_run: Option<Instant>,
    last_error: Option<String>,
    unsupported: bool,
}

impl Slot {
    fn new(collector: Box<dyn Collector>) -> Self {
        Self {
            collector,
            interval: None,
            last_run: None,
            last_error: None,
            unsupported: false,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Prime {
    First,
    Second,
    Done,
}

struct Scheduler {
    slots: Vec<Slot>,
    heap: BinaryHeap<Reverse<(Instant, usize)>>,
    assembler: Assembler,
    shared: Arc<Shared>,
    rx: Receiver<Msg>,
    demand: Demand,
    prime: Prime,
    dirty: bool,
    out: Vec<Partial>,
    meter: SelfMeter,
    store: Option<Store>,
}

impl Scheduler {
    fn run(mut self) {
        'run: loop {
            let wait = self
                .heap
                .peek()
                .map(|Reverse((due, _))| due.saturating_duration_since(Instant::now()));
            let first = match wait {
                Some(wait) => self.rx.recv_timeout(wait),
                None => self.rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
            };
            match first {
                Ok(msg) => {
                    if self.handle(msg).is_break() {
                        break;
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
            while let Ok(msg) = self.rx.try_recv() {
                if self.handle(msg).is_break() {
                    break 'run;
                }
            }
            self.run_due();
            if self.prime != Prime::Done && self.heap.is_empty() {
                self.prime = Prime::Done;
                self.dirty = true;
            }
            if self.dirty && self.prime == Prime::Done {
                self.publish();
            }
        }
        if let Some(store) = &mut self.store {
            let (events, readings) = (self.assembler.events(), self.assembler.readings());
            store.finish(events, readings, UnixMillis::now());
        }
        let Self { rx, shared, .. } = self;
        drop(rx);
        unpark(&shared);
    }

    fn handle(&mut self, msg: Msg) -> ControlFlow<()> {
        match msg {
            Msg::Partial(partial) => {
                self.assembler.apply(partial);
                self.dirty = true;
            }
            Msg::Demand(demand) => {
                let was_paused = self.demand.attention == Attention::None;
                self.demand = demand;
                self.shared.demand.set(demand);
                self.prime = match demand.attention {
                    Attention::None => Prime::Done,
                    _ if was_paused => Prime::First,
                    _ => self.prime,
                };
                self.reschedule();
                unpark(&self.shared);
                if demand.attention == Attention::None {
                    self.save(true);
                }
            }
            Msg::Settings(settings) => {
                for slot in &mut self.slots {
                    slot.collector.set_interval(settings.interval);
                }
                self.assembler.configure(&settings);
                self.reschedule();
                unpark(&self.shared);
            }
            Msg::Shutdown => return ControlFlow::Break(()),
        }
        ControlFlow::Continue(())
    }

    fn reschedule(&mut self) {
        let now = Instant::now();
        self.heap.clear();
        for (index, slot) in self.slots.iter_mut().enumerate() {
            slot.interval = slot.collector.cadence(&self.demand);
            let Some(interval) = slot.interval.filter(|_| !slot.unsupported) else {
                continue;
            };
            let due = match (self.prime, slot.last_run) {
                (Prime::First, _) | (_, None) => now,
                (Prime::Second, Some(last)) => last + PRIME_GAP,
                (Prime::Done, Some(last)) => (last + interval).max(now),
            };
            self.heap.push(Reverse((due, index)));
        }
    }

    fn run_due(&mut self) {
        let start = Instant::now();
        let horizon = start + SAME_WAKE_WITHIN;
        let mut ran = false;
        while let Some(&Reverse((due, index))) = self.heap.peek() {
            if due > horizon {
                break;
            }
            self.heap.pop();
            ran = true;
            let slot = &mut self.slots[index];
            let now = Instant::now();
            let ctx = Ctx {
                now,
                wall: UnixMillis::now(),
                dt: slot.last_run.map(|last| now - last),
                agent_dirs: self.assembler.agent_dirs(),
            };
            slot.collector.set_priming(self.prime != Prime::Done);
            let result = slot.collector.sample(&ctx, &mut self.out);
            slot.last_run = Some(now);
            for partial in self.out.drain(..) {
                self.assembler.apply(partial);
                self.dirty = true;
            }
            share_agent_dirs(&self.assembler, &self.shared);
            match result {
                Ok(()) => slot.last_error = None,
                Err(CollectError::Unsupported) => {
                    slot.unsupported = true;
                    continue;
                }
                Err(CollectError::Transient(err)) => {
                    if slot.last_error.as_ref() != Some(&err) {
                        eprintln!("pitwall: {}: {err}", slot.collector.name());
                        slot.last_error = Some(err);
                    }
                }
            }
            let Some(interval) = slot.interval else {
                continue;
            };
            let next = if self.prime == Prime::First {
                start + PRIME_GAP
            } else {
                next_due(due, interval, now)
            };
            self.heap.push(Reverse((next, index)));
        }
        if ran {
            self.prime = match self.prime {
                Prime::First => Prime::Second,
                Prime::Second => {
                    self.dirty = true;
                    Prime::Done
                }
                Prime::Done => Prime::Done,
            };
        }
    }

    fn publish(&mut self) {
        self.dirty = false;
        let clients = self.shared.clients.load(Ordering::Relaxed);
        let published = self
            .assembler
            .publish_scopes(UnixMillis::now(), self.meter.measure(clients));
        *lock(&self.shared.latest) = Arc::new(published);
        self.shared.published.notify_all();
        self.save(false);
    }

    fn save(&mut self, flush: bool) {
        if let Some(store) = &mut self.store {
            let (events, readings) = (self.assembler.events(), self.assembler.readings());
            store.record(events, readings, UnixMillis::now(), flush);
        }
    }
}

fn unpark(shared: &Shared) {
    for thread in lock(&shared.blocking).iter() {
        thread.unpark();
    }
}

fn share_agent_dirs(assembler: &Assembler, shared: &Shared) {
    let dirs = assembler.agent_dirs();
    let mut shared_dirs = lock(&shared.agent_dirs);
    if shared_dirs.as_slice() != dirs {
        *shared_dirs = dirs.to_vec();
        drop(shared_dirs);
        unpark(shared);
    }
}

fn next_due(due: Instant, interval: Duration, now: Instant) -> Instant {
    let next = due + interval;
    if next > now || interval.is_zero() {
        return next.max(now);
    }
    let missed = (now - due).as_nanos() / interval.as_nanos();
    due + interval * (missed as u32 + 1)
}

struct SelfMeter {
    config_hash: u64,
    started: Instant,
    last: Option<(Instant, Duration)>,
}

impl SelfMeter {
    fn new(config_hash: u64) -> Self {
        Self {
            config_hash,
            started: Instant::now(),
            last: None,
        }
    }

    fn measure(&mut self, clients: u16) -> SelfCost {
        let now = Instant::now();
        let cpu_time = host::cpu_time();
        let (since, before) = self.last.unwrap_or((self.started, Duration::ZERO));
        let wall = now.duration_since(since).as_secs_f32();
        let cpu = if wall > 0.0 {
            cpu_time.saturating_sub(before).as_secs_f32() / wall
        } else {
            0.0
        };
        self.last = Some((now, cpu_time));
        SelfCost {
            version: env!("CARGO_PKG_VERSION").to_owned(),
            config_hash: self.config_hash,
            pid: Pid(std::process::id()),
            cpu: Cores(cpu),
            rss: Bytes(host::memory_bytes()),
            uptime_ms: now.duration_since(self.started).as_millis() as u64,
            clients,
        }
    }
}

pub fn own_use() -> (Duration, Bytes) {
    (host::cpu_time(), Bytes(host::memory_bytes()))
}

mod host {
    use std::time::Duration;

    use crate::snapshot::{Arch, Host, Os};

    pub fn detect() -> Host {
        Host {
            os: if cfg!(target_os = "macos") {
                Os::Macos
            } else if cfg!(target_os = "linux") {
                Os::Linux
            } else {
                Os::Unknown
            },
            os_version: os_version(),
            arch: if cfg!(target_arch = "aarch64") {
                Arch::Aarch64
            } else if cfg!(target_arch = "x86_64") {
                Arch::X86_64
            } else {
                Arch::Unknown
            },
            cpu_model: cpu_model(),
            logical_cores: logical_cores(),
        }
    }

    fn logical_cores() -> u16 {
        let online = unsafe { libc::sysconf(libc::_SC_NPROCESSORS_ONLN) };
        u16::try_from(online).unwrap_or(0)
    }

    pub fn cpu_time() -> Duration {
        let usage = unsafe {
            let mut usage: libc::rusage = std::mem::zeroed();
            if libc::getrusage(libc::RUSAGE_SELF, &mut usage) != 0 {
                return Duration::ZERO;
            }
            usage
        };
        let time = |t: libc::timeval| {
            Duration::new(t.tv_sec.max(0) as u64, (t.tv_usec.max(0) as u32) * 1000)
        };
        time(usage.ru_utime) + time(usage.ru_stime)
    }

    #[cfg(target_os = "macos")]
    pub fn memory_bytes() -> u64 {
        unsafe {
            let mut info: libc::rusage_info_v2 = std::mem::zeroed();
            let rc = libc::proc_pid_rusage(
                libc::getpid(),
                libc::RUSAGE_INFO_V2,
                (&mut info as *mut libc::rusage_info_v2).cast(),
            );
            if rc == 0 { info.ri_phys_footprint } else { 0 }
        }
    }

    #[cfg(target_os = "linux")]
    pub fn memory_bytes() -> u64 {
        let statm = std::fs::read_to_string("/proc/self/statm").unwrap_or_default();
        let pages: u64 = statm
            .split_whitespace()
            .nth(1)
            .and_then(|field| field.parse().ok())
            .unwrap_or(0);
        let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
        pages * u64::try_from(page).unwrap_or(4096)
    }

    #[cfg(target_os = "macos")]
    fn os_version() -> String {
        sysctl_string(c"kern.osproductversion")
    }

    #[cfg(target_os = "macos")]
    fn cpu_model() -> String {
        sysctl_string(c"machdep.cpu.brand_string")
    }

    #[cfg(target_os = "macos")]
    fn sysctl_string(name: &std::ffi::CStr) -> String {
        let mut buf = [0u8; 256];
        let mut len = buf.len();
        let rc = unsafe {
            libc::sysctlbyname(
                name.as_ptr(),
                buf.as_mut_ptr().cast(),
                &mut len,
                std::ptr::null_mut(),
                0,
            )
        };
        if rc != 0 {
            return String::new();
        }
        let text = &buf[..len.min(buf.len())];
        let end = text.iter().position(|&b| b == 0).unwrap_or(text.len());
        String::from_utf8_lossy(&text[..end]).into_owned()
    }

    #[cfg(target_os = "linux")]
    fn os_version() -> String {
        std::fs::read_to_string("/proc/sys/kernel/osrelease")
            .map(|release| release.trim().to_owned())
            .unwrap_or_default()
    }

    #[cfg(target_os = "linux")]
    fn cpu_model() -> String {
        cpu_model_in(&std::fs::read_to_string("/proc/cpuinfo").unwrap_or_default())
    }

    #[cfg(any(target_os = "linux", test))]
    fn cpu_model_in(cpuinfo: &str) -> String {
        let field = |key: &str| {
            cpuinfo.lines().find_map(|line| {
                let (name, value) = line.split_once(':')?;
                (name.trim() == key).then(|| value.trim())
            })
        };
        if let Some(model) = ["model name", "Hardware", "Model"]
            .into_iter()
            .find_map(field)
        {
            return model.to_owned();
        }
        let Some(implementer) = field("CPU implementer") else {
            return String::new();
        };
        let vendor = match implementer {
            "0x42" => "Broadcom",
            "0x43" => "Cavium",
            "0x46" => "Fujitsu",
            "0x48" => "HiSilicon",
            "0x4e" => "NVIDIA",
            "0x51" => "Qualcomm",
            "0x61" => "Apple",
            "0x6d" => "Microsoft",
            "0xc0" => "Ampere",
            _ => "Arm",
        };
        format!("{vendor} processor")
    }

    #[cfg(test)]
    #[test]
    fn an_arm64_cpu_without_a_model_name_is_named_by_its_maker() {
        let arm = |maker: &str| {
            cpu_model_in(&format!(
                "processor\t: 0\nCPU implementer\t: {maker}\nCPU part\t: 0xd0c\n"
            ))
        };
        assert_eq!(arm("0x61"), "Apple processor");
        assert_eq!(arm("0x41"), "Arm processor");
        assert_eq!(arm("0x99"), "Arm processor", "a maker with no known name");
        assert_eq!(cpu_model_in("processor\t: 0\n"), "");
        let x86 = "processor\t: 0\nmodel name\t: AMD EPYC 7763\n";
        assert_eq!(cpu_model_in(x86), "AMD EPYC 7763");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn next_due_skips_ticks_missed_while_asleep() {
        let due = Instant::now();
        let second = Duration::from_secs(1);

        assert_eq!(next_due(due, second, due), due + second);
        assert_eq!(
            next_due(due, second, due + Duration::from_millis(3500)),
            due + Duration::from_secs(4)
        );
        assert_eq!(
            next_due(due, second, due + Duration::from_secs(2)),
            due + Duration::from_secs(3)
        );
    }

    #[test]
    fn a_blocking_source_wakes_to_the_new_settings() {
        let settings = DaemonSettings::default();
        let engine = Engine::start_with(&settings, host::detect(), Vec::new(), None);
        let live = Arc::clone(&engine.shared.settings);
        let (looked, first_look) = mpsc::channel();
        let source = thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(5);
            while lock(&live).live_checks && Instant::now() < deadline {
                looked.send(()).unwrap();
                thread::park_timeout(Duration::from_secs(5));
            }
            (lock(&live).clone(), Instant::now() < deadline)
        });
        lock(&engine.shared.blocking).push(source.thread().clone());
        first_look.recv().unwrap();
        thread::sleep(Duration::from_millis(100));

        let next = DaemonSettings {
            live_checks: false,
            ..settings
        };
        engine.configure(next.clone());
        assert_eq!(source.join().unwrap(), (next, true));
        engine.shutdown();
    }

    #[test]
    fn demand_cell_returns_the_demand_it_was_given() {
        let cell = DemandCell::default();
        assert_eq!(cell.get(), Demand::default());

        for attention in [
            Attention::None,
            Attention::Polled,
            Attention::Unfocused,
            Attention::Focused,
        ] {
            for processes in [ProcScope::SessionsOnly, ProcScope::All] {
                for usage_visible in [false, true] {
                    let demand = Demand {
                        attention,
                        processes,
                        usage_visible,
                    };
                    cell.set(demand);
                    assert_eq!(cell.get(), demand);
                }
            }
        }
    }
}

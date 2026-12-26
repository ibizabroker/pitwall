use std::path::PathBuf;

use pitwall_core::DaemonSettings;
use pitwall_core::assemble::Assembler;
use pitwall_core::collector::{AgentProc, Partial, ProcessSample};
use pitwall_core::snapshot::{
    Arch, Gpu, GpuVendor, Harness, Host, Network, Os, ProcKey, ProcScope, Process, SCHEMA, SelfCost,
};
use pitwall_core::units::{Bytes, BytesPerSec, Cores, Percent, Pid, UnixMillis};

fn host() -> Host {
    Host {
        os: Os::Linux,
        os_version: "6.8.0".into(),
        arch: Arch::X86_64,
        cpu_model: "Test CPU".into(),
        logical_cores: 4,
    }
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

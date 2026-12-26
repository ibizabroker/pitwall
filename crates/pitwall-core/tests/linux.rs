#![cfg(target_os = "linux")]

use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

use pitwall_core::DaemonSettings;
use pitwall_core::collector::{CollectError, Collector, Ctx, Partial};
use pitwall_core::platform::linux::cpu::CpuCollector;
use pitwall_core::snapshot::CoreClass;
use pitwall_core::units::UnixMillis;

const STAT_1: &str = include_str!("fixtures/linux-system/proc/stat.1");
const STAT_2: &str = include_str!("fixtures/linux-system/proc/stat.2");

fn put(root: &Path, path: &str, contents: &str) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, contents).unwrap();
}

fn sample(collector: &mut dyn Collector, now: Instant) -> Result<Vec<Partial>, CollectError> {
    let ctx = Ctx {
        now,
        wall: UnixMillis(1_000),
        dt: None,
        agent_dirs: &[],
    };
    let mut out = Vec::new();
    collector.sample(&ctx, &mut out).map(|()| out)
}

#[test]
fn cpu_needs_two_samples_and_rereads_the_open_file() {
    let root = tempfile::tempdir().unwrap();
    put(root.path(), "proc/stat", STAT_1);
    put(root.path(), "proc/loadavg", "0.50 0.25 0.10 1/300 999\n");
    put(
        root.path(),
        "proc/pressure/cpu",
        "some avg10=2.00 avg60=1.00 avg300=0.50 total=10\nfull avg10=0.00 avg60=0.00 avg300=0.00 total=0\n",
    );
    put(root.path(), "sys/devices/cpu_core/cpus", "0-1\n");
    put(root.path(), "sys/devices/cpu_atom/cpus", "2-3\n");
    let mut cpu = CpuCollector::with_root(&DaemonSettings::default(), root.path());
    let start = Instant::now();

    assert_eq!(sample(&mut cpu, start).unwrap(), []);
    put(root.path(), "proc/stat", STAT_2);
    let out = sample(&mut cpu, start + Duration::from_secs(1)).unwrap();

    let [Partial::Cpu(cpu)] = out.as_slice() else {
        panic!("expected one Cpu partial, got {out:?}");
    };
    assert_eq!(cpu.usage.get(), 50.0);
    assert_eq!(cpu.load_avg, [0.5, 0.25, 0.1]);
    let classes: Vec<_> = cpu
        .classes
        .iter()
        .map(|c| (c.class, c.core_ids.clone()))
        .collect();
    assert_eq!(
        classes,
        [
            (CoreClass::Performance, vec![0, 1]),
            (CoreClass::Efficiency, vec![2, 3]),
        ]
    );
    let stall = cpu.stall.as_ref().unwrap();
    assert_eq!((stall.some_10s.get(), stall.full_10s), (2.0, None));
}

#![cfg(target_os = "linux")]

use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

use pitwall_core::DaemonSettings;
use pitwall_core::collector::{CollectError, Collector, Ctx, Partial};
use pitwall_core::platform::linux::battery::BatteryCollector;
use pitwall_core::platform::linux::cpu::CpuCollector;
use pitwall_core::platform::linux::memory::MemoryCollector;
use pitwall_core::platform::linux::net::NetCollector;
use pitwall_core::platform::linux::sensors::SensorsCollector;
use pitwall_core::snapshot::{
    BatteryState, CoreClass, MemoryPressure, PowerQuality, PressureLevel,
};
use pitwall_core::units::{BytesPerSec, Celsius, Rpm, UnixMillis, Watts};

const STAT_1: &str = include_str!("fixtures/linux-system/proc/stat.1");
const STAT_2: &str = include_str!("fixtures/linux-system/proc/stat.2");
const MEMINFO: &str = include_str!("fixtures/linux-system/proc/meminfo");
const NET_DEV_1: &str = include_str!("fixtures/linux-system/proc/net_dev.1");
const NET_DEV_2: &str = include_str!("fixtures/linux-system/proc/net_dev.2");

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

#[test]
fn memory_reports_psi_as_a_stall() {
    let root = tempfile::tempdir().unwrap();
    put(root.path(), "proc/meminfo", MEMINFO);
    put(
        root.path(),
        "proc/pressure/memory",
        "some avg10=12.00 avg60=4.00 avg300=1.00 total=10\nfull avg10=3.00 avg60=1.00 avg300=0.20 total=5\n",
    );
    let mut memory = MemoryCollector::with_root(&DaemonSettings::default(), root.path());

    let out = sample(&mut memory, Instant::now()).unwrap();

    let [Partial::Memory(memory)] = out.as_slice() else {
        panic!("expected one Memory partial, got {out:?}");
    };
    assert_eq!(memory.used.0, 6 << 30);
    let MemoryPressure::Stall { stall, .. } = &memory.pressure else {
        panic!("expected a stall, got {:?}", memory.pressure);
    };
    assert_eq!(stall.some_10s.get(), 12.0);
}

#[test]
fn a_stall_is_a_shortage_from_little_available_until_clearly_more_is() {
    use PressureLevel::{Critical, Normal};
    let root = tempfile::tempdir().unwrap();
    let available = |mb: u64| {
        let text = format!("MemTotal: 10240000 kB\nMemAvailable: {} kB\n", mb * 1024);
        put(root.path(), "proc/meminfo", &text);
    };
    available(9_000);
    put(
        root.path(),
        "proc/pressure/memory",
        "some avg10=87.00 avg60=31.00 avg300=9.00 total=10\nfull avg10=87.00 avg60=31.00 avg300=9.00 total=10\n",
    );
    let mut collector = MemoryCollector::with_root(&DaemonSettings::default(), root.path());
    let steps = [
        ("one limited program stalls", 9_000, Normal),
        ("a tenth", 1_000, Normal),
        ("less than a tenth", 999, Critical),
        ("around a tenth", 1_180, Critical),
        ("around a tenth", 870, Critical),
        ("still under 15%", 1_499, Critical),
        ("clearly more", 1_500, Normal),
        ("not yet short again", 1_180, Normal),
    ];
    for (what, mb, expected) in steps {
        available(mb);
        let out = sample(&mut collector, Instant::now()).unwrap();
        let [Partial::Memory(memory)] = out.as_slice() else {
            panic!("expected one Memory partial, got {out:?}");
        };
        assert_eq!(memory.pressure.level(), Some(expected), "{what}: {mb} MB");
    }
}

#[test]
fn network_counts_device_backed_interfaces_per_second() {
    let root = tempfile::tempdir().unwrap();
    put(root.path(), "proc/net/dev", NET_DEV_1);
    put(root.path(), "sys/class/net/eth0/device", "");
    put(root.path(), "sys/class/net/wlan0/device", "");
    let mut net = NetCollector::with_root(&DaemonSettings::default(), root.path());
    let start = Instant::now();

    assert_eq!(sample(&mut net, start).unwrap(), []);
    put(root.path(), "proc/net/dev", NET_DEV_2);
    let out = sample(&mut net, start + Duration::from_secs(2)).unwrap();

    let [Partial::Network(net)] = out.as_slice() else {
        panic!("expected one Network partial, got {out:?}");
    };
    assert_eq!(
        (net.rx, net.tx),
        (BytesPerSec(750_000), BytesPerSec(200_000))
    );
}

#[test]
fn battery_skips_peripherals_and_mains() {
    let root = tempfile::tempdir().unwrap();
    let bat = "sys/class/power_supply/BAT0";
    put(root.path(), &format!("{bat}/type"), "Battery\n");
    put(root.path(), &format!("{bat}/status"), "Discharging\n");
    put(root.path(), &format!("{bat}/energy_now"), "45000000\n");
    put(root.path(), &format!("{bat}/energy_full"), "60000000\n");
    put(root.path(), &format!("{bat}/power_now"), "15000000\n");
    put(root.path(), &format!("{bat}/cycle_count"), "88\n");
    let mouse = "sys/class/power_supply/hidpp_battery_0";
    put(root.path(), &format!("{mouse}/type"), "Battery\n");
    put(root.path(), &format!("{mouse}/scope"), "Device\n");
    put(root.path(), &format!("{mouse}/capacity"), "5\n");
    put(root.path(), "sys/class/power_supply/AC/type", "Mains\n");
    let mut battery = BatteryCollector::with_root(&DaemonSettings::default(), root.path());

    let out = sample(&mut battery, Instant::now()).unwrap();

    let [Partial::Battery(Some(battery))] = out.as_slice() else {
        panic!("expected one Battery partial, got {out:?}");
    };
    assert_eq!(battery.charge.get(), 75.0);
    assert_eq!(battery.draw, Some(Watts(15.0)));
    assert_eq!(battery.cycles, Some(88));
    assert_eq!(
        battery.state,
        BatteryState::Discharging {
            empty_in_s: Some(10_800)
        }
    );
}

#[test]
fn sensors_read_hwmon_and_rapl_power() {
    let root = tempfile::tempdir().unwrap();
    put(root.path(), "sys/class/hwmon/hwmon0/name", "coretemp\n");
    put(
        root.path(),
        "sys/class/hwmon/hwmon0/temp1_label",
        "Package id 0\n",
    );
    put(root.path(), "sys/class/hwmon/hwmon0/temp1_input", "64000\n");
    put(root.path(), "sys/class/hwmon/hwmon1/name", "nvme\n");
    put(
        root.path(),
        "sys/class/hwmon/hwmon1/temp1_label",
        "Composite\n",
    );
    put(root.path(), "sys/class/hwmon/hwmon1/temp1_input", "70500\n");
    put(
        root.path(),
        "sys/class/hwmon/hwmon1/temp2_input",
        "-128000\n",
    );
    put(root.path(), "sys/class/hwmon/hwmon2/name", "thinkpad\n");
    put(root.path(), "sys/class/hwmon/hwmon2/fan1_input", "2400\n");
    let rapl = "sys/class/powercap/intel-rapl:0";
    put(root.path(), &format!("{rapl}/name"), "package-0\n");
    put(
        root.path(),
        &format!("{rapl}/max_energy_range_uj"),
        "262143328850\n",
    );
    put(root.path(), &format!("{rapl}/energy_uj"), "1000000\n");
    let mmio = "sys/class/powercap/intel-rapl-mmio:0";
    put(root.path(), &format!("{mmio}/name"), "package-0\n");
    put(
        root.path(),
        &format!("{mmio}/max_energy_range_uj"),
        "262143328850\n",
    );
    put(root.path(), &format!("{mmio}/energy_uj"), "1000000\n");
    let mut sensors = SensorsCollector::with_root(&DaemonSettings::default(), root.path());
    let start = Instant::now();

    let first = sample(&mut sensors, start).unwrap();
    put(root.path(), &format!("{rapl}/energy_uj"), "13000000\n");
    put(root.path(), &format!("{mmio}/energy_uj"), "13000000\n");
    let second = sample(&mut sensors, start + Duration::from_secs(2)).unwrap();

    assert!(!first.iter().any(|p| matches!(p, Partial::Power(_))));
    let thermal = second.iter().find_map(|p| match p {
        Partial::Thermal(t) => Some(t),
        _ => None,
    });
    let thermal = thermal.expect("a Thermal partial");
    assert_eq!(thermal.cpu, Some(Celsius(64.0)));
    let hottest = thermal.hottest.as_ref().unwrap();
    assert_eq!(
        (hottest.label.as_str(), hottest.temp),
        ("nvme Composite", Celsius(70.5))
    );
    let fans = second.iter().find_map(|p| match p {
        Partial::Fans(f) => Some(f),
        _ => None,
    });
    let fans = fans.expect("a Fans partial");
    assert_eq!(
        fans.fans
            .iter()
            .map(|f| (f.label.as_str(), f.rpm))
            .collect::<Vec<_>>(),
        [("thinkpad fan1", Rpm(2400))]
    );
    let power = second.iter().find_map(|p| match p {
        Partial::Power(p) => Some(p),
        _ => None,
    });
    let power = power.expect("a Power partial");
    assert_eq!(power.quality, PowerQuality::Measured);
    assert_eq!(power.cpu, Some(Watts(6.0)));
    assert_eq!((power.ram, power.system, power.package), (None, None, None));
}

#[test]
fn a_computer_without_batteries_or_sensors_is_unsupported() {
    let root = tempfile::tempdir().unwrap();
    put(root.path(), "sys/class/power_supply/AC/type", "Mains\n");
    let settings = DaemonSettings::default();
    let mut battery = BatteryCollector::with_root(&settings, root.path());
    let mut sensors = SensorsCollector::with_root(&settings, root.path());

    let unsupported = Err(CollectError::Unsupported);
    assert_eq!(sample(&mut battery, Instant::now()), unsupported);
    assert_eq!(sample(&mut sensors, Instant::now()), unsupported);
}

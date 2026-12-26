pub mod battery;
pub mod cpu;
mod iokit;
pub mod macmon;
pub mod memory;
pub mod net;
pub mod procs;
pub mod sockets;

use std::sync::Arc;
use std::thread::JoinHandle;

use crate::collector::Collector;
use crate::scheduler::{DemandCell, Inbox, LiveSettings};
use crate::settings::DaemonSettings;

pub fn collectors(settings: &DaemonSettings) -> Vec<Box<dyn Collector>> {
    vec![
        Box::new(cpu::CpuCollector::new(settings)),
        Box::new(memory::MemoryCollector::new(settings)),
        Box::new(net::NetCollector::new(settings)),
        Box::new(battery::BatteryCollector::new(settings)),
        Box::new(procs::ProcsCollector::new(settings)),
        Box::new(sockets::SocketsCollector::new(settings)),
    ]
}

pub fn spawn_blocking(
    inbox: Inbox,
    demand: Arc<DemandCell>,
    settings: Arc<LiveSettings>,
) -> Vec<JoinHandle<()>> {
    vec![macmon::spawn(inbox, demand, settings)]
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;
    use crate::collector::{Ctx, Partial};
    use crate::units::UnixMillis;

    #[test]
    fn this_macs_own_cpu_memory_and_network_are_read() {
        let settings = DaemonSettings::default();
        let mut cpu = cpu::CpuCollector::new(&settings);
        let mut memory = memory::MemoryCollector::new(&settings);
        let mut net = net::NetCollector::new(&settings);
        let mut read = |dt| {
            let ctx = Ctx {
                now: Instant::now(),
                wall: UnixMillis::now(),
                dt,
                agent_dirs: &[],
            };
            let mut out = Vec::new();
            cpu.sample(&ctx, &mut out).unwrap();
            net.sample(&ctx, &mut out).unwrap();
            memory.sample(&ctx, &mut out).unwrap();
            out
        };

        let first = read(None);
        assert!(matches!(first[..], [Partial::Memory(_)]), "{first:?}");
        let wait = Duration::from_millis(300);
        std::thread::sleep(wait);
        let second = read(Some(wait));
        let [
            Partial::Cpu(cpu),
            Partial::Network(_),
            Partial::Memory(memory),
        ] = &second[..]
        else {
            panic!("{second:?}");
        };
        let cores = std::thread::available_parallelism().unwrap().get();
        assert_eq!(cpu.cores.len(), cores);
        assert!(cpu.usage.get() > 0.0 && cpu.load_avg[0] > 0.0, "{cpu:?}");
        assert!(memory.used.0 > 0 && memory.used < memory.total);
        assert!(memory.pressure.level().is_some(), "{memory:?}");
    }
}

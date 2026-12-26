pub mod battery;
pub mod cpu;
mod kept;
pub mod memory;
pub mod net;
mod nvml;
pub mod procs;
pub mod sensors;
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
        Box::new(sensors::SensorsCollector::new(settings)),
        Box::new(nvml::NvmlCollector::new(settings)),
        Box::new(procs::ProcsCollector::new(settings)),
        Box::new(sockets::SocketsCollector::new(settings)),
    ]
}

pub fn spawn_blocking(
    _inbox: Inbox,
    _demand: Arc<DemandCell>,
    _settings: Arc<LiveSettings>,
) -> Vec<JoinHandle<()>> {
    Vec::new()
}

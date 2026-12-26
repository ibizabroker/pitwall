pub mod cpu;
mod iokit;
pub mod memory;

use crate::collector::Collector;
use crate::settings::DaemonSettings;

pub fn collectors(settings: &DaemonSettings) -> Vec<Box<dyn Collector>> {
    vec![
        Box::new(cpu::CpuCollector::new(settings)),
        Box::new(memory::MemoryCollector::new(settings)),
    ]
}

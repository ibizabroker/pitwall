pub mod cpu;
mod kept;

use crate::collector::Collector;
use crate::settings::DaemonSettings;

pub fn collectors(settings: &DaemonSettings) -> Vec<Box<dyn Collector>> {
    vec![Box::new(cpu::CpuCollector::new(settings))]
}

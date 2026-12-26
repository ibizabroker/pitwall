use std::path::Path;
use std::time::Duration;

use super::cpu::parse_pressure;
use super::kept::KeptFile;
use crate::collector::{CollectError, Collector, Ctx, Demand, Partial};
use crate::settings::DaemonSettings;
use crate::snapshot::{Memory, MemoryPressure};
use crate::units::{Bytes, UnixMillis};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct MemInfo {
    total: u64,
    available: Option<u64>,
    free: u64,
    buffers: u64,
    cached: u64,
    swap_total: u64,
    swap_free: u64,
}

fn parse_meminfo(text: &str) -> Option<MemInfo> {
    let mut info = MemInfo::default();
    let mut has_total = false;
    for line in text.lines() {
        let Some((key, rest)) = line.split_once(':') else {
            continue;
        };
        let Some(kib) = rest
            .split_whitespace()
            .next()
            .and_then(|v| v.parse::<u64>().ok())
        else {
            continue;
        };
        let bytes = kib * 1024;
        match key {
            "MemTotal" => {
                info.total = bytes;
                has_total = true;
            }
            "MemAvailable" => info.available = Some(bytes),
            "MemFree" => info.free = bytes,
            "Buffers" => info.buffers = bytes,
            "Cached" => info.cached = bytes,
            "SwapTotal" => info.swap_total = bytes,
            "SwapFree" => info.swap_free = bytes,
            _ => {}
        }
    }
    has_total.then_some(info)
}

fn build_memory(info: &MemInfo, pressure: MemoryPressure, at: UnixMillis) -> Memory {
    let available = info
        .available
        .unwrap_or(info.free + info.buffers + info.cached);
    Memory {
        at,
        total: Bytes(info.total),
        used: Bytes(info.total.saturating_sub(available)),
        wired: None,
        compressed: None,
        cached: Some(Bytes(info.cached + info.buffers)),
        swap_used: Bytes(info.swap_total.saturating_sub(info.swap_free)),
        swap_total: Bytes(info.swap_total),
        pressure,
    }
}

pub struct MemoryCollector {
    interval: Duration,
    meminfo: Option<KeptFile>,
    pressure: Option<KeptFile>,
    scarce: bool,
}

fn is_scarce(memory: &Memory, was: bool) -> bool {
    let line = if was { 15 } else { 10 };
    (memory.total.0 - memory.used.0) * 100 < memory.total.0 * line
}

impl MemoryCollector {
    pub fn new(settings: &DaemonSettings) -> Self {
        Self::with_root(settings, Path::new("/"))
    }

    pub fn with_root(settings: &DaemonSettings, root: &Path) -> Self {
        Self {
            interval: settings.interval,
            meminfo: KeptFile::open(&root.join("proc/meminfo")).ok(),
            pressure: KeptFile::open_readable(&root.join("proc/pressure/memory")),
            scarce: false,
        }
    }
}

impl Collector for MemoryCollector {
    fn name(&self) -> &'static str {
        "memory"
    }

    fn cadence(&self, demand: &Demand) -> Option<Duration> {
        demand.interval(self.interval, self.interval * 5)
    }

    fn set_interval(&mut self, interval: Duration) {
        self.interval = interval;
    }

    fn sample(&mut self, ctx: &Ctx, out: &mut Vec<Partial>) -> Result<(), CollectError> {
        let meminfo = self.meminfo.as_mut().ok_or(CollectError::Unsupported)?;
        let text = meminfo
            .read()
            .map_err(|e| CollectError::Transient(format!("/proc/meminfo: {e}")))?;
        let info = parse_meminfo(text)
            .ok_or_else(|| CollectError::Transient("/proc/meminfo has no MemTotal".into()))?;
        let mut memory = build_memory(&info, MemoryPressure::Unknown, ctx.wall);
        self.scarce = is_scarce(&memory, self.scarce);
        if let Some(stall) = self
            .pressure
            .as_mut()
            .and_then(|f| f.read().ok().and_then(parse_pressure))
        {
            memory.pressure = MemoryPressure::Stall {
                stall,
                scarce: self.scarce,
            };
        }
        out.push(Partial::Memory(memory));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MEMINFO: &str = include_str!("../../../tests/fixtures/linux-system/proc/meminfo");
    const GIB: u64 = 1 << 30;

    #[test]
    fn used_is_total_minus_available_and_cached_includes_buffers() {
        let info = parse_meminfo(MEMINFO).unwrap();

        let memory = build_memory(&info, MemoryPressure::Unknown, UnixMillis(7));

        assert_eq!(memory.total, Bytes(16 * GIB));
        assert_eq!(memory.used, Bytes(6 * GIB));
        assert_eq!(memory.cached, Some(Bytes(5 * GIB)));
        assert_eq!(memory.swap_total, Bytes(4 * GIB));
        assert_eq!(memory.swap_used, Bytes(GIB));
        assert_eq!(memory.pressure, MemoryPressure::Unknown);
    }

    #[test]
    fn old_kernels_without_mem_available_estimate_it() {
        let text = "MemTotal: 1048576 kB\nMemFree: 262144 kB\nBuffers: 0 kB\nCached: 262144 kB\n";
        let info = parse_meminfo(text).unwrap();

        let memory = build_memory(&info, MemoryPressure::Unknown, UnixMillis(0));

        assert_eq!(memory.used, Bytes(GIB / 2));
        assert_eq!(memory.swap_total, Bytes(0));
    }

    #[test]
    fn meminfo_without_a_total_is_rejected() {
        assert_eq!(parse_meminfo("MemFree: 10 kB\n"), None);
    }
}

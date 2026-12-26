use std::ffi::CStr;
use std::time::Duration;

use libc::{mach_msg_type_number_t, mach_port_t};

use crate::collector::{CollectError, Collector, Ctx, Demand, Partial};
use crate::settings::DaemonSettings;
use crate::snapshot::{Memory, MemoryPressure, PressureLevel};
use crate::units::{Bytes, UnixMillis};

unsafe extern "C" {
    fn mach_host_self() -> mach_port_t;
}

pub struct MemoryCollector {
    interval: Duration,
    host: mach_port_t,
}

impl MemoryCollector {
    pub fn new(settings: &DaemonSettings) -> Self {
        Self {
            interval: settings.interval,
            host: unsafe { mach_host_self() },
        }
    }

    fn pages(&self) -> Result<Pages, CollectError> {
        let mut stats: libc::vm_statistics64 = unsafe { std::mem::zeroed() };
        let mut count: mach_msg_type_number_t = libc::HOST_VM_INFO64_COUNT;
        let status = unsafe {
            libc::host_statistics64(
                self.host,
                libc::HOST_VM_INFO64,
                (&raw mut stats).cast(),
                &mut count,
            )
        };
        if status != libc::KERN_SUCCESS {
            return Err(CollectError::Transient(format!(
                "host_statistics64 failed: {status}"
            )));
        }
        Ok(Pages {
            anonymous: stats.internal_page_count.into(),
            file_backed: stats.external_page_count.into(),
            purgeable: stats.purgeable_count.into(),
            wired: stats.wire_count.into(),
            compressor: stats.compressor_page_count.into(),
        })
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
        let total = unsafe { sysctl::<u64>(c"hw.memsize") }.ok_or(CollectError::Unsupported)?;
        let swap = unsafe { sysctl::<libc::xsw_usage>(c"vm.swapusage") }
            .map_or((0, 0), |swap| (swap.xsu_used, swap.xsu_total));
        let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) } as u64;
        let pressure = unsafe { sysctl::<i32>(c"kern.memorystatus_vm_pressure_level") };
        out.push(Partial::Memory(memory(
            ctx.wall,
            &self.pages()?,
            page,
            total,
            swap,
            pressure,
        )));
        Ok(())
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Pages {
    anonymous: u64,
    file_backed: u64,
    purgeable: u64,
    wired: u64,
    compressor: u64,
}

fn memory(
    at: UnixMillis,
    pages: &Pages,
    page: u64,
    total: u64,
    (swap_used, swap_total): (u64, u64),
    pressure: Option<i32>,
) -> Memory {
    let app = pages.anonymous.saturating_sub(pages.purgeable);
    Memory {
        at,
        total: Bytes(total),
        used: Bytes((app + pages.wired + pages.compressor) * page),
        wired: Some(Bytes(pages.wired * page)),
        compressed: Some(Bytes(pages.compressor * page)),
        cached: Some(Bytes((pages.file_backed + pages.purgeable) * page)),
        swap_used: Bytes(swap_used),
        swap_total: Bytes(swap_total),
        pressure: match pressure {
            Some(1) => MemoryPressure::Level {
                level: PressureLevel::Normal,
            },
            Some(2) => MemoryPressure::Level {
                level: PressureLevel::Warning,
            },
            Some(4) => MemoryPressure::Level {
                level: PressureLevel::Critical,
            },
            _ => MemoryPressure::Unknown,
        },
    }
}

unsafe fn sysctl<T: Copy>(name: &CStr) -> Option<T> {
    let mut value = std::mem::MaybeUninit::<T>::uninit();
    let mut len = size_of::<T>();
    let status = unsafe {
        libc::sysctlbyname(
            name.as_ptr(),
            value.as_mut_ptr().cast(),
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    if status != 0 || len != size_of::<T>() {
        return None;
    }
    Some(unsafe { value.assume_init() })
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: u64 = 16_384;

    fn pages() -> Pages {
        Pages {
            anonymous: 1_000,
            file_backed: 300,
            purgeable: 100,
            wired: 200,
            compressor: 50,
        }
    }

    #[test]
    fn used_memory_is_app_plus_wired_plus_compressed() {
        let memory = memory(UnixMillis(5), &pages(), PAGE, 1 << 34, (7, 9), Some(1));
        assert_eq!(memory.used, Bytes((900 + 200 + 50) * PAGE));
        assert_eq!(memory.wired, Some(Bytes(200 * PAGE)));
        assert_eq!(memory.compressed, Some(Bytes(50 * PAGE)));
        assert_eq!(memory.cached, Some(Bytes(400 * PAGE)));
        assert_eq!(memory.total, Bytes(1 << 34));
        assert_eq!((memory.swap_used, memory.swap_total), (Bytes(7), Bytes(9)));
    }

    #[test]
    fn the_kernel_pressure_levels_map_to_the_three_levels() {
        let level = |raw| {
            memory(UnixMillis(0), &pages(), PAGE, 0, (0, 0), raw)
                .pressure
                .level()
        };
        assert_eq!(level(Some(1)), Some(PressureLevel::Normal));
        assert_eq!(level(Some(2)), Some(PressureLevel::Warning));
        assert_eq!(level(Some(4)), Some(PressureLevel::Critical));
        assert_eq!(level(Some(3)), None);
        assert_eq!(level(None), None);
    }
}

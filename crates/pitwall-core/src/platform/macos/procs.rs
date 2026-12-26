use std::collections::HashMap;
use std::ffi::c_int;
use std::io;
use std::mem::{MaybeUninit, size_of};
use std::time::{Duration, Instant};

use crate::collector::{CollectError, Collector, Ctx, Demand, Partial, ProcessSample};
use crate::settings::DaemonSettings;
use crate::snapshot::{ProcKey, Process};
use crate::units::{Bytes, BytesPerSec, Cores, Pid, UnixMillis, Watts};

pub struct ProcsCollector {
    focused: Duration,
    background: Duration,
    timebase: Timebase,
    pids: Vec<c_int>,
    last: Option<Instant>,
    seen: HashMap<ProcKey, Counters>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Counters {
    cpu_ns: u64,
    energy_nj: u64,
    read: u64,
    written: u64,
}

impl ProcsCollector {
    pub fn new(settings: &DaemonSettings) -> Self {
        let mut timebase = Timebase { numer: 1, denom: 1 };
        unsafe { mach_timebase_info(&mut timebase) };
        Self {
            focused: settings.interval * 2,
            background: settings.interval * 10,
            timebase,
            pids: Vec::new(),
            last: None,
            seen: HashMap::new(),
        }
    }

    fn ticks_to_ns(&self, ticks: u64) -> u64 {
        (u128::from(ticks) * u128::from(self.timebase.numer) / u128::from(self.timebase.denom))
            as u64
    }
}

impl Collector for ProcsCollector {
    fn name(&self) -> &'static str {
        "procs"
    }

    fn cadence(&self, demand: &Demand) -> Option<Duration> {
        demand.interval(self.focused, self.background)
    }

    fn set_interval(&mut self, interval: Duration) {
        self.focused = interval * 2;
        self.background = interval * 10;
    }

    fn sample(&mut self, ctx: &Ctx, out: &mut Vec<Partial>) -> Result<(), CollectError> {
        list_pids(&mut self.pids)?;
        let dt = self
            .last
            .map(|last| ctx.now.saturating_duration_since(last));
        self.last = Some(ctx.now);

        let mut seen = HashMap::with_capacity(self.pids.len());
        let mut rows = Vec::with_capacity(self.pids.len());

        for &pid in &self.pids {
            let Some(bsd) = bsd_info(pid) else { continue };
            let Some(usage) = rusage(pid) else { continue };
            let key = proc_key(&bsd);

            let before = self.seen.remove(&key).unwrap_or_default();
            let counters = Counters {
                cpu_ns: self.ticks_to_ns(usage.v4.ri_user_time + usage.v4.ri_system_time),
                energy_nj: usage.ri_energy_nj,
                read: usage.v4.ri_diskio_bytesread,
                written: usage.v4.ri_diskio_byteswritten,
            };
            if let Some(dt) = dt {
                let rates = Rates::between(before, counters, dt);
                rows.push(Process {
                    key,
                    ppid: Pid(bsd.pbi_ppid),
                    pgid: Pid(bsd.pbi_pgid),
                    uid: bsd.pbi_uid,
                    started_at: UnixMillis(
                        bsd.pbi_start_tvsec * 1000 + bsd.pbi_start_tvusec / 1000,
                    ),
                    exe: kernel_name(&bsd),
                    argc: 0,
                    args: None,
                    args_end: None,
                    cpu: rates.cpu,
                    mem: Bytes(usage.v4.ri_phys_footprint),
                    power: rates.power,
                    disk_read: Some(rates.read),
                    disk_write: Some(rates.write),
                });
            }
            seen.insert(key, counters);
        }
        self.seen = seen;

        if dt.is_none() {
            return Ok(());
        }
        rows.sort_by_key(|row| row.key);
        out.push(Partial::Processes(ProcessSample { at: ctx.wall, rows }));
        Ok(())
    }
}

struct Rates {
    cpu: Cores,
    power: Option<Watts>,
    read: BytesPerSec,
    write: BytesPerSec,
}

impl Rates {
    fn between(prev: Counters, next: Counters, dt: Duration) -> Self {
        let secs = dt.as_secs_f64().max(1e-3);
        let per_sec = |a: u64, b: u64| b.saturating_sub(a) as f64 / secs;
        Self {
            cpu: Cores((per_sec(prev.cpu_ns, next.cpu_ns) / 1e9) as f32),
            power: (next.energy_nj != 0)
                .then(|| Watts((per_sec(prev.energy_nj, next.energy_nj) / 1e9) as f32)),
            read: BytesPerSec(per_sec(prev.read, next.read) as u64),
            write: BytesPerSec(per_sec(prev.written, next.written) as u64),
        }
    }
}

fn kernel_name(bsd: &libc::proc_bsdinfo) -> String {
    let name = if bsd.pbi_name[0] != 0 {
        &bsd.pbi_name[..]
    } else {
        &bsd.pbi_comm[..]
    };
    let name: Vec<u8> = name
        .iter()
        .map(|&c| c as u8)
        .take_while(|&b| b != 0)
        .collect();
    String::from_utf8_lossy(&name).into_owned()
}

fn proc_key(bsd: &libc::proc_bsdinfo) -> ProcKey {
    ProcKey {
        pid: Pid(bsd.pbi_pid),
        start: bsd.pbi_start_tvsec * 1_000_000 + bsd.pbi_start_tvusec,
    }
}

fn list_pids(pids: &mut Vec<c_int>) -> Result<(), CollectError> {
    let failed =
        || CollectError::Transient(format!("proc_listpids: {}", io::Error::last_os_error()));
    loop {
        let needed = unsafe { libc::proc_listpids(PROC_ALL_PIDS, 0, std::ptr::null_mut(), 0) };
        if needed <= 0 {
            return Err(failed());
        }
        let capacity = needed as usize / size_of::<c_int>() + 64;
        pids.clear();
        pids.resize(capacity, 0);
        let bytes = (capacity * size_of::<c_int>()) as c_int;
        let got = unsafe { libc::proc_listpids(PROC_ALL_PIDS, 0, pids.as_mut_ptr().cast(), bytes) };
        if got <= 0 {
            return Err(failed());
        }
        if got < bytes {
            pids.truncate(got as usize / size_of::<c_int>());
            pids.retain(|&pid| pid > 0);
            return Ok(());
        }
    }
}

fn bsd_info(pid: c_int) -> Option<libc::proc_bsdinfo> {
    unsafe { pid_info(pid, libc::PROC_PIDTBSDINFO) }
}

unsafe fn pid_info<T>(pid: c_int, flavor: c_int) -> Option<T> {
    let mut info = MaybeUninit::<T>::uninit();
    let size = size_of::<T>() as c_int;
    let got = unsafe { libc::proc_pidinfo(pid, flavor, 0, info.as_mut_ptr().cast(), size) };
    if got != size {
        return None;
    }
    Some(unsafe { info.assume_init() })
}

#[repr(C)]
struct RusageV6 {
    v4: libc::rusage_info_v4,
    ri_flags: u64,
    ri_user_ptime: u64,
    ri_system_ptime: u64,
    ri_pinstructions: u64,
    ri_pcycles: u64,
    ri_energy_nj: u64,
    rest: [u64; 15],
}

const _: () = assert!(size_of::<RusageV6>() == 464);
const RUSAGE_INFO_V6: c_int = 6;

fn rusage(pid: c_int) -> Option<RusageV6> {
    let mut info = MaybeUninit::<RusageV6>::uninit();
    let rc = unsafe { libc::proc_pid_rusage(pid, RUSAGE_INFO_V6, info.as_mut_ptr().cast()) };
    (rc == 0).then(|| unsafe { info.assume_init() })
}

const PROC_ALL_PIDS: u32 = 1;

#[repr(C)]
struct Timebase {
    numer: u32,
    denom: u32,
}

unsafe extern "C" {
    fn mach_timebase_info(info: *mut Timebase) -> c_int;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rates_are_per_second_and_power_is_absent_without_an_energy_counter() {
        let prev = Counters {
            cpu_ns: 1_000_000_000,
            energy_nj: 0,
            read: 100,
            written: 0,
        };
        let next = Counters {
            cpu_ns: 4_000_000_000,
            energy_nj: 0,
            read: 4_100,
            written: 2_000,
        };

        let rates = Rates::between(prev, next, Duration::from_secs(2));

        assert_eq!(rates.cpu, Cores(1.5));
        assert_eq!(rates.power, None);
        assert_eq!(rates.read, BytesPerSec(2_000));
        assert_eq!(rates.write, BytesPerSec(1_000));

        let with_energy = Counters {
            energy_nj: 3_000_000_000,
            ..next
        };
        let rates = Rates::between(
            Counters {
                energy_nj: 1_000_000_000,
                ..prev
            },
            with_energy,
            Duration::from_secs(2),
        );
        assert_eq!(rates.power, Some(Watts(1.0)));
    }

    fn ctx(now: Instant) -> Ctx<'static> {
        Ctx {
            now,
            wall: UnixMillis::now(),
            dt: None,
            agent_dirs: &[],
        }
    }

    #[test]
    fn first_sample_primes_and_the_second_lists_this_process() {
        let mut collector = ProcsCollector::new(&DaemonSettings::default());
        let mut out = Vec::new();
        let start = Instant::now();

        collector.sample(&ctx(start), &mut out).unwrap();
        assert!(out.is_empty());

        collector
            .sample(&ctx(start + Duration::from_secs(2)), &mut out)
            .unwrap();
        let [Partial::Processes(sample)] = out.as_slice() else {
            panic!("expected one process sample, got {out:?}");
        };
        assert!(sample.rows.is_sorted_by_key(|row| row.key));
        let me = sample
            .rows
            .iter()
            .find(|row| row.key.pid == Pid(std::process::id()))
            .expect("own process listed");
        assert!(me.mem.0 > 0);
        assert_eq!(me.ppid, Pid(std::os::unix::process::parent_id()));
    }
}

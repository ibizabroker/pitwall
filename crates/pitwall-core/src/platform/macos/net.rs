use std::collections::HashMap;
use std::time::Duration;

use crate::collector::{CollectError, Collector, Ctx, Demand, Partial};
use crate::settings::DaemonSettings;
use crate::snapshot::Network;
use crate::units::BytesPerSec;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Counters {
    rx: u64,
    tx: u64,
}

pub struct NetCollector {
    interval: Duration,
    previous: Option<HashMap<u32, Counters>>,
}

impl NetCollector {
    pub fn new(settings: &DaemonSettings) -> Self {
        Self {
            interval: settings.interval,
            previous: None,
        }
    }
}

impl Collector for NetCollector {
    fn name(&self) -> &'static str {
        "net"
    }

    fn cadence(&self, demand: &Demand) -> Option<Duration> {
        demand.interval(self.interval, self.interval * 5)
    }

    fn set_interval(&mut self, interval: Duration) {
        self.interval = interval;
    }

    fn sample(&mut self, ctx: &Ctx, out: &mut Vec<Partial>) -> Result<(), CollectError> {
        let now = read_interfaces()?;
        let previous = self.previous.replace(now.clone());
        let (Some(previous), Some(dt)) = (previous, ctx.dt) else {
            return Ok(());
        };
        let (rx, tx) = rates(&previous, &now, dt);
        out.push(Partial::Network(Network {
            at: ctx.wall,
            rx,
            tx,
        }));
        Ok(())
    }
}

fn read_interfaces() -> Result<HashMap<u32, Counters>, CollectError> {
    let names = unsafe { libc::if_nameindex() };
    if names.is_null() {
        return Err(CollectError::Transient(format!(
            "if_nameindex: {}",
            std::io::Error::last_os_error()
        )));
    }
    let mut indexes = Vec::new();
    unsafe {
        let mut entry = names;
        while (*entry).if_index != 0 {
            indexes.push((*entry).if_index);
            entry = entry.add(1);
        }
        libc::if_freenameindex(names);
    }
    Ok(indexes
        .into_iter()
        .filter_map(|index| Some((index, counters(&interface(index)?)?)))
        .collect())
}

fn interface(index: u32) -> Option<libc::ifmibdata> {
    let mut mib = [
        libc::CTL_NET,
        libc::PF_LINK,
        libc::NETLINK_GENERIC,
        libc::IFMIB_IFDATA,
        index as i32,
        libc::IFDATA_GENERAL,
    ];
    let mut data: libc::ifmibdata = unsafe { std::mem::zeroed() };
    let mut len = size_of::<libc::ifmibdata>();
    let status = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            mib.len() as u32,
            (&raw mut data).cast(),
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    (status == 0).then_some(data)
}

const VIRTUAL: &[&str] = &[
    "utun", "ipsec", "ppp", "gif", "stf", "awdl", "llw", "nan", "bridge", "anpi", "ap",
];

fn counters(mib: &libc::ifmibdata) -> Option<Counters> {
    let name: String = mib
        .ifmd_name
        .iter()
        .take_while(|&&c| c != 0)
        .map(|&c| char::from(c as u8))
        .collect();
    let stem = name.trim_end_matches(|c: char| c.is_ascii_digit());
    if mib.ifmd_flags & libc::IFF_LOOPBACK as u32 != 0 || VIRTUAL.contains(&stem) {
        return None;
    }
    Some(Counters {
        rx: mib.ifmd_data.ifi_ibytes,
        tx: mib.ifmd_data.ifi_obytes,
    })
}

fn rates(
    previous: &HashMap<u32, Counters>,
    now: &HashMap<u32, Counters>,
    dt: Duration,
) -> (BytesPerSec, BytesPerSec) {
    let (rx, tx) = now
        .iter()
        .filter_map(|(index, now)| Some((previous.get(index)?, now)))
        .fold((0u64, 0u64), |(rx, tx), (before, now)| {
            (
                rx + now.rx.saturating_sub(before.rx),
                tx + now.tx.saturating_sub(before.tx),
            )
        });
    let secs = dt.as_secs_f64();
    let per_sec = |bytes: u64| {
        BytesPerSec(if secs > 0.0 {
            (bytes as f64 / secs) as u64
        } else {
            0
        })
    };
    (per_sec(rx), per_sec(tx))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mib(name: &str, flags: i32, rx: u64, tx: u64) -> libc::ifmibdata {
        let mut mib: libc::ifmibdata = unsafe { std::mem::zeroed() };
        for (dst, &src) in mib.ifmd_name.iter_mut().zip(name.as_bytes()) {
            *dst = src as libc::c_char;
        }
        mib.ifmd_flags = flags as u32;
        mib.ifmd_data.ifi_ibytes = rx;
        mib.ifmd_data.ifi_obytes = tx;
        mib
    }

    #[test]
    fn loopback_and_virtual_interfaces_are_skipped() {
        assert_eq!(
            counters(&mib("lo0", libc::IFF_LOOPBACK | libc::IFF_UP, 1, 1)),
            None
        );
        for name in [
            "utun3", "ipsec0", "bridge0", "awdl0", "llw0", "anpi1", "ap1", "gif0",
        ] {
            assert_eq!(counters(&mib(name, libc::IFF_UP, 1, 1)), None, "{name}");
        }
        assert_eq!(
            counters(&mib("en0", libc::IFF_UP, 1 << 40, 200)),
            Some(Counters {
                rx: 1 << 40,
                tx: 200
            })
        );
    }

    #[test]
    fn rates_sum_interfaces_and_ignore_resets_and_newcomers() {
        let previous = HashMap::from([
            (4, Counters { rx: 1_000, tx: 0 }),
            (5, Counters { rx: 0, tx: 500 }),
            (
                6,
                Counters {
                    rx: 90_000,
                    tx: 90_000,
                },
            ),
        ]);
        let now = HashMap::from([
            (4, Counters { rx: 3_000, tx: 0 }),
            (5, Counters { rx: 0, tx: 1_500 }),
            (6, Counters { rx: 10, tx: 10 }),
            (
                7,
                Counters {
                    rx: 70_000,
                    tx: 70_000,
                },
            ),
        ]);
        let (rx, tx) = rates(&previous, &now, Duration::from_millis(500));
        assert_eq!((rx, tx), (BytesPerSec(4_000), BytesPerSec(2_000)));
    }
}

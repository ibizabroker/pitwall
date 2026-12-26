use std::collections::VecDeque;
use std::time::{Duration, Instant};

use pitwall_core::snapshot::SelfCost;
use pitwall_core::units::{Bytes, Cores, Pid};

const AVERAGED_OVER: Duration = Duration::from_secs(10);

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OwnCost {
    pub cpu: Cores,
    pub mem: Bytes,
}

#[derive(Clone, Copy)]
struct Reading {
    at: Instant,
    viewer: Duration,
    daemon: f64,
    daemon_time: f64,
}

#[derive(Default)]
pub struct Meter {
    readings: VecDeque<Reading>,
    last: Option<(Pid, u64)>,
}

impl Meter {
    pub fn read(&mut self, daemon: &SelfCost, own: (Duration, Bytes), now: Instant) -> OwnCost {
        let (viewer, memory) = own;
        let known = self.last.filter(|(pid, _)| *pid == daemon.pid);
        let since = known.map_or(0, |(_, uptime)| daemon.uptime_ms.saturating_sub(uptime));
        let since = since as f64 / 1000.0;
        self.last = Some((daemon.pid, daemon.uptime_ms));
        let before = self.readings.back();
        let sum = |part: fn(&Reading) -> f64| before.map_or(0.0, part);
        let reading = Reading {
            at: now,
            viewer,
            daemon: sum(|r| r.daemon) + since * f64::from(daemon.cpu.0),
            daemon_time: sum(|r| r.daemon_time) + since,
        };
        self.readings.push_back(reading);
        while self
            .readings
            .get(1)
            .is_some_and(|r| r.at + AVERAGED_OVER <= now)
        {
            self.readings.pop_front();
        }
        let first = self.readings[0];
        let share = |used: f64, time: f64| (time > 0.0).then(|| (used / time) as f32);
        let viewer = share(
            viewer.saturating_sub(first.viewer).as_secs_f64(),
            now.duration_since(first.at).as_secs_f64(),
        );
        let whole = share(
            reading.daemon - first.daemon,
            reading.daemon_time - first.daemon_time,
        );
        OwnCost {
            cpu: Cores(viewer.unwrap_or(0.0) + whole.unwrap_or(daemon.cpu.0)),
            mem: Bytes(memory.0 + daemon.rss.0),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MB: u64 = 1 << 20;

    fn seconds(meter: &mut Meter, start: Instant, pid: u32, uses: &[(f32, f64)]) -> Vec<f32> {
        let mut own = Duration::ZERO;
        let mut said = Vec::new();
        for (second, (daemon, viewer)) in (0u64..).zip(uses) {
            own += Duration::from_secs_f64(*viewer);
            let daemon = SelfCost {
                version: String::new(),
                config_hash: 0,
                pid: Pid(pid),
                cpu: Cores(*daemon),
                rss: Bytes(15 * MB),
                uptime_ms: 5_000 + second * 1000,
                clients: 1,
            };
            let now = start + Duration::from_secs(second);
            let cost = meter.read(&daemon, (own, Bytes(23 * MB)), now);
            assert_eq!(cost.mem, Bytes(38 * MB), "both together");
            said.push(cost.cpu.0);
        }
        said
    }

    #[test]
    fn viewer_and_daemon_are_added_up_and_bursts_are_evened_out() {
        let bursts: Vec<_> = (0..40).map(|at| (0.06 * (at % 2) as f32, 0.01)).collect();
        let said = seconds(&mut Meter::default(), Instant::now(), 7, &bursts);
        for (second, cpu) in said.iter().enumerate().skip(10) {
            assert!((cpu - 0.04).abs() < 0.0001, "{cpu} after {second} s");
        }
    }

    #[test]
    fn what_was_used_more_than_ten_seconds_ago_no_longer_counts() {
        let mut uses = vec![(1.0, 1.0); 5];
        uses.extend([(0.0, 0.0); 15]);
        let said = seconds(&mut Meter::default(), Instant::now(), 7, &uses);
        assert!((said[4] - 2.0).abs() < 0.001 && said[10] > 0.5);
        assert!(said[15..].iter().all(|cpu| *cpu == 0.0), "{said:?}");
    }

    #[test]
    fn a_new_daemon_counts_from_its_first_reading_on() {
        let (mut meter, start) = (Meter::default(), Instant::now());
        assert_eq!(seconds(&mut meter, start, 7, &[(0.5, 0.0)]), [0.5]);
        let later = start + Duration::from_secs(20);
        let said = seconds(&mut meter, later, 8, &[(0.2, 0.0), (0.2, 0.0)]);
        assert!(said.iter().all(|cpu| (cpu - 0.2).abs() < 0.001), "{said:?}");
    }
}

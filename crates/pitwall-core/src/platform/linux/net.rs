use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::kept::KeptFile;
use crate::collector::{CollectError, Collector, Ctx, Demand, Partial};
use crate::settings::DaemonSettings;
use crate::snapshot::Network;
use crate::units::BytesPerSec;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Counters {
    rx: u64,
    tx: u64,
}

fn parse_net_dev(text: &str) -> Vec<(&str, Counters)> {
    text.lines()
        .skip(2)
        .filter_map(|line| {
            let (name, rest) = line.split_once(':')?;
            let mut fields = rest.split_whitespace().map(|v| v.parse::<u64>().ok());
            let rx = fields.next()??;
            let tx = fields.nth(7)??;
            Some((name.trim(), Counters { rx, tx }))
        })
        .collect()
}

fn counted<'a>(
    rows: &[(&'a str, Counters)],
    is_physical: impl Fn(&str) -> bool,
) -> Vec<(&'a str, Counters)> {
    let candidates = rows.iter().filter(|(name, _)| *name != "lo");
    let physical: Vec<_> = candidates
        .clone()
        .filter(|(name, _)| is_physical(name))
        .copied()
        .collect();
    if physical.is_empty() {
        candidates.copied().collect()
    } else {
        physical
    }
}

fn rate(
    prev: &HashMap<String, Counters>,
    next: &HashMap<String, Counters>,
    dt: Duration,
) -> (BytesPerSec, BytesPerSec) {
    let mut delta = Counters::default();
    for (name, now) in next {
        if let Some(before) = prev.get(name) {
            delta.rx += now.rx.saturating_sub(before.rx);
            delta.tx += now.tx.saturating_sub(before.tx);
        }
    }
    let per_sec = |bytes: u64| {
        let millis = dt.as_millis().max(1);
        BytesPerSec((u128::from(bytes) * 1000 / millis) as u64)
    };
    (per_sec(delta.rx), per_sec(delta.tx))
}

pub struct NetCollector {
    interval: Duration,
    sys_net: PathBuf,
    dev: Option<KeptFile>,
    physical: HashMap<String, bool>,
    prev: Option<(Instant, HashMap<String, Counters>)>,
}

impl NetCollector {
    pub fn new(settings: &DaemonSettings) -> Self {
        Self::with_root(settings, Path::new("/"))
    }

    pub fn with_root(settings: &DaemonSettings, root: &Path) -> Self {
        Self {
            interval: settings.interval,
            sys_net: root.join("sys/class/net"),
            dev: KeptFile::open(&root.join("proc/net/dev")).ok(),
            physical: HashMap::new(),
            prev: None,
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
        let dev = self.dev.as_mut().ok_or(CollectError::Unsupported)?;
        let text = dev
            .read()
            .map_err(|e| CollectError::Transient(format!("/proc/net/dev: {e}")))?;
        let rows = parse_net_dev(text);
        self.physical
            .retain(|known, _| rows.iter().any(|(name, _)| name == known));
        for (name, _) in &rows {
            if !self.physical.contains_key(*name) {
                let backed = self.sys_net.join(name).join("device").exists();
                self.physical.insert((*name).to_owned(), backed);
            }
        }
        let next: HashMap<String, Counters> =
            counted(&rows, |name| self.physical.get(name) == Some(&true))
                .into_iter()
                .map(|(name, c)| (name.to_owned(), c))
                .collect();
        let rates = self
            .prev
            .as_ref()
            .map(|(then, before)| rate(before, &next, ctx.now.saturating_duration_since(*then)));
        self.prev = Some((ctx.now, next));
        let Some((rx, tx)) = rates else {
            return Ok(());
        };
        out.push(Partial::Network(Network {
            at: ctx.wall,
            rx,
            tx,
        }));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    const DEV_1: &str = include_str!("../../../tests/fixtures/linux-system/proc/net_dev.1");
    const DEV_2: &str = include_str!("../../../tests/fixtures/linux-system/proc/net_dev.2");

    fn sample(text: &str, physical: &[&str]) -> HashMap<String, Counters> {
        counted(&parse_net_dev(text), |name| physical.contains(&name))
            .into_iter()
            .map(|(name, c)| (name.to_owned(), c))
            .collect()
    }

    #[test]
    fn without_physical_interfaces_every_non_loopback_one_counts() {
        let rates = rate(
            &sample(DEV_1, &[]),
            &sample(DEV_2, &[]),
            Duration::from_secs(1),
        );

        assert_eq!(rates, (BytesPerSec(6_500_000), BytesPerSec(5_400_000)));
    }

    #[test]
    fn a_counter_reset_or_new_interface_adds_nothing() {
        let prev = HashMap::from([("eth0".to_owned(), Counters { rx: 900, tx: 900 })]);
        let next = HashMap::from([
            ("eth0".to_owned(), Counters { rx: 100, tx: 100 }),
            ("usb0".to_owned(), Counters { rx: 5000, tx: 5000 }),
        ]);

        let rates = rate(&prev, &next, Duration::from_secs(1));

        assert_eq!(rates, (BytesPerSec(0), BytesPerSec(0)));
    }

    #[test]
    fn interfaces_that_disappear_are_forgotten() {
        let root = tempfile::tempdir().unwrap();
        fs::create_dir_all(root.path().join("proc/net")).unwrap();
        let dev = root.path().join("proc/net/dev");
        let header = "h1\nh2\n";
        fs::write(
            &dev,
            format!("{header}eth0: 1 0 0 0 0 0 0 0 1 0 0 0 0 0 0 0\n"),
        )
        .unwrap();
        let mut collector = NetCollector::with_root(&DaemonSettings::default(), root.path());
        let ctx = Ctx {
            now: Instant::now(),
            wall: crate::units::UnixMillis(0),
            dt: None,
            agent_dirs: &[],
        };
        for veth in ["veth1", "veth2", "veth3"] {
            let row = format!("{veth}: 1 0 0 0 0 0 0 0 1 0 0 0 0 0 0 0\n");
            fs::write(
                &dev,
                format!("{header}eth0: 1 0 0 0 0 0 0 0 1 0 0 0 0 0 0 0\n{row}"),
            )
            .unwrap();
            collector.sample(&ctx, &mut Vec::new()).unwrap();
        }

        assert_eq!(collector.physical.len(), 2);
    }

    #[test]
    fn rows_without_a_space_after_the_colon_parse() {
        let text = "h1\nh2\neth0:12345 1 0 0 0 0 0 0 678 1 0 0 0 0 0 0\n";

        assert_eq!(
            parse_net_dev(text),
            [("eth0", Counters { rx: 12345, tx: 678 })]
        );
    }
}

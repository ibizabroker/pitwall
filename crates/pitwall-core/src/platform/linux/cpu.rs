use std::fs;
use std::path::Path;
use std::time::Duration;

use super::kept::KeptFile;
use crate::collector::{CollectError, Collector, Ctx, Demand, Partial};
use crate::settings::DaemonSettings;
use crate::snapshot::{CoreClass, CoreClassUsage, Cpu, Stall};
use crate::units::Percent;

pub(super) fn parse_pressure(text: &str) -> Option<Stall> {
    let mut some = None;
    let mut full = None;
    for line in text.lines() {
        let mut fields = line.split_whitespace();
        let kind = fields.next();
        let (mut avg10, mut avg60) = (None, None);
        for field in fields {
            if let Some(v) = field.strip_prefix("avg10=") {
                avg10 = v.parse::<f32>().ok();
            } else if let Some(v) = field.strip_prefix("avg60=") {
                avg60 = v.parse::<f32>().ok();
            }
        }
        let pair = avg10
            .zip(avg60)
            .map(|(a, b)| (Percent::new(a), Percent::new(b)));
        match kind {
            Some("some") => some = pair,
            Some("full") => full = pair,
            _ => {}
        }
    }
    let (some_10s, some_60s) = some?;
    Some(Stall {
        some_10s,
        some_60s,
        full_10s: full.map(|(a, _)| a),
        full_60s: full.map(|(_, b)| b),
    })
}

pub(super) fn parse_cpu_list(text: &str) -> Vec<u16> {
    let mut ids = Vec::new();
    for part in text.trim().split(',').filter(|p| !p.is_empty()) {
        let (lo, hi) = part.split_once('-').unwrap_or((part, part));
        if let (Ok(lo), Ok(hi)) = (lo.parse::<u16>(), hi.parse::<u16>()) {
            ids.extend(lo..=hi);
        }
    }
    ids
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Ticks {
    busy: u64,
    total: u64,
}

impl Ticks {
    fn parse(fields: &str) -> Option<Self> {
        let values: Vec<u64> = fields
            .split_whitespace()
            .take(8)
            .map(|v| v.parse().ok())
            .collect::<Option<_>>()?;
        if values.len() < 4 {
            return None;
        }
        let idle = values[3] + values.get(4).copied().unwrap_or(0);
        let total: u64 = values.iter().sum();
        Some(Self {
            busy: total - idle,
            total,
        })
    }

    fn since(self, prev: Self) -> Self {
        Self {
            busy: self.busy.saturating_sub(prev.busy),
            total: self.total.saturating_sub(prev.total),
        }
    }

    fn add(self, other: Self) -> Self {
        Self {
            busy: self.busy + other.busy,
            total: self.total + other.total,
        }
    }

    fn usage(self) -> Percent {
        Percent::from_ratio(self.busy, self.total)
    }
}

#[derive(Clone, Debug, PartialEq)]
struct StatSample {
    cores: Vec<Option<Ticks>>,
}

fn parse_stat(text: &str) -> Option<StatSample> {
    let mut cores = Vec::new();
    for line in text.lines() {
        let Some(rest) = line.strip_prefix("cpu") else {
            continue;
        };
        let Some((id, fields)) = rest.split_once(' ') else {
            continue;
        };
        let (Ok(id), Some(ticks)) = (id.parse::<usize>(), Ticks::parse(fields)) else {
            continue;
        };
        if cores.len() <= id {
            cores.resize(id + 1, None);
        }
        cores[id] = Some(ticks);
    }
    (!cores.is_empty()).then_some(StatSample { cores })
}

fn parse_load_avg(text: &str) -> [f32; 3] {
    let mut fields = text
        .split_whitespace()
        .map(|v| v.parse::<f32>().unwrap_or(0.0));
    [(); 3].map(|_| fields.next().unwrap_or(0.0))
}

fn classes_from_capacity(capacity: &[(u16, u32)]) -> Option<Vec<(CoreClass, Vec<u16>)>> {
    let max = capacity.iter().map(|&(_, c)| c).max()?;
    let (perf, eff): (Vec<_>, Vec<_>) = capacity.iter().partition(|&&(_, c)| c == max);
    if eff.is_empty() {
        return None;
    }
    Some(vec![
        (
            CoreClass::Performance,
            perf.iter().map(|&(id, _)| id).collect(),
        ),
        (
            CoreClass::Efficiency,
            eff.iter().map(|&(id, _)| id).collect(),
        ),
    ])
}

fn hybrid_classes(root: &Path) -> Option<Vec<(CoreClass, Vec<u16>)>> {
    let list = |name: &str| {
        fs::read_to_string(root.join("sys/devices").join(name).join("cpus"))
            .ok()
            .map(|t| parse_cpu_list(&t))
            .filter(|ids| !ids.is_empty())
    };
    if let (Some(perf), Some(eff)) = (list("cpu_core"), list("cpu_atom")) {
        return Some(vec![
            (CoreClass::Performance, perf),
            (CoreClass::Efficiency, eff),
        ]);
    }
    let cpus = root.join("sys/devices/system/cpu");
    let capacity: Vec<(u16, u32)> = fs::read_dir(&cpus)
        .ok()?
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name();
            let id = name.to_str()?.strip_prefix("cpu")?.parse::<u16>().ok()?;
            let text = fs::read_to_string(entry.path().join("cpu_capacity")).ok()?;
            Some((id, text.trim().parse().ok()?))
        })
        .collect();
    classes_from_capacity(&capacity)
}

fn build_cpu(
    prev: &StatSample,
    next: &StatSample,
    hybrid: Option<&[(CoreClass, Vec<u16>)]>,
) -> (Percent, Vec<CoreClassUsage>, Vec<Percent>) {
    let deltas: Vec<Option<Ticks>> = next
        .cores
        .iter()
        .enumerate()
        .map(|(id, now)| Some(now.as_ref()?.since(prev.cores.get(id).copied()??)))
        .collect();
    let class = |class: CoreClass, ids: Vec<u16>| {
        let ticks = ids
            .iter()
            .filter_map(|&id| deltas.get(usize::from(id)).copied().flatten())
            .fold(Ticks::default(), Ticks::add);
        CoreClassUsage {
            class,
            core_ids: ids,
            usage: ticks.usage(),
        }
    };
    let classes = match hybrid {
        Some(groups) => groups
            .iter()
            .map(|(c, ids)| class(*c, ids.clone()))
            .collect(),
        None => {
            let online = (0..deltas.len())
                .filter(|&id| deltas[id].is_some())
                .filter_map(|id| u16::try_from(id).ok())
                .collect();
            vec![class(CoreClass::Uniform, online)]
        }
    };
    let cores = deltas
        .iter()
        .map(|d| d.map_or(Percent::ZERO, Ticks::usage))
        .collect();
    let total = deltas
        .iter()
        .flatten()
        .copied()
        .fold(Ticks::default(), Ticks::add);
    (total.usage(), classes, cores)
}

pub struct CpuCollector {
    interval: Duration,
    stat: Option<KeptFile>,
    load_avg: Option<KeptFile>,
    pressure: Option<KeptFile>,
    hybrid: Option<Vec<(CoreClass, Vec<u16>)>>,
    prev: Option<StatSample>,
}

impl CpuCollector {
    pub fn new(settings: &DaemonSettings) -> Self {
        Self::with_root(settings, Path::new("/"))
    }

    pub fn with_root(settings: &DaemonSettings, root: &Path) -> Self {
        Self {
            interval: settings.interval,
            stat: KeptFile::open(&root.join("proc/stat")).ok(),
            load_avg: KeptFile::open(&root.join("proc/loadavg")).ok(),
            pressure: KeptFile::open_readable(&root.join("proc/pressure/cpu")),
            hybrid: hybrid_classes(root),
            prev: None,
        }
    }
}

impl Collector for CpuCollector {
    fn name(&self) -> &'static str {
        "cpu"
    }

    fn cadence(&self, demand: &Demand) -> Option<Duration> {
        demand.interval(self.interval, self.interval * 5)
    }

    fn set_interval(&mut self, interval: Duration) {
        self.interval = interval;
    }

    fn sample(&mut self, ctx: &Ctx, out: &mut Vec<Partial>) -> Result<(), CollectError> {
        let stat = self.stat.as_mut().ok_or(CollectError::Unsupported)?;
        let text = stat
            .read()
            .map_err(|e| CollectError::Transient(format!("/proc/stat: {e}")))?;
        let next = parse_stat(text)
            .ok_or_else(|| CollectError::Transient("/proc/stat has no cpu line".into()))?;
        let built = self
            .prev
            .as_ref()
            .map(|prev| build_cpu(prev, &next, self.hybrid.as_deref()));
        self.prev = Some(next);
        let Some((usage, classes, cores)) = built else {
            return Ok(());
        };
        let load_avg = self
            .load_avg
            .as_mut()
            .and_then(|f| f.read().ok().map(parse_load_avg))
            .unwrap_or_default();
        let stall = self
            .pressure
            .as_mut()
            .and_then(|f| f.read().ok().and_then(parse_pressure))
            .map(|s| Stall {
                full_10s: None,
                full_60s: None,
                ..s
            });
        out.push(Partial::Cpu(Cpu {
            at: ctx.wall,
            usage,
            classes,
            cores,
            load_avg,
            stall,
        }));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STAT_1: &str = include_str!("../../../tests/fixtures/linux-system/proc/stat.1");
    const STAT_2: &str = include_str!("../../../tests/fixtures/linux-system/proc/stat.2");

    fn usages(classes: &[CoreClassUsage]) -> Vec<(CoreClass, Vec<u16>, f32)> {
        classes
            .iter()
            .map(|c| (c.class, c.core_ids.clone(), c.usage.get()))
            .collect()
    }

    #[test]
    fn usage_counts_iowait_as_idle_and_skips_offline_cores() {
        let prev = parse_stat(STAT_1).unwrap();
        let next = parse_stat(STAT_2).unwrap();

        let (usage, classes, cores) = build_cpu(&prev, &next, None);

        assert_eq!(usage.get(), 50.0);
        assert_eq!(
            cores.iter().map(|p| p.get()).collect::<Vec<_>>(),
            [75.0, 25.0, 0.0, 50.0]
        );
        assert_eq!(
            usages(&classes),
            [(CoreClass::Uniform, vec![0, 1, 3], 50.0)]
        );
    }

    #[test]
    fn capacity_splits_the_biggest_cores_from_the_rest() {
        assert_eq!(
            classes_from_capacity(&[(0, 446), (1, 446), (2, 1024), (3, 871)]),
            Some(vec![
                (CoreClass::Performance, vec![2]),
                (CoreClass::Efficiency, vec![0, 1, 3]),
            ])
        );
        assert_eq!(classes_from_capacity(&[(0, 1024), (1, 1024)]), None);
        assert_eq!(classes_from_capacity(&[]), None);
    }

    #[test]
    fn cpu_list_expands_ranges() {
        assert_eq!(parse_cpu_list("0-3,8,10-11\n"), [0, 1, 2, 3, 8, 10, 11]);
        assert_eq!(parse_cpu_list(""), Vec::<u16>::new());
    }

    #[test]
    fn pressure_reads_some_and_full_averages() {
        let stall = parse_pressure(
            "some avg10=1.50 avg60=0.75 avg300=0.10 total=123\nfull avg10=0.25 avg60=0.00 avg300=0.00 total=9\n",
        )
        .unwrap();
        assert_eq!(stall.some_10s.get(), 1.5);
        assert_eq!(stall.some_60s.get(), 0.75);
        assert_eq!(stall.full_10s.map(Percent::get), Some(0.25));
        assert_eq!(stall.full_60s.map(Percent::get), Some(0.0));

        let some_only = parse_pressure("some avg10=3.00 avg60=2.00 avg300=1.00 total=5\n").unwrap();
        assert_eq!(some_only.full_10s, None);
        assert_eq!(parse_pressure(""), None);
    }
}

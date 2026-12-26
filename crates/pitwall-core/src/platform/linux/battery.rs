use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::kept::KeptFile;
use crate::collector::{CollectError, Collector, Ctx, Demand, Partial};
use crate::settings::DaemonSettings;
use crate::snapshot::{Battery, BatteryState};
use crate::units::{Percent, UnixMillis, Watts};

const ATTRS: [&str; 13] = [
    "present",
    "status",
    "capacity",
    "energy_now",
    "energy_full",
    "power_now",
    "charge_now",
    "charge_full",
    "current_now",
    "voltage_now",
    "cycle_count",
    "time_to_empty_now",
    "time_to_full_now",
];

type Values<'a> = HashMap<&'static str, &'a str>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Status {
    Discharging,
    Charging,
    NotCharging,
    Full,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Cell {
    status: Status,
    fraction: f64,
    now_wh: Option<f64>,
    full_wh: Option<f64>,
    draw_w: Option<f64>,
    cycles: Option<u32>,
    to_empty_s: Option<u32>,
    to_full_s: Option<u32>,
}

fn cell(values: &Values) -> Option<Cell> {
    let num = |key: &str| values.get(key).and_then(|v| v.trim().parse::<f64>().ok());
    if num("present") == Some(0.0) {
        return None;
    }
    let volts = num("voltage_now").map(|uv| uv / 1e6);
    let wh = |energy: &str, charge: &str| {
        num(energy)
            .map(|uwh| uwh / 1e6)
            .or_else(|| Some(num(charge)? / 1e6 * volts?))
    };
    let now_wh = wh("energy_now", "charge_now");
    let full_wh = wh("energy_full", "charge_full");
    let ratio = |now: &str, full: &str| Some(num(now)? / num(full).filter(|f| *f > 0.0)?);
    let fraction = ratio("energy_now", "energy_full")
        .or_else(|| ratio("charge_now", "charge_full"))
        .or_else(|| Some(num("capacity")? / 100.0))?;
    let draw_w = num("power_now")
        .map(|uw| uw.abs() / 1e6)
        .or_else(|| Some(num("current_now")?.abs() / 1e6 * volts?));
    let status = match values.get("status").map(|s| s.trim()) {
        Some("Charging") => Status::Charging,
        Some("Discharging") => Status::Discharging,
        Some("Full") => Status::Full,
        Some("Not charging") => Status::NotCharging,
        _ => Status::Unknown,
    };
    let seconds = |key: &str| num(key).filter(|s| *s > 0.0).map(|s| s as u32);
    Some(Cell {
        status,
        fraction: fraction.clamp(0.0, 1.0),
        now_wh,
        full_wh,
        draw_w,
        cycles: seconds("cycle_count"),
        to_empty_s: seconds("time_to_empty_now"),
        to_full_s: seconds("time_to_full_now"),
    })
}

fn summarize(cells: &[Cell], at: UnixMillis) -> Option<Battery> {
    let status = cells.iter().map(|c| c.status).min()?;
    let full: Option<f64> = cells.iter().map(|c| c.full_wh).sum();
    let now: Option<f64> = cells.iter().map(|c| c.now_wh).sum();
    let fraction = match full.filter(|f| *f > 0.0) {
        Some(full) => {
            cells
                .iter()
                .map(|c| c.fraction * c.full_wh.unwrap_or(0.0))
                .sum::<f64>()
                / full
        }
        None => cells.iter().map(|c| c.fraction).sum::<f64>() / cells.len() as f64,
    };
    let draw = cells.iter().filter_map(|c| c.draw_w).reduce(|a, b| a + b);
    let seconds_at_draw = |wh: Option<f64>| {
        let watts = draw.filter(|w| *w > 0.0)?;
        Some((wh? / watts * 3600.0) as u32)
    };
    let reported = |pick: fn(&Cell) -> Option<u32>| cells.iter().filter_map(pick).max();
    let state = match status {
        Status::Discharging => BatteryState::Discharging {
            empty_in_s: seconds_at_draw(now).or_else(|| reported(|c| c.to_empty_s)),
        },
        Status::Charging => BatteryState::Charging {
            full_in_s: seconds_at_draw(full.zip(now).map(|(f, n)| (f - n).max(0.0)))
                .or_else(|| reported(|c| c.to_full_s)),
        },
        Status::Full => BatteryState::Full,
        Status::NotCharging => BatteryState::NotCharging,
        Status::Unknown => BatteryState::Unknown,
    };
    Some(Battery {
        at,
        charge: Percent::new((fraction * 100.0) as f32),
        state,
        draw: draw.map(|w| Watts(w as f32)),
        cycles: reported(|c| c.cycles),
    })
}

enum Reading {
    Gone,
    Read(Option<Cell>),
}

struct Supply {
    files: Vec<(&'static str, KeptFile)>,
}

impl Supply {
    fn read(&mut self) -> Reading {
        let mut texts = Vec::with_capacity(self.files.len());
        for (attr, file) in &mut self.files {
            match file.read() {
                Ok(text) => texts.push((*attr, text.to_owned())),
                Err(e) if e.raw_os_error() == Some(libc::ENODEV) => return Reading::Gone,
                Err(_) => {}
            }
        }
        let values: Values = texts.iter().map(|(a, t)| (*a, t.as_str())).collect();
        Reading::Read(cell(&values))
    }
}

fn discover(dir: &Path) -> Vec<Supply> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    paths.sort();
    paths
        .into_iter()
        .filter(|path| {
            let read = |name: &str| fs::read_to_string(path.join(name)).unwrap_or_default();
            read("type").trim() == "Battery" && read("scope").trim() != "Device"
        })
        .map(|path| Supply {
            files: ATTRS
                .iter()
                .filter_map(|&attr| Some((attr, KeptFile::open(&path.join(attr)).ok()?)))
                .collect(),
        })
        .collect()
}

pub struct BatteryCollector {
    interval: Duration,
    dir: PathBuf,
    supplies: Vec<Supply>,
    had_battery: bool,
}

impl BatteryCollector {
    pub fn new(settings: &DaemonSettings) -> Self {
        Self::with_root(settings, Path::new("/"))
    }

    pub fn with_root(settings: &DaemonSettings, root: &Path) -> Self {
        let dir = root.join("sys/class/power_supply");
        let supplies = discover(&dir);
        Self {
            interval: settings.interval,
            had_battery: !supplies.is_empty(),
            supplies,
            dir,
        }
    }
}

impl Collector for BatteryCollector {
    fn name(&self) -> &'static str {
        "battery"
    }

    fn cadence(&self, demand: &Demand) -> Option<Duration> {
        demand.interval(self.interval * 30, self.interval * 60)
    }

    fn set_interval(&mut self, interval: Duration) {
        self.interval = interval;
    }

    fn sample(&mut self, ctx: &Ctx, out: &mut Vec<Partial>) -> Result<(), CollectError> {
        if !self.had_battery {
            return Err(CollectError::Unsupported);
        }
        if self.supplies.is_empty() {
            self.supplies = discover(&self.dir);
        }
        let mut cells = Vec::with_capacity(self.supplies.len());
        let mut gone = false;
        for supply in &mut self.supplies {
            match supply.read() {
                Reading::Read(cell) => cells.extend(cell),
                Reading::Gone => gone = true,
            }
        }
        if gone {
            self.supplies = discover(&self.dir);
        }
        out.push(Partial::Battery(summarize(&cells, ctx.wall)));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn values<'a>(pairs: &[(&'static str, &'a str)]) -> Values<'a> {
        pairs.iter().copied().collect()
    }

    #[test]
    fn charge_reporting_battery_converts_with_voltage() {
        let bat = cell(&values(&[
            ("status", "Charging"),
            ("charge_now", "3000000"),
            ("charge_full", "4000000"),
            ("current_now", "-2000000"),
            ("voltage_now", "12000000"),
            ("cycle_count", "0"),
        ]))
        .unwrap();

        let battery = summarize(&[bat], UnixMillis(0)).unwrap();

        assert_eq!(battery.charge.get(), 75.0);
        assert_eq!(battery.draw, Some(Watts(24.0)));
        assert_eq!(battery.cycles, None);
        assert_eq!(
            battery.state,
            BatteryState::Charging {
                full_in_s: Some(1800)
            }
        );
    }

    #[test]
    fn two_batteries_weigh_charge_by_capacity_and_discharging_wins() {
        let small = cell(&values(&[
            ("status", "Not charging"),
            ("energy_now", "20000000"),
            ("energy_full", "20000000"),
        ]))
        .unwrap();
        let big = cell(&values(&[
            ("status", "Discharging"),
            ("energy_now", "20000000"),
            ("energy_full", "60000000"),
            ("power_now", "8000000"),
        ]))
        .unwrap();

        let battery = summarize(&[small, big], UnixMillis(0)).unwrap();

        assert_eq!(battery.charge.get(), 50.0);
        assert_eq!(
            battery.state,
            BatteryState::Discharging {
                empty_in_s: Some(18_000)
            }
        );
    }

    fn charge(collector: &mut BatteryCollector) -> Option<f32> {
        let ctx = Ctx {
            now: std::time::Instant::now(),
            wall: UnixMillis(0),
            dt: None,
            agent_dirs: &[],
        };
        let mut out = Vec::new();
        collector.sample(&ctx, &mut out).unwrap();
        match out.pop() {
            Some(Partial::Battery(battery)) => battery.map(|b| b.charge.get()),
            other => panic!("unexpected partial {other:?}"),
        }
    }

    #[test]
    fn a_pulled_battery_reads_as_none_until_it_comes_back() {
        let root = tempfile::tempdir().unwrap();
        let bat = root.path().join("sys/class/power_supply/BAT0");
        let insert = || {
            fs::create_dir_all(&bat).unwrap();
            for (attr, value) in [("type", "Battery"), ("status", "Full"), ("capacity", "80")] {
                fs::write(bat.join(attr), value).unwrap();
            }
        };
        insert();
        let mut collector = BatteryCollector::with_root(&DaemonSettings::default(), root.path());
        assert_eq!(charge(&mut collector), Some(80.0));

        fs::remove_dir_all(&bat).unwrap();
        collector.supplies = discover(&collector.dir);
        assert_eq!(charge(&mut collector), None);

        insert();
        assert_eq!(charge(&mut collector), Some(80.0));
    }

    #[test]
    fn capacity_alone_is_enough_and_an_empty_bay_is_skipped() {
        let bat = cell(&values(&[("status", "Full"), ("capacity", "100")])).unwrap();
        let battery = summarize(&[bat], UnixMillis(0)).unwrap();
        assert_eq!(battery.charge.get(), 100.0);
        assert_eq!(battery.state, BatteryState::Full);
        assert_eq!(battery.draw, None);

        assert_eq!(cell(&values(&[("present", "0"), ("capacity", "40")])), None);
        assert_eq!(summarize(&[], UnixMillis(0)), None);
    }
}

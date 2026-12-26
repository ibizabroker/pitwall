use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::kept::KeptFile;
use crate::collector::{CollectError, Collector, Ctx, Demand, Partial};
use crate::settings::DaemonSettings;
use crate::snapshot::{Fan, Fans, Power, PowerQuality, TempSensor, Thermal};
use crate::units::{Celsius, Rpm, UnixMillis, Watts};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
    Cpu,
    Gpu,
    Other,
}

fn part_of(chip: &str) -> Part {
    match chip {
        "coretemp" | "k10temp" | "zenpower" | "cpu_thermal" => Part::Cpu,
        "amdgpu" | "radeon" | "nouveau" | "i915" | "xe" => Part::Gpu,
        c if c.contains("cpu") => Part::Cpu,
        c if c.contains("gpu") => Part::Gpu,
        _ => Part::Other,
    }
}

fn valid_celsius(millis: i64) -> Option<Celsius> {
    (millis > 0 && millis < 127_000).then(|| Celsius(millis as f32 / 1000.0))
}

struct TempInput {
    label: String,
    part: Part,
    file: KeptFile,
}

struct FanInput {
    label: String,
    max: Option<Rpm>,
    file: KeptFile,
}

fn read_trimmed(path: &Path) -> Option<String> {
    let text = fs::read_to_string(path).ok()?;
    Some(text.trim().to_owned()).filter(|t| !t.is_empty())
}

fn sorted_entries(dir: &Path) -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = fs::read_dir(dir)
        .map(|entries| entries.flatten().map(|e| e.path()).collect())
        .unwrap_or_default();
    paths.sort();
    paths
}

fn discover_hwmon(dir: &Path) -> (Vec<TempInput>, Vec<FanInput>) {
    let (mut temps, mut fans) = (Vec::new(), Vec::new());
    for hwmon in sorted_entries(dir) {
        let base = if hwmon.join("name").exists() {
            hwmon
        } else {
            hwmon.join("device")
        };
        let Some(chip) = read_trimmed(&base.join("name")) else {
            continue;
        };
        for path in sorted_entries(&base) {
            let Some(file_name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            let Some(stem) = file_name.strip_suffix("_input") else {
                continue;
            };
            let label = read_trimmed(&base.join(format!("{stem}_label")))
                .unwrap_or_else(|| stem.to_owned());
            let Ok(file) = KeptFile::open(&path) else {
                continue;
            };
            if stem.starts_with("temp") {
                temps.push(TempInput {
                    label: format!("{chip} {label}"),
                    part: part_of(&chip),
                    file,
                });
            } else if stem.starts_with("fan") {
                let max = read_trimmed(&base.join(format!("{stem}_max")))
                    .and_then(|m| m.parse().ok())
                    .filter(|&m| m > 0)
                    .map(Rpm);
                fans.push(FanInput {
                    label: format!("{chip} {label}"),
                    max,
                    file,
                });
            }
        }
    }
    (temps, fans)
}

fn build_thermal(readings: &[(&str, Part, Celsius)], at: UnixMillis) -> Thermal {
    let hottest_of = |part: Option<Part>| {
        readings
            .iter()
            .filter(|(_, p, _)| part.is_none_or(|want| *p == want))
            .max_by(|a, b| a.2.0.total_cmp(&b.2.0))
    };
    Thermal {
        at,
        cpu: hottest_of(Some(Part::Cpu)).map(|r| r.2),
        gpu: hottest_of(Some(Part::Gpu)).map(|r| r.2),
        hottest: hottest_of(None).map(|(label, _, temp)| TempSensor {
            label: (*label).to_owned(),
            temp: *temp,
        }),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Domain {
    Package,
    Dram,
    Psys,
}

struct RaplZone {
    domain: Domain,
    range_uj: u64,
    energy: KeptFile,
    last_uj: Option<u64>,
}

fn energy_delta(prev: u64, next: u64, range: u64) -> u64 {
    if next >= prev {
        next - prev
    } else {
        range.saturating_sub(prev) + next
    }
}

fn discover_rapl(dir: &Path) -> Vec<RaplZone> {
    sorted_entries(dir)
        .into_iter()
        .filter(|path| {
            path.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("intel-rapl:"))
        })
        .filter_map(|path| {
            let name = read_trimmed(&path.join("name"))?;
            let domain = match name.as_str() {
                n if n.starts_with("package") => Domain::Package,
                "dram" => Domain::Dram,
                "psys" => Domain::Psys,
                _ => return None,
            };
            Some(RaplZone {
                domain,
                range_uj: read_trimmed(&path.join("max_energy_range_uj"))?
                    .parse()
                    .ok()?,
                energy: KeptFile::open_readable(&path.join("energy_uj"))?,
                last_uj: None,
            })
        })
        .collect()
}

pub struct SensorsCollector {
    interval: Duration,
    temps: Vec<TempInput>,
    fans: Vec<FanInput>,
    rapl: Vec<RaplZone>,
    last_rapl: Option<Instant>,
}

impl SensorsCollector {
    pub fn new(settings: &DaemonSettings) -> Self {
        Self::with_root(settings, Path::new("/"))
    }

    pub fn with_root(settings: &DaemonSettings, root: &Path) -> Self {
        let (temps, fans) = discover_hwmon(&root.join("sys/class/hwmon"));
        Self {
            interval: settings.interval,
            temps,
            fans,
            rapl: discover_rapl(&root.join("sys/class/powercap")),
            last_rapl: None,
        }
    }

    fn power(&mut self, ctx: &Ctx) -> Option<Power> {
        let since = self.last_rapl.replace(ctx.now);
        let (mut cpu, mut ram, mut system) = (None, None, None);
        for zone in &mut self.rapl {
            let Some(next) = zone.energy.read_number::<u64>() else {
                zone.last_uj = None;
                continue;
            };
            let prev = zone.last_uj.replace(next);
            let (Some(prev), Some(since)) = (prev, since) else {
                continue;
            };
            let secs = ctx.now.saturating_duration_since(since).as_secs_f64();
            if secs <= 0.0 {
                continue;
            }
            let watts = energy_delta(prev, next, zone.range_uj) as f64 / 1e6 / secs;
            let slot = match zone.domain {
                Domain::Package => &mut cpu,
                Domain::Dram => &mut ram,
                Domain::Psys => &mut system,
            };
            *slot = Some(Watts(slot.map_or(0.0, |w: Watts| w.0) + watts as f32));
        }
        (cpu.is_some() || ram.is_some() || system.is_some()).then_some(Power {
            at: ctx.wall,
            quality: PowerQuality::Measured,
            system,
            cpu,
            gpu: None,
            ane: None,
            ram,
            package: None,
        })
    }
}

impl Collector for SensorsCollector {
    fn name(&self) -> &'static str {
        "sensors"
    }

    fn cadence(&self, demand: &Demand) -> Option<Duration> {
        demand.interval(self.interval * 2, self.interval * 10)
    }

    fn set_interval(&mut self, interval: Duration) {
        self.interval = interval;
    }

    fn sample(&mut self, ctx: &Ctx, out: &mut Vec<Partial>) -> Result<(), CollectError> {
        if self.temps.is_empty() && self.fans.is_empty() && self.rapl.is_empty() {
            return Err(CollectError::Unsupported);
        }
        if !self.temps.is_empty() {
            let readings: Vec<(&str, Part, Celsius)> = self
                .temps
                .iter_mut()
                .filter_map(|t| {
                    let temp = valid_celsius(t.file.read_number()?)?;
                    Some((t.label.as_str(), t.part, temp))
                })
                .collect();
            out.push(Partial::Thermal(build_thermal(&readings, ctx.wall)));
        }
        if !self.fans.is_empty() {
            let fans = self
                .fans
                .iter_mut()
                .filter_map(|f| {
                    Some(Fan {
                        label: f.label.clone(),
                        rpm: Rpm(f.file.read_number()?),
                        max_rpm: f.max,
                    })
                })
                .collect();
            out.push(Partial::Fans(Fans { at: ctx.wall, fans }));
        }
        if let Some(power) = self.power(ctx) {
            out.push(Partial::Power(power));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thermal_picks_the_hottest_per_part_and_overall() {
        let readings = [
            ("coretemp Package id 0", Part::Cpu, Celsius(71.0)),
            ("coretemp Core 3", Part::Cpu, Celsius(68.0)),
            ("amdgpu edge", Part::Gpu, Celsius(55.0)),
            ("nvme Composite", Part::Other, Celsius(79.5)),
        ];

        let thermal = build_thermal(&readings, UnixMillis(9));

        assert_eq!(thermal.cpu, Some(Celsius(71.0)));
        assert_eq!(thermal.gpu, Some(Celsius(55.0)));
        assert_eq!(
            thermal.hottest,
            Some(TempSensor {
                label: "nvme Composite".into(),
                temp: Celsius(79.5)
            })
        );
    }

    #[test]
    fn placeholder_temperatures_are_dropped() {
        assert_eq!(valid_celsius(45_500), Some(Celsius(45.5)));
        assert_eq!(valid_celsius(0), None);
        assert_eq!(valid_celsius(-128_000), None);
        assert_eq!(valid_celsius(127_000), None);
    }

    #[test]
    fn chips_map_to_parts_by_driver_name() {
        assert_eq!(part_of("k10temp"), Part::Cpu);
        assert_eq!(part_of("cpu0_thermal"), Part::Cpu);
        assert_eq!(part_of("nouveau"), Part::Gpu);
        assert_eq!(part_of("gpu_thermal"), Part::Gpu);
        assert_eq!(part_of("nvme"), Part::Other);
    }

    #[test]
    fn energy_counter_wraps_at_its_range() {
        assert_eq!(energy_delta(100, 600, 1000), 500);
        assert_eq!(energy_delta(900, 50, 1000), 150);
    }
}

use std::time::Duration;

use super::iokit::{self, Entry};
use crate::collector::{CollectError, Collector, Ctx, Demand, Partial};
use crate::settings::DaemonSettings;
use crate::snapshot::{Battery, BatteryState};
use crate::units::{Percent, Watts};

pub struct BatteryCollector {
    interval: Duration,
}

impl BatteryCollector {
    pub fn new(settings: &DaemonSettings) -> Self {
        Self {
            interval: settings.interval,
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
        let Some(source) = internal_battery() else {
            return Err(CollectError::Unsupported);
        };
        let gauge = smart_battery();
        out.push(Partial::Battery(Some(battery(
            ctx,
            &source,
            gauge.as_ref(),
        ))));
        Ok(())
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
struct PowerSource {
    current: i64,
    max: i64,
    on_ac: bool,
    charging: bool,
    charged: bool,
    to_empty_min: Option<i64>,
    to_full_min: Option<i64>,
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Gauge {
    cycles: Option<i64>,
    millivolts: Option<i64>,
    milliamps: Option<i64>,
}

fn battery(ctx: &Ctx, source: &PowerSource, gauge: Option<&Gauge>) -> Battery {
    Battery {
        at: ctx.wall,
        charge: Percent::from_ratio(source.current.max(0) as u64, source.max.max(0) as u64),
        state: state(source),
        draw: gauge.and_then(draw),
        cycles: gauge
            .and_then(|gauge| gauge.cycles)
            .and_then(|cycles| u32::try_from(cycles).ok()),
    }
}

fn minutes_to_secs(minutes: Option<i64>) -> Option<u32> {
    minutes
        .filter(|&minutes| minutes > 0)
        .and_then(|minutes| u32::try_from(minutes * 60).ok())
}

fn state(source: &PowerSource) -> BatteryState {
    if source.charging {
        BatteryState::Charging {
            full_in_s: minutes_to_secs(source.to_full_min),
        }
    } else if !source.on_ac {
        BatteryState::Discharging {
            empty_in_s: minutes_to_secs(source.to_empty_min),
        }
    } else if source.charged || source.current >= source.max {
        BatteryState::Full
    } else {
        BatteryState::NotCharging
    }
}

fn draw(gauge: &Gauge) -> Option<Watts> {
    let milliamps = gauge.milliamps.filter(|&milliamps| milliamps < 0)?;
    let millivolts = gauge.millivolts?;
    Some(Watts(
        (millivolts as f64 * milliamps.unsigned_abs() as f64 / 1e6) as f32,
    ))
}

fn internal_battery() -> Option<PowerSource> {
    iokit::find_power_source(|source| {
        if source.text("Type").as_deref() != Some("InternalBattery") {
            return None;
        }
        Some(PowerSource {
            current: source.int("Current Capacity")?,
            max: source.int("Max Capacity")?,
            on_ac: source.text("Power Source State").as_deref() == Some("AC Power"),
            charging: source.flag("Is Charging").unwrap_or(false),
            charged: source.flag("Is Charged").unwrap_or(false),
            to_empty_min: source.int("Time to Empty"),
            to_full_min: source.int("Time to Full Charge"),
        })
    })
}

fn smart_battery() -> Option<Gauge> {
    let entry = Entry::matching_service(c"AppleSmartBattery")?;
    Some(Gauge {
        cycles: entry.int("CycleCount"),
        millivolts: entry.int("Voltage"),
        milliamps: entry
            .int("InstantAmperage")
            .or_else(|| entry.int("Amperage")),
    })
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;
    use crate::units::UnixMillis;

    fn ctx() -> Ctx<'static> {
        Ctx {
            now: Instant::now(),
            wall: UnixMillis(1_000),
            dt: None,
            agent_dirs: &[],
        }
    }

    fn source() -> PowerSource {
        PowerSource {
            current: 80,
            max: 100,
            ..PowerSource::default()
        }
    }

    #[test]
    fn on_battery_reports_time_to_empty_and_draw() {
        let gauge = Gauge {
            cycles: Some(417),
            millivolts: Some(12_000),
            milliamps: Some(-1_500),
        };
        let reading = battery(
            &ctx(),
            &PowerSource {
                to_empty_min: Some(90),
                ..source()
            },
            Some(&gauge),
        );
        assert_eq!(reading.charge, Percent::new(80.0));
        assert_eq!(
            reading.state,
            BatteryState::Discharging {
                empty_in_s: Some(5_400)
            }
        );
        assert_eq!(reading.draw, Some(Watts(18.0)));
        assert_eq!(reading.cycles, Some(417));
    }

    #[test]
    fn an_estimate_still_being_computed_is_absent() {
        let state = state(&PowerSource {
            charging: true,
            on_ac: true,
            to_full_min: Some(-1),
            ..source()
        });
        assert_eq!(state, BatteryState::Charging { full_in_s: None });
    }

    #[test]
    fn plugged_in_without_charging_is_full_or_held() {
        let plugged = PowerSource {
            on_ac: true,
            ..source()
        };
        assert_eq!(state(&plugged), BatteryState::NotCharging);
        let charged = PowerSource {
            charged: true,
            ..plugged.clone()
        };
        assert_eq!(state(&charged), BatteryState::Full);
        let at_max = PowerSource {
            current: 100,
            ..plugged
        };
        assert_eq!(state(&at_max), BatteryState::Full);
    }

    #[test]
    fn a_charging_battery_draws_nothing() {
        let gauge = Gauge {
            millivolts: Some(12_000),
            milliamps: Some(2_000),
            ..Gauge::default()
        };
        assert_eq!(draw(&gauge), None);
    }
}

use std::ffi::CStr;
use std::sync::{Arc, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use macmon::sources::{IOHIDSensors, IOReport, SMC};
use macmon::{FanMetric, Metrics, Sampler};

use crate::collector::{Demand, Partial};
use crate::scheduler::{DemandCell, Inbox, LiveSettings, Msg};
use crate::snapshot::{Fan, Fans, Gpu, GpuVendor, Power, PowerQuality, TempSensor, Thermal};
use crate::units::{Celsius, Percent, Rpm, UnixMillis, Watts};

pub fn spawn(inbox: Inbox, demand: Arc<DemandCell>, settings: Arc<LiveSettings>) -> JoinHandle<()> {
    thread::Builder::new()
        .name("macmon".into())
        .spawn(move || run(&inbox, &demand, &settings))
        .expect("the OS refused a thread for the macmon sampler")
}

fn window(demand: &Demand, interval: Duration) -> Option<Duration> {
    demand.interval(interval * 2, interval * 10)
}

fn run(inbox: &Inbox, demand: &DemandCell, settings: &LiveSettings) {
    let Ok(mut sampler) = Sampler::new() else {
        return;
    };
    let soc = sampler.get_soc_info();
    let gpu_name = (!soc.vm).then(|| format!("{} GPU", soc.chip_name));
    let mut convert = Convert::new(power_quality(), gpu_name);
    let mut sensors = DieSensors::open();

    let mut since = Instant::now();
    let mut paused = true;
    let mut primed = false;
    loop {
        let interval = settings
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .interval;
        let Some(window) = window(&demand.get(), interval) else {
            paused = true;
            thread::park();
            continue;
        };
        if paused {
            let _ = sampler.get_metrics_now();
            since = Instant::now();
            paused = false;
            primed = true;
            continue;
        }
        let due = if primed { window.min(interval) } else { window };
        let elapsed = since.elapsed();
        if elapsed < due {
            thread::park_timeout(due - elapsed);
            continue;
        }
        since = Instant::now();
        primed = false;
        let Ok(metrics) = sampler.get_metrics_now() else {
            continue;
        };
        let reading = Reading {
            at: UnixMillis::now(),
            metrics: &metrics,
            die: sensors.read(),
            fans: sensors.smc.is_some().then_some(&metrics.fans[..]),
        };
        for partial in convert.partials(reading) {
            if inbox.send(Msg::Partial(partial)).is_err() {
                return;
            }
        }
    }
}

fn power_quality() -> PowerQuality {
    let has = |group, subgroup| IOReport::new(vec![(group, subgroup)]).is_ok();
    let energy_model_works = os_major().is_some_and(|major| major < 27);
    if has("CLPC", Some("Energy Counters")) || (energy_model_works && has("Energy Model", None)) {
        PowerQuality::Measured
    } else {
        PowerQuality::Estimated
    }
}

fn os_major() -> Option<u32> {
    let mut buf = [0u8; 32];
    let mut len = buf.len();
    let ret = unsafe {
        libc::sysctlbyname(
            c"kern.osproductversion".as_ptr(),
            buf.as_mut_ptr().cast(),
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    if ret != 0 {
        return None;
    }
    let version = CStr::from_bytes_until_nul(&buf).ok()?.to_str().ok()?;
    version.split('.').next()?.parse().ok()
}

struct DieSensors {
    smc: Option<SMC>,
    keys: Vec<String>,
    hid: Option<IOHIDSensors>,
}

impl DieSensors {
    fn open() -> Self {
        let mut smc = SMC::new().ok();
        let keys = smc.as_mut().map_or_else(Vec::new, |smc| {
            let mut keys = smc.read_all_keys().unwrap_or_default();
            keys.retain(|key| is_die_key(key) && smc.read_float_val(key).is_ok());
            keys
        });
        let hid = IOHIDSensors::new().ok();
        Self { smc, keys, hid }
    }

    fn read(&mut self) -> Vec<(String, f32)> {
        match &mut self.smc {
            Some(smc) if !self.keys.is_empty() => self
                .keys
                .iter()
                .filter_map(|key| Some((key.clone(), smc.read_float_val(key).ok()?)))
                .collect(),
            _ => {
                let mut sensors = self
                    .hid
                    .as_ref()
                    .map_or_else(Vec::new, IOHIDSensors::get_metrics);
                sensors.retain(|(name, _)| is_die_sensor(name));
                sensors
            }
        }
    }
}

fn is_die_key(key: &str) -> bool {
    key.starts_with("Tp")
        || key.starts_with("Te")
        || key.starts_with("Tg")
        || (key.starts_with("Ts") && !key.ends_with('P'))
}

fn is_die_sensor(name: &str) -> bool {
    [
        "pACC MTR Temp Sensor",
        "eACC MTR Temp Sensor",
        "GPU MTR Temp Sensor",
    ]
    .iter()
    .any(|prefix| name.starts_with(prefix))
}

fn hottest(die: Vec<(String, f32)>) -> Option<TempSensor> {
    die.into_iter()
        .filter(|(_, temp)| *temp > 10.0 && *temp <= 150.0)
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(label, temp)| TempSensor {
            label,
            temp: Celsius(temp),
        })
}

struct Reading<'a> {
    at: UnixMillis,
    metrics: &'a Metrics,
    die: Vec<(String, f32)>,
    fans: Option<&'a [FanMetric]>,
}

#[derive(Default)]
struct Rail {
    seen: bool,
}

impl Rail {
    fn read(&mut self, watts: f32) -> Option<Watts> {
        if !watts.is_finite() || watts < 0.0 {
            return None;
        }
        self.seen |= watts > 0.0;
        self.seen.then_some(Watts(watts))
    }
}

struct Convert {
    quality: PowerQuality,
    gpu_name: Option<String>,
    cpu: Rail,
    gpu: Rail,
    ane: Rail,
    ram: Rail,
    package: Rail,
}

impl Convert {
    fn new(quality: PowerQuality, gpu_name: Option<String>) -> Self {
        Self {
            quality,
            gpu_name,
            cpu: Rail::default(),
            gpu: Rail::default(),
            ane: Rail::default(),
            ram: Rail::default(),
            package: Rail::default(),
        }
    }

    fn partials(&mut self, reading: Reading) -> Vec<Partial> {
        let Reading {
            at,
            metrics: m,
            die,
            fans,
        } = reading;
        let gpu_power = self.gpu.read(m.gpu_power);
        let mut out = vec![Partial::Power(Power {
            at,
            quality: self.quality,
            system: (m.sys_power > 0.0).then_some(Watts(m.sys_power)),
            cpu: self.cpu.read(m.cpu_power),
            gpu: gpu_power,
            ane: self.ane.read(m.ane_power),
            ram: self.ram.read(m.ram_power),
            package: self.package.read(m.chip_power),
        })];

        let thermal = Thermal {
            at,
            cpu: m.temp.cpu_temp_avg.map(Celsius),
            gpu: m.temp.gpu_temp_avg.map(Celsius),
            hottest: hottest(die),
        };
        if thermal.cpu.is_some() || thermal.gpu.is_some() || thermal.hottest.is_some() {
            out.push(Partial::Thermal(thermal));
        }

        if let Some(name) = &self.gpu_name {
            out.push(Partial::Gpus {
                vendor: GpuVendor::Apple,
                gpus: vec![Gpu {
                    at,
                    vendor: GpuVendor::Apple,
                    index: 0,
                    name: name.clone(),
                    usage: Percent::new(m.gpu_active_ratio * 100.0),
                    memory: None,
                    power: gpu_power,
                    temp: m.temp.gpu_temp_avg.map(Celsius),
                    freq_mhz: (m.gpu_freq_mhz > 0).then_some(m.gpu_freq_mhz),
                    fan: None,
                }],
            });
        }

        if let Some(fans) = fans {
            let fans = fans
                .iter()
                .map(|fan| Fan {
                    label: fan.name.clone(),
                    rpm: Rpm(fan.rpm),
                    max_rpm: fan.max_rpm.map(Rpm),
                })
                .collect();
            out.push(Partial::Fans(Fans { at, fans }));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use macmon::TempMetrics;

    use super::*;
    use crate::collector::Attention;

    const AT: UnixMillis = UnixMillis(1_000);

    fn convert(gpu_name: Option<&str>) -> Convert {
        Convert::new(PowerQuality::Measured, gpu_name.map(str::to_owned))
    }

    fn sample(convert: &mut Convert, metrics: &Metrics, die: &[(&str, f32)]) -> Vec<Partial> {
        convert.partials(Reading {
            at: AT,
            metrics,
            die: die.iter().map(|(k, t)| (k.to_string(), *t)).collect(),
            fans: Some(&metrics.fans),
        })
    }

    fn power(partials: &[Partial]) -> &Power {
        partials
            .iter()
            .find_map(|p| match p {
                Partial::Power(power) => Some(power),
                _ => None,
            })
            .expect("every sample has a Power partial")
    }

    fn thermal(partials: &[Partial]) -> Option<&Thermal> {
        partials.iter().find_map(|p| match p {
            Partial::Thermal(thermal) => Some(thermal),
            _ => None,
        })
    }

    #[test]
    fn a_rail_is_unavailable_until_it_first_reads_above_zero() {
        let mut convert = convert(None);
        let watts = |cpu_power, ane_power| Metrics {
            cpu_power,
            ane_power,
            ..Default::default()
        };

        let first = sample(&mut convert, &watts(0.0, 0.0), &[]);
        assert_eq!(power(&first).cpu, None);
        assert_eq!(power(&first).ane, None);

        let busy = sample(&mut convert, &watts(4.5, 0.0), &[]);
        assert_eq!(power(&busy).cpu, Some(Watts(4.5)));
        assert_eq!(power(&busy).ane, None);

        let idle = sample(&mut convert, &watts(0.0, 0.0), &[]);
        assert_eq!(power(&idle).cpu, Some(Watts(0.0)));
    }

    #[test]
    fn system_power_without_a_source_is_none() {
        let mut convert = convert(None);
        let none = sample(&mut convert, &Metrics::default(), &[]);
        assert_eq!(power(&none).system, None);

        let metrics = Metrics {
            sys_power: 12.5,
            ..Default::default()
        };
        let some = sample(&mut convert, &metrics, &[]);
        assert_eq!(power(&some).system, Some(Watts(12.5)));
        assert_eq!(power(&some).quality, PowerQuality::Measured);
    }

    #[test]
    fn hottest_is_the_single_hottest_valid_sensor() {
        let metrics = Metrics {
            temp: TempMetrics {
                cpu_temp_avg: Some(60.0),
                gpu_temp_avg: Some(50.0),
            },
            ..Default::default()
        };
        let die = [
            ("Tp00", 55.0),
            ("Tp02", 96.5),
            ("Tg0j", 61.0),
            ("Tp09", 151.0),
            ("Te04", 3.0),
        ];
        let partials = sample(&mut convert(None), &metrics, &die);
        let thermal = thermal(&partials).expect("a thermal section");

        assert_eq!(thermal.cpu, Some(Celsius(60.0)));
        assert_eq!(thermal.gpu, Some(Celsius(50.0)));
        assert_eq!(
            thermal.hottest,
            Some(TempSensor {
                label: "Tp02".into(),
                temp: Celsius(96.5),
            })
        );
    }

    #[test]
    fn no_temperature_source_sends_no_thermal_section() {
        let partials = sample(&mut convert(None), &Metrics::default(), &[("Tp00", 5.0)]);
        assert_eq!(thermal(&partials), None);
    }

    #[test]
    fn the_apple_gpu_reports_active_residency_and_shares_memory() {
        let metrics = Metrics {
            gpu_active_ratio: 0.25,
            gpu_power: 1.5,
            gpu_freq_mhz: 1296,
            temp: TempMetrics {
                cpu_temp_avg: None,
                gpu_temp_avg: Some(48.0),
            },
            ..Default::default()
        };
        let partials = sample(&mut convert(Some("Apple M3 GPU")), &metrics, &[]);
        let gpus = partials
            .iter()
            .find_map(|p| match p {
                Partial::Gpus {
                    vendor: GpuVendor::Apple,
                    gpus,
                } => Some(gpus),
                _ => None,
            })
            .expect("an Apple GPU partial");

        assert_eq!(
            gpus,
            &vec![Gpu {
                at: AT,
                vendor: GpuVendor::Apple,
                index: 0,
                name: "Apple M3 GPU".into(),
                usage: Percent::new(25.0),
                memory: None,
                power: Some(Watts(1.5)),
                temp: Some(Celsius(48.0)),
                freq_mhz: Some(1296),
                fan: None,
            }]
        );
    }

    #[test]
    fn a_virtual_machine_has_no_apple_gpu() {
        let partials = sample(&mut convert(None), &Metrics::default(), &[]);
        assert!(!partials.iter().any(|p| matches!(p, Partial::Gpus { .. })));
    }

    #[test]
    fn fans_are_empty_when_fanless_and_absent_without_smc() {
        let fanless = sample(&mut convert(None), &Metrics::default(), &[]);
        assert!(fanless.contains(&Partial::Fans(Fans {
            at: AT,
            fans: vec![],
        })));

        let metrics = Metrics {
            fans: vec![FanMetric {
                name: "fan0".into(),
                rpm: 2_400,
                max_rpm: Some(6_000),
            }],
            ..Default::default()
        };
        let with_fan = sample(&mut convert(None), &metrics, &[]);
        assert!(with_fan.contains(&Partial::Fans(Fans {
            at: AT,
            fans: vec![Fan {
                label: "fan0".into(),
                rpm: Rpm(2_400),
                max_rpm: Some(Rpm(6_000)),
            }],
        })));

        let without_smc = convert(None).partials(Reading {
            at: AT,
            metrics: &metrics,
            die: vec![],
            fans: None,
        });
        assert!(!without_smc.iter().any(|p| matches!(p, Partial::Fans(_))));
    }

    #[test]
    fn the_window_follows_attention() {
        let second = Duration::from_secs(1);
        let with = |attention| Demand {
            attention,
            ..Demand::default()
        };

        assert_eq!(window(&with(Attention::None), second), None);
        assert_eq!(window(&with(Attention::Polled), second), Some(second * 10));
        assert_eq!(
            window(&with(Attention::Unfocused), second),
            Some(second * 10)
        );
        assert_eq!(window(&with(Attention::Focused), second), Some(second * 2));
    }

    #[test]
    fn die_keys_are_cpu_and_gpu_sensors() {
        for key in ["Tp0A", "Te04", "Tg0j", "Ts0S"] {
            assert!(is_die_key(key), "{key}");
        }
        for key in ["Ts0P", "TB0T", "TW0P", "PSTR"] {
            assert!(!is_die_key(key), "{key}");
        }
    }
}

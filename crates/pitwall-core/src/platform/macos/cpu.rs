use std::time::Duration;

use libc::{c_int, mach_msg_type_number_t, mach_port_t, natural_t, processor_info_array_t};

use super::iokit::Entry;
use crate::collector::{CollectError, Collector, Ctx, Demand, Partial};
use crate::settings::DaemonSettings;
use crate::snapshot::{CoreClass, CoreClassUsage, Cpu};
use crate::units::Percent;

unsafe extern "C" {
    fn mach_host_self() -> mach_port_t;
    static mach_task_self_: mach_port_t;
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Ticks {
    user: u32,
    system: u32,
    idle: u32,
    nice: u32,
}

pub struct CpuCollector {
    interval: Duration,
    host: mach_port_t,
    layout: Vec<CoreClass>,
    previous: Option<Vec<Ticks>>,
}

impl CpuCollector {
    pub fn new(settings: &DaemonSettings) -> Self {
        Self {
            interval: settings.interval,
            host: unsafe { mach_host_self() },
            layout: Vec::new(),
            previous: None,
        }
    }

    fn ticks(&self) -> Result<Vec<Ticks>, CollectError> {
        let mut cpus: natural_t = 0;
        let mut info: processor_info_array_t = std::ptr::null_mut();
        let mut count: mach_msg_type_number_t = 0;
        let status = unsafe {
            libc::host_processor_info(
                self.host,
                libc::PROCESSOR_CPU_LOAD_INFO,
                &mut cpus,
                &mut info,
                &mut count,
            )
        };
        if status != libc::KERN_SUCCESS || info.is_null() {
            return Err(CollectError::Transient(format!(
                "host_processor_info failed: {status}"
            )));
        }
        let states = libc::CPU_STATE_MAX as usize;
        let len = (count as usize).min(cpus as usize * states);
        let raw = unsafe { std::slice::from_raw_parts(info, len) };
        let ticks = raw
            .chunks_exact(states)
            .map(|core| {
                let tick = |state: c_int| core[state as usize] as u32;
                Ticks {
                    user: tick(libc::CPU_STATE_USER),
                    system: tick(libc::CPU_STATE_SYSTEM),
                    idle: tick(libc::CPU_STATE_IDLE),
                    nice: tick(libc::CPU_STATE_NICE),
                }
            })
            .collect();
        unsafe {
            libc::vm_deallocate(
                mach_task_self_,
                info as libc::vm_address_t,
                count as usize * size_of::<libc::integer_t>(),
            );
        }
        Ok(ticks)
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
        let now = self.ticks()?;
        if self.layout.len() != now.len() {
            self.layout = core_layout(now.len());
            self.previous = None;
        }
        let Some(previous) = self.previous.replace(now.clone()) else {
            return Ok(());
        };
        let (usage, classes, cores) = usage(&previous, &now, &self.layout);
        out.push(Partial::Cpu(Cpu {
            at: ctx.wall,
            usage,
            classes,
            cores,
            load_avg: load_avg(),
            stall: None,
        }));
        Ok(())
    }
}

fn load_avg() -> [f32; 3] {
    let mut loads = [0f64; 3];
    let filled = unsafe { libc::getloadavg(loads.as_mut_ptr(), 3) };
    if filled != 3 {
        return [0.0; 3];
    }
    loads.map(|load| load as f32)
}

fn core_layout(cores: usize) -> Vec<CoreClass> {
    let nodes = Entry::device_tree_children(c"IODeviceTree:/cpus");
    classify(
        cores,
        nodes.iter().map(|node| {
            (
                node.int("logical-cpu-id"),
                node.bytes("cluster-type")
                    .and_then(|kind| kind.first().copied()),
            )
        }),
    )
}

fn classify(
    cores: usize,
    nodes: impl Iterator<Item = (Option<i64>, Option<u8>)>,
) -> Vec<CoreClass> {
    let mut layout = vec![None; cores];
    for (id, kind) in nodes {
        let (Some(id), Some(kind)) = (id, kind) else {
            continue;
        };
        if let Some(slot) = usize::try_from(id).ok().and_then(|id| layout.get_mut(id)) {
            *slot = Some(match kind {
                b'P' => CoreClass::Performance,
                b'E' => CoreClass::Efficiency,
                _ => CoreClass::Unknown,
            });
        }
    }
    layout
        .iter()
        .copied()
        .collect::<Option<Vec<_>>>()
        .unwrap_or_else(|| vec![CoreClass::Uniform; cores])
}

fn busy_total(previous: &Ticks, now: &Ticks) -> (u64, u64) {
    let delta = |state: fn(&Ticks) -> u32| u64::from(state(now).wrapping_sub(state(previous)));
    let busy = delta(|t| t.user) + delta(|t| t.system) + delta(|t| t.nice);
    (busy, busy + delta(|t| t.idle))
}

fn usage(
    previous: &[Ticks],
    now: &[Ticks],
    layout: &[CoreClass],
) -> (Percent, Vec<CoreClassUsage>, Vec<Percent>) {
    let deltas: Vec<(u64, u64)> = previous
        .iter()
        .zip(now)
        .map(|(previous, now)| busy_total(previous, now))
        .collect();
    let share = |ids: &mut dyn Iterator<Item = usize>| {
        let (busy, total) = ids.fold((0, 0), |(busy, total), id| {
            (busy + deltas[id].0, total + deltas[id].1)
        });
        Percent::from_ratio(busy, total)
    };
    let classes = [
        CoreClass::Performance,
        CoreClass::Efficiency,
        CoreClass::Unknown,
        CoreClass::Uniform,
    ]
    .into_iter()
    .filter_map(|class| {
        let ids: Vec<usize> = (0..deltas.len())
            .filter(|&id| layout.get(id) == Some(&class))
            .collect();
        (!ids.is_empty()).then(|| CoreClassUsage {
            class,
            usage: share(&mut ids.iter().copied()),
            core_ids: ids.iter().map(|&id| id as u16).collect(),
        })
    })
    .collect();
    let cores = deltas
        .iter()
        .map(|&(busy, total)| Percent::from_ratio(busy, total))
        .collect();
    (share(&mut (0..deltas.len())), classes, cores)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ticks([user, system, idle, nice]: [u32; 4]) -> Ticks {
        Ticks {
            user,
            system,
            idle,
            nice,
        }
    }

    #[test]
    fn classes_follow_each_cores_cluster_not_the_perflevel_order() {
        let nodes =
            [(3, b'P'), (0, b'E'), (2, b'P'), (1, b'E')].map(|(id, kind)| (Some(id), Some(kind)));
        assert_eq!(
            classify(4, nodes.into_iter()),
            vec![
                CoreClass::Efficiency,
                CoreClass::Efficiency,
                CoreClass::Performance,
                CoreClass::Performance,
            ],
        );
    }

    #[test]
    fn a_core_without_a_cluster_type_makes_every_core_uniform() {
        let nodes = [(Some(0), Some(b'E')), (Some(1), None)];
        assert_eq!(classify(2, nodes.into_iter()), vec![CoreClass::Uniform; 2]);
    }

    #[test]
    fn usage_is_split_by_class_and_weighted_by_ticks() {
        let layout = [
            CoreClass::Efficiency,
            CoreClass::Performance,
            CoreClass::Performance,
        ];
        let previous = [Ticks::default(); 3];
        let now = [[10, 0, 90, 0], [50, 25, 0, 25], [0, 0, 100, 0]].map(ticks);
        let (all, classes, cores) = usage(&previous, &now, &layout);
        assert_eq!(cores, [10.0, 100.0, 0.0].map(Percent::new));
        assert_eq!(all, Percent::from_ratio(110, 300));
        assert_eq!(
            classes,
            vec![
                CoreClassUsage {
                    class: CoreClass::Performance,
                    core_ids: vec![1, 2],
                    usage: Percent::new(50.0),
                },
                CoreClassUsage {
                    class: CoreClass::Efficiency,
                    core_ids: vec![0],
                    usage: Percent::new(10.0),
                },
            ],
        );
    }

    #[test]
    fn wrapped_counters_still_give_the_interval() {
        let previous = [ticks([u32::MAX - 9, 0, u32::MAX, 0])];
        let now = [ticks([10, 0, 19, 0])];
        let (all, _, _) = usage(&previous, &now, &[CoreClass::Uniform]);
        assert_eq!(all, Percent::new(50.0));
    }
}

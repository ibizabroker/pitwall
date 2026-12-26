mod invocation;
#[cfg(target_os = "linux")]
pub mod linux;
#[cfg(target_os = "macos")]
pub mod macos;

#[cfg(target_os = "linux")]
use linux as os;
#[cfg(target_os = "macos")]
use macos as os;

use crate::collector::Collector;
use crate::settings::DaemonSettings;

pub fn collectors(settings: &DaemonSettings) -> Vec<Box<dyn Collector>> {
    os::collectors(settings)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::collector::{Attention, Demand};

    #[test]
    fn a_changed_interval_gives_every_source_the_cadence_it_would_start_with() {
        let settings = DaemonSettings {
            interval: Duration::from_secs(7),
            ..DaemonSettings::default()
        };
        let mut running = collectors(&DaemonSettings::default());
        for (running, fresh) in running.iter_mut().zip(collectors(&settings)) {
            running.set_interval(settings.interval);
            for attention in [Attention::Polled, Attention::Focused] {
                let demand = Demand {
                    attention,
                    ..Demand::default()
                };
                let name = running.name();
                assert_eq!(running.cadence(&demand), fresh.cadence(&demand), "{name}");
            }
        }
    }
}

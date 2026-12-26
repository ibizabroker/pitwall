#[cfg(target_os = "linux")]
pub mod linux;
#[cfg(target_os = "macos")]
pub mod macos;

mod invocation;

use std::sync::Arc;
use std::thread::JoinHandle;

#[cfg(target_os = "linux")]
use linux as os;
#[cfg(target_os = "macos")]
use macos as os;

use crate::collector::{AllowedEnv, Collector};
use crate::harness::claude::SavedReads;
use crate::scheduler::{DemandCell, Inbox, LiveSettings};
use crate::settings::DaemonSettings;

pub fn collectors(settings: &DaemonSettings, reads: SavedReads) -> Vec<Box<dyn Collector>> {
    let mut all = os::collectors(settings);
    all.extend(crate::harness::collectors(settings, reads));
    all
}

pub fn process_env(pid: u32) -> Option<AllowedEnv> {
    os::procs::environment(pid)
}

pub fn spawn_blocking(
    inbox: Inbox,
    demand: Arc<DemandCell>,
    settings: Arc<LiveSettings>,
) -> Vec<JoinHandle<()>> {
    os::spawn_blocking(inbox, demand, settings)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::collector::{Attention, Demand};

    #[test]
    fn the_environment_of_a_running_process_is_read_from_the_system() {
        let own = std::env::vars_os().filter_map(|(name, value)| {
            Some((name.into_string().ok()?, value.into_string().ok()?))
        });
        let own = AllowedEnv::from_vars(own);
        assert_eq!(process_env(std::process::id()), Some(own));
        assert_eq!(process_env(u32::MAX), None);
    }

    #[test]
    fn a_changed_interval_gives_every_source_the_cadence_it_would_start_with() {
        let settings = DaemonSettings {
            interval: Duration::from_secs(7),
            ..DaemonSettings::default()
        };
        let mut running = collectors(&DaemonSettings::default(), SavedReads::default());
        for (running, fresh) in running
            .iter_mut()
            .zip(collectors(&settings, SavedReads::default()))
        {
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

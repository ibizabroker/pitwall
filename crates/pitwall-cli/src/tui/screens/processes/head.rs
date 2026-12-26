use pitwall_core::snapshot::{Os, ProcScope};
use pitwall_core::units::Cores;

use super::State;
use super::rows::{self, By, Entry};
use crate::tui::screens::{World, words};

pub fn here(world: &World) -> &'static str {
    match world.snapshot.host.os {
        Os::Macos => "this Mac",
        _ => "this computer",
    }
}

pub struct Headline {
    pub title: String,
    pub notes: Vec<String>,
}

impl Headline {
    pub fn of(state: &State, groups: &[Entry], world: &World) -> Self {
        if world.snapshot.processes.scope != ProcScope::All {
            return Self {
                title: format!("Looking at {}", here(world)),
                notes: vec!["The full list arrives in a moment.".into()],
            };
        }
        match state.sort(world).by {
            By::Memory => Self::memory(groups, world),
            _ => Self::processor(groups, world),
        }
    }

    fn processor(groups: &[Entry], world: &World) -> Self {
        let (mut title, mut notes) = ("Nothing is running".to_string(), Vec::new());
        if let Some(top) = rows::most(groups, By::Processor, 1).first() {
            title = format!("{} is using the most", top.name());
            let percent = world.processor(top.cpu);
            notes = vec![
                format!("{percent} of the processor{}.", in_cores(top.cpu)),
                "100% would be the whole computer.".into(),
            ];
        }
        Self { title, notes }
    }

    fn memory(groups: &[Entry], world: &World) -> Self {
        let (mut title, mut notes) = ("Nothing is running".to_string(), Vec::new());
        if let Some(top) = rows::most(groups, By::Memory, 1).first() {
            title = format!("{} is using the most memory", top.name());
            let used = words::memory(top.mem);
            notes.push(match &world.snapshot.system.memory {
                Some(memory) => {
                    let total = words::memory(memory.total);
                    format!("{used} of the {total} in {}.", here(world))
                }
                None => format!("{used} right now."),
            });
        }
        Self { title, notes }
    }
}

fn in_cores(used: Cores) -> String {
    match used.0.round() {
        cores if cores < 2.0 => String::new(),
        cores => format!(", about {cores:.0} cores"),
    }
}

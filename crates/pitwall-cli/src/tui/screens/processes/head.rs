use pitwall_core::snapshot::{Os, ProcScope};
use pitwall_core::units::Cores;

use super::rows::Entry;
use crate::tui::screens::World;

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
    pub fn of(groups: &[Entry], world: &World) -> Self {
        if world.snapshot.processes.scope != ProcScope::All {
            return Self {
                title: format!("Looking at {}", here(world)),
                notes: vec!["The full list arrives in a moment.".into()],
            };
        }
        let (mut title, mut notes) = ("Nothing is running".to_string(), Vec::new());
        if let Some(top) = groups.first() {
            title = format!("{} is using the most", top.name());
            let percent = world.processor(top.cpu);
            notes = vec![
                format!("{percent} of the processor{}.", in_cores(top.cpu)),
                "100% would be the whole computer.".into(),
            ];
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

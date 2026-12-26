use pitwall_core::snapshot::{Memory, PressureLevel};
use pitwall_core::units::Percent;

use super::super::World;
use super::noun;
use crate::tui::ui::Tone;

pub struct Verdict {
    pub title: String,
    pub tone: Tone,
    pub notes: [String; 2],
    pub trouble: bool,
}

pub fn memory_level(memory: &Memory) -> PressureLevel {
    let taken = Percent::from_ratio(memory.used.0, memory.total.0).get();
    memory.pressure.level().unwrap_or(match taken {
        97.0.. => PressureLevel::Critical,
        90.0.. => PressureLevel::Warning,
        _ => PressureLevel::Normal,
    })
}

pub fn verdict(world: &World) -> Verdict {
    let snapshot = world.snapshot;
    let (host, system) = (&snapshot.host, &snapshot.system);
    let level = system.memory.as_ref().map(memory_level);
    let short = match level {
        Some(PressureLevel::Critical) => Some((
            "Memory is almost full",
            "Close something you don't need. Until then, apps can be slow.",
            Tone::Red,
        )),
        Some(PressureLevel::Warning) => Some((
            "Memory is getting tight",
            "Everything still works. Freeing some will help keep it quick.",
            Tone::Flag,
        )),
        Some(PressureLevel::Normal) | None => None,
    };
    if let Some((title, advice, tone)) = short {
        return Verdict {
            title: title.into(),
            tone,
            notes: [advice.into(), host.cpu_model.clone()],
            trouble: true,
        };
    }
    if level.is_none() {
        return Verdict {
            title: format!("This {} has no readings yet", noun(host)),
            tone: Tone::Ink,
            notes: [String::new(), host.cpu_model.clone()],
            trouble: false,
        };
    }
    Verdict {
        title: format!("Your {} is running well", noun(host)),
        tone: Tone::Mint,
        notes: ["Memory is fine.".into(), host.cpu_model.clone()],
        trouble: false,
    }
}

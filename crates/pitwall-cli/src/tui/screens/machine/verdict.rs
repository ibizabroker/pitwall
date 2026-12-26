use pitwall_core::snapshot::{Memory, PressureLevel};
use pitwall_core::units::Percent;

use super::super::World;
use super::{HOT_CELSIUS, noun};
use crate::tui::history::Series;
use crate::tui::ui::Tone;

const STEADY_MS: u64 = 10_000;
const FLAT_OUT: f32 = 90.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Subject {
    Memory,
    Processor,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Trouble {
    MemoryFull,
    MemoryTight,
    Hot { busy: Option<f32> },
    FlatOut,
}

pub struct Verdict {
    pub title: String,
    pub tone: Tone,
    pub notes: [String; 2],
    pub trouble: Option<Subject>,
}

fn steady(series: &Series, now: Option<f32>) -> Option<f32> {
    series.mean_of_last(STEADY_MS).or(now)
}

pub fn processor_is_hot(world: &World) -> bool {
    let thermal = world.snapshot.system.thermal.as_ref();
    let now = thermal.and_then(|thermal| thermal.cpu).map(|heat| heat.0);
    let heat = now.and_then(|now| steady(&world.history.heat, Some(now)));
    heat.is_some_and(|heat| heat.round() >= HOT_CELSIUS)
}

pub fn memory_level(memory: &Memory) -> PressureLevel {
    let taken = Percent::from_ratio(memory.used.0, memory.total.0).get();
    memory.pressure.level().unwrap_or(match taken {
        97.0.. => PressureLevel::Critical,
        90.0.. => PressureLevel::Warning,
        _ => PressureLevel::Normal,
    })
}

fn troubles(world: &World) -> Vec<Trouble> {
    let system = &world.snapshot.system;
    let busy = system.cpu.as_ref().map(|cpu| cpu.usage.get());
    let mut found = Vec::new();
    match system.memory.as_ref().map(memory_level) {
        Some(PressureLevel::Critical) => found.push(Trouble::MemoryFull),
        Some(PressureLevel::Warning) => found.push(Trouble::MemoryTight),
        Some(PressureLevel::Normal) | None => {}
    }
    if processor_is_hot(world) {
        found.push(Trouble::Hot { busy });
    }
    if steady(&world.history.cpu, busy).is_some_and(|busy| busy >= FLAT_OUT) {
        found.push(Trouble::FlatOut);
    }
    found
}

impl Trouble {
    fn subject(self) -> Subject {
        match self {
            Self::MemoryFull | Self::MemoryTight => Subject::Memory,
            Self::Hot { .. } | Self::FlatOut => Subject::Processor,
        }
    }

    fn headline(self) -> (&'static str, Tone) {
        match self {
            Self::MemoryFull => ("Memory is almost full", Tone::Red),
            Self::MemoryTight => ("Memory is getting tight", Tone::Flag),
            Self::Hot { .. } => ("The processor is hot", Tone::Red),
            Self::FlatOut => ("The processor is flat out", Tone::Flag),
        }
    }

    fn advice(self) -> &'static str {
        match self {
            Self::MemoryFull => "Close something you don't need. Until then, apps can be slow.",
            Self::MemoryTight => "Everything still works. Freeing some will help keep it quick.",
            Self::Hot { .. } => "It slows down by itself if it gets too hot.",
            Self::FlatOut => "Other apps can feel slow until it has less to do.",
        }
    }

    fn aside(self) -> String {
        match self {
            Self::MemoryFull => "Memory is almost full too.".into(),
            Self::MemoryTight => "Memory is getting tight too.".into(),
            Self::Hot { busy: Some(busy) } if busy < 60.0 => {
                format!("The processor is hot, but only {busy:.0}% busy.")
            }
            Self::Hot { .. } => "The processor is hot too.".into(),
            Self::FlatOut => "The processor is flat out too.".into(),
        }
    }
}

fn asides(found: &[Trouble]) -> Option<String> {
    let first = found.first()?.subject();
    let mut others: Vec<&Trouble> = found.iter().filter(|t| t.subject() != first).collect();
    others.dedup_by_key(|trouble| trouble.subject());
    let said: Vec<String> = others.into_iter().map(|trouble| trouble.aside()).collect();
    (!said.is_empty()).then(|| said.join(" "))
}

pub fn verdict(world: &World) -> Verdict {
    let snapshot = world.snapshot;
    let (host, system) = (&snapshot.host, &snapshot.system);
    let found = troubles(world);
    if let Some(first) = found.first() {
        let (title, tone) = first.headline();
        let second = asides(&found).unwrap_or_else(|| host.cpu_model.clone());
        return Verdict {
            title: title.into(),
            tone,
            notes: [first.advice().into(), second],
            trouble: Some(first.subject()),
        };
    }
    let heat = system.thermal.as_ref().and_then(|thermal| thermal.cpu);
    let known = [
        system.memory.is_some().then_some("Memory"),
        heat.map(|_| "heat"),
        system.cpu.is_some().then_some("the processor"),
    ];
    let known: Vec<&str> = known.into_iter().flatten().collect();
    let note = match known[..] {
        [] => {
            return Verdict {
                title: format!("This {} has no readings yet", noun(host)),
                tone: Tone::Ink,
                notes: [String::new(), host.cpu_model.clone()],
                trouble: None,
            };
        }
        [only] => format!("{} is fine.", capital(only)),
        [a, b] => format!("{} and {b} are fine.", capital(a)),
        [..] => "Memory, heat and the processor are all fine.".into(),
    };
    Verdict {
        title: format!("Your {} is running well", noun(host)),
        tone: Tone::Mint,
        notes: [note, host.cpu_model.clone()],
        trouble: None,
    }
}

fn capital(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(chars).collect()
    })
}

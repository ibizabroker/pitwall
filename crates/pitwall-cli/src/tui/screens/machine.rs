mod memory;
mod panel;
mod processor;
#[cfg(test)]
mod tests;
mod trend;
mod users;
mod verdict;

use std::cell::RefCell;

use pitwall_core::snapshot::{Cpu, Host, Memory, Os, ProcScope, System};
use ratatui::layout::Rect;
use ratatui::style::Color;

use super::{Demand, World};
use crate::tui::actions::Action;
use crate::tui::ui::{Surface, Tone, Ui, layout, text};
use panel::{Need, Panels};
use verdict::{Subject, Verdict, verdict};

const HOT_CELSIUS: f32 = 85.0;

#[derive(Default)]
pub struct State {
    names: RefCell<users::Names>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Msg {
    Shown,
}

pub fn demand(_state: &State) -> Demand {
    Demand {
        processes: ProcScope::All,
        usage: false,
    }
}

fn noun(host: &Host) -> &'static str {
    match host.os {
        Os::Macos => "Mac",
        Os::Linux | Os::Unknown => "computer",
    }
}

fn mix(over: Color, under: Color, strength: f32) -> Option<Color> {
    let (Color::Rgb(r, g, b), Color::Rgb(ur, ug, ub)) = (over, under) else {
        return None;
    };
    let mix = |a: u8, b: u8| (f32::from(b) + (f32::from(a) - f32::from(b)) * strength) as u8;
    Some(Color::Rgb(mix(r, ur), mix(g, ug), mix(b, ub)))
}

fn sentences(text: &str, room: u16) -> &str {
    let ends = text.match_indices(". ").map(|(at, _)| at + 1);
    let ends = ends
        .chain([text.len()])
        .filter(|end| text::width(&text[..*end]) <= room);
    &text[..ends.last().unwrap_or(text.len())]
}

fn headline(ui: &mut Ui, area: Rect, world: &World) -> (Rect, Verdict) {
    let verdict = verdict(world);
    let beside = area
        .width
        .saturating_sub(2 * text::width(&verdict.title) + 4);
    let room = if beside >= 36 { beside } else { area.width };
    let notes = verdict.notes.each_ref().map(|note| sentences(note, room));
    let notes: Vec<&str> = notes.into_iter().filter(|note| !note.is_empty()).collect();
    let rest = ui.headline(area, &verdict.title, verdict.tone, &notes);
    (rest, verdict)
}

fn stack(area: Rect, needs: &[Need]) -> Vec<Rect> {
    let gaps = u16::try_from(needs.len()).unwrap_or(1).saturating_sub(1);
    let least: u16 = needs.iter().map(|need| need.least).sum();
    let mut spare = area.height.saturating_sub(least + gaps);
    let mut rows: Vec<u16> = needs.iter().map(|need| need.least).collect();
    while spare > 0 && rows.iter().zip(needs).any(|(rows, need)| *rows < need.most) {
        for (rows, need) in rows.iter_mut().zip(needs) {
            if *rows < need.most && spare > 0 {
                (*rows, spare) = (*rows + 1, spare - 1);
            }
        }
    }
    let mut rest = area;
    rows.into_iter()
        .map(|rows| {
            let (panel, below) = layout::top(rest, rows);
            rest = layout::top(below, 1).1;
            panel
        })
        .collect()
}

enum Panel<'a> {
    Memory(&'a Memory),
    Processor(&'a Cpu),
}

impl Panel<'_> {
    fn subject(&self) -> Subject {
        match self {
            Self::Memory(_) => Subject::Memory,
            Self::Processor(_) => Subject::Processor,
        }
    }
}

impl Subject {
    fn panel(self, system: &System) -> Option<Panel<'_>> {
        match self {
            Self::Memory => system.memory.as_ref().map(Panel::Memory),
            Self::Processor => system.cpu.as_ref().map(Panel::Processor),
        }
    }
}

pub fn draw(ui: &mut Ui, area: Rect, state: &State, world: &World) {
    let system = &world.snapshot.system;
    let (body, Verdict { trouble, tone, .. }) = headline(ui, area, world);
    let leftovers = users::leftovers(world);
    let users = users::users(world, leftovers.as_ref(), &mut state.names.borrow_mut());
    let panels = Panels {
        world,
        users: &users,
        leftovers: leftovers.as_ref(),
    };
    let mut subjects = vec![Subject::Memory, Subject::Processor];
    if let Some(trouble) = trouble {
        subjects.retain(|subject| *subject != trouble);
        subjects.insert(0, trouble);
    }
    let shown: Vec<Panel> = subjects.iter().filter_map(|s| s.panel(system)).collect();
    let need = |(index, panel): (usize, &Panel)| match panel {
        Panel::Memory(memory) => panels.memory_need(memory, body.width, index == 0),
        Panel::Processor(cpu) => panels.processor_need(cpu, body.width, index == 0),
    };
    let needs: Vec<Need> = shown.iter().enumerate().map(need).collect();
    let gaps = u16::try_from(needs.len()).unwrap_or(1).saturating_sub(1);
    let least = needs.iter().map(|need| need.least).sum::<u16>() + gaps;
    let body = ui.at_least(body, least);
    let placed = stack(body, &needs);
    for (panel, at) in shown.iter().zip(&placed) {
        let surface = match trouble == Some(panel.subject()) {
            true if tone == Tone::Red => Surface::Alarm,
            true => Surface::Flagged,
            false => Surface::Card,
        };
        match panel {
            Panel::Memory(memory) => panels.memory(ui, *at, memory, surface),
            Panel::Processor(cpu) => panels.processor(ui, *at, cpu, surface),
        }
    }
}

pub fn update(_state: &mut State, msg: Msg, _world: &World) -> Option<Action> {
    match msg {
        Msg::Shown => None,
    }
}

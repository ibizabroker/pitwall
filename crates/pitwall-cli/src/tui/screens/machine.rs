mod memory;
mod panel;
#[cfg(test)]
mod tests;
mod trend;
mod users;
mod verdict;

use std::cell::RefCell;

use pitwall_core::snapshot::{Host, Os, ProcScope};
use ratatui::layout::Rect;
use ratatui::style::Color;

use super::{Demand, World};
use crate::tui::actions::Action;
use crate::tui::ui::{Surface, Tone, Ui, layout, text};
use panel::Panels;
use verdict::{Verdict, verdict};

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

pub fn draw(ui: &mut Ui, area: Rect, state: &State, world: &World) {
    let (body, Verdict { trouble, tone, .. }) = headline(ui, area, world);
    let Some(memory) = &world.snapshot.system.memory else {
        return;
    };
    let users = users::users(world, &mut state.names.borrow_mut());
    let panels = Panels {
        world,
        users: &users,
    };
    let need = panels.memory_need(memory, body.width);
    let body = ui.at_least(body, need.least);
    let surface = match trouble {
        true if tone == Tone::Red => Surface::Alarm,
        true => Surface::Flagged,
        false => Surface::Card,
    };
    let rows = body.height.min(need.most);
    panels.memory(ui, layout::top(body, rows).0, memory, surface);
}

pub fn update(_state: &mut State, msg: Msg, _world: &World) -> Option<Action> {
    match msg {
        Msg::Shown => None,
    }
}

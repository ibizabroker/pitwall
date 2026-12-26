mod big;
mod model;

use pitwall_cli::clock::Clock;
use ratatui::layout::Rect;

use super::{Demand, World};
use crate::tui::screens::words;
use crate::tui::ui::{Surface, Tone, Ui, layout};

#[derive(Default)]
pub struct State {
    clock: Clock,
}

pub fn demand(_state: &State) -> Demand {
    Demand {
        usage: true,
        ..Demand::SESSIONS
    }
}

pub fn draw(ui: &mut Ui, area: Rect, state: &State, world: &World) {
    let limits = model::limits(world.snapshot);
    let clock = state.clock;
    let trouble = model::soonest_trouble(&limits);
    let (title, notes) = model::headline(&limits, trouble, clock, world);
    let tone = match trouble {
        Some(limit) => limit.tone(),
        None if limits.iter().any(|limit| limit.reading().is_some()) => Tone::Mint,
        None => Tone::Ink,
    };
    let notes: Vec<&str> = notes.iter().map(String::as_str).collect();
    let body = ui.headline(area, &title, tone, &notes);
    let Some(shown) = trouble.or(model::fullest(&limits)) else {
        nothing_yet(ui, body);
        return;
    };
    let (head, rows) = (body.y - area.y, big::rows(shown, body.width, clock, world));
    let body = layout::top(ui.at_least(area, head + rows), head).1;
    big::draw(ui, layout::top(body, rows).0, shown, clock, world);
}

fn nothing_yet(ui: &mut Ui, area: Rect) {
    let how =
        "Limits come from Claude Code and Codex. Use one of them once and its limits show up here.";
    let width = area.width.min(76);
    let at = Rect {
        width,
        ..layout::top(area, 3 + words::rows(how, width - 4)).0
    };
    let inner = ui.card(at, Surface::Card);
    ui.text(
        layout::row(inner, 0),
        "Where do limits come from?",
        Tone::Ink.bold(),
    );
    ui.paragraph(layout::top(inner, 1).1, how, Tone::Ink);
}

#[cfg(test)]
mod tests;

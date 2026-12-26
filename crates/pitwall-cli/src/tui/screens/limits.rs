mod big;
mod cards;
mod model;

use pitwall_cli::clock::Clock;
use ratatui::layout::Rect;

use super::{Demand, World};
use crate::tui::actions::Action;
use crate::tui::ui::{Cols, Tone, Ui, layout};
use cards::Side;
use model::Key;

const GAP: u16 = 1;

#[derive(Default)]
pub struct State {
    picked: Option<Key>,
    clock: Clock,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Msg {
    Shown,
    Show(Key),
}

pub fn demand(_state: &State) -> Demand {
    Demand {
        usage: true,
        ..Demand::SESSIONS
    }
}

pub fn update(state: &mut State, msg: Msg, _world: &World) -> Option<Action> {
    state.picked = match msg {
        Msg::Shown => None,
        Msg::Show(key) => Some(key),
    };
    None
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
    let picked = state.picked.as_ref();
    let shown = limits.iter().find(|limit| Some(&limit.key) == picked);
    let Some(shown) = shown.or(trouble).or(model::fullest(&limits)) else {
        cards::nothing_yet(ui, body, world);
        return;
    };
    let others = limits.iter().filter(|limit| limit.key != shown.key);
    let side = Side::new(others.collect(), world, clock);

    let head = body.y - area.y;
    let most = ui.buf.area.height.saturating_sub(body.y);
    if ui.size.cols >= Cols::Wide {
        let (count, each) = match ui.size.cols {
            Cols::Large if side.len() > 4 => (2, 40),
            Cols::Large => (1, 56),
            _ => (1, 40),
        };
        let side_width = each * count + 2 * (count - 1);
        let main_width = body.width - side_width - 2;
        let plan = side.plan(side_width, count, most);
        let big = big::rows(shown, main_width, clock, world);
        let rows = plan.rows.max(big);
        let area = ui.at_least(area, head + rows);
        let body = layout::top(area, head).1;
        let (main, rest) = layout::left(body, main_width);
        big::draw(ui, layout::top(main, big).0, shown, clock, world);
        side.draw(ui, layout::left(rest, 2).1, &plan);
        return;
    }
    let big = big::rows(shown, body.width, clock, world);
    let count = if ui.size.cols == Cols::Medium { 2 } else { 1 };
    let room = most.saturating_sub(big + GAP);
    let plan = side.plan(body.width, count, room);
    let area = ui.at_least(area, head + big + GAP + plan.rows);
    let (at, below) = layout::top(layout::top(area, head).1, big);
    big::draw(ui, at, shown, clock, world);
    side.draw(ui, layout::top(below, GAP).1, &plan);
}

#[cfg(test)]
mod tests;

mod big;
mod braille;
mod cards;
mod chart;
mod cost;
mod model;

use pitwall_cli::clock::Clock;
use ratatui::layout::Rect;

use super::{Demand, World};
use crate::tui::actions::Action;
use crate::tui::ui::{Cols, Tone, Ui, layout};
use cards::Side;
use cost::Cost;
use model::Key;

const GAP: u16 = 1;
const PLOT_ROWS: (u16, u16) = (7, 44);
const PLOT_FIRST: u16 = 11;
const PLOT_ABOVE: u16 = 18;
const MOST_COST: u16 = 16;

#[derive(Default)]
pub struct State {
    picked: Option<Key>,
    clock: Clock,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Msg {
    Shown,
    Show(Key),
    News(u64, Key),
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
        Msg::Show(key) | Msg::News(_, key) => Some(key),
    };
    None
}

pub fn draw(ui: &mut Ui, area: Rect, state: &State, world: &World) {
    let limits = model::limits(world.snapshot);
    let (now, clock) = (world.now(), state.clock);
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
    let news = cards::news(&limits, world);
    let cost = Cost::of(shown, world);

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
        let plan = side.plan(side_width, count, body.height, most);
        let news_rows = cards::news_rows(&news, body.height / 4);
        let fixed = big::rows(shown, main_width, 0, clock, world);
        let cost_rows = cost.as_ref().map_or(0, |cost| {
            cost.rows(main_width, (body.height / 3).max(MOST_COST))
        });
        let room = body.height.saturating_sub(cost_rows + fixed);
        let plot = match room.saturating_sub(news_rows) {
            left if left >= PLOT_FIRST => plot(left),
            _ => plot(room.min(PLOT_FIRST)),
        };
        let chart = big::rows(shown, main_width, plot, clock, world);
        let fits = chart + cost_rows + news_rows <= most;
        let news_rows = if fits { news_rows } else { 0 };
        let rows = plan.rows.max(chart + cost_rows + news_rows);
        let area = ui.at_least(area, head + rows);
        let body = layout::top(area, head).1;
        let (main, rest) = layout::left(body, main_width);
        let (at, below) = layout::top(main, chart);
        big::draw(ui, at, shown, clock, world);
        let (at, below) = layout::top(below, cost_rows);
        if let Some(cost) = cost {
            cost.draw(ui, at);
        }
        cards::draw_news(ui, layout::top(below, news_rows).0, &news, clock, now);
        side.draw(ui, layout::left(rest, 2).1, &plan);
        return;
    }
    let fixed = big::rows(shown, body.width, 0, clock, world);
    let chart = big::rows(
        shown,
        body.width,
        plot(body.height.saturating_sub(fixed).min(PLOT_ABOVE)),
        clock,
        world,
    );
    let count = if ui.size.cols == Cols::Medium { 2 } else { 1 };
    let room = most.saturating_sub(chart + GAP);
    let least = cost.as_ref().map_or(0, |cost| cost.least(body.width));
    let plan = side.plan(body.width, count, 0, room.saturating_sub(least));
    let room = room.saturating_sub(plan.rows);
    let cost = cost.filter(|_| least <= room);
    let cost_rows = cost
        .as_ref()
        .map_or(0, |cost| cost.rows(body.width, room.min(MOST_COST)));
    let news_rows = Some(cards::news_rows(&news, 6)).filter(|rows| cost_rows + rows <= room);
    let news_rows = news_rows.unwrap_or(0);
    let area = ui.at_least(area, head + chart + GAP + plan.rows + cost_rows + news_rows);
    let (at, below) = layout::top(layout::top(area, head).1, chart);
    big::draw(ui, at, shown, clock, world);
    let (at, below) = layout::top(layout::top(below, GAP).1, plan.rows);
    side.draw(ui, at, &plan);
    let (at, below) = layout::top(below, cost_rows);
    if let Some(cost) = cost {
        cost.draw(ui, at);
    }
    cards::draw_news(ui, layout::top(below, news_rows).0, &news, clock, now);
}

fn plot(room: u16) -> u16 {
    room.clamp(PLOT_ROWS.0, PLOT_ROWS.1)
}

#[cfg(test)]
mod tests;

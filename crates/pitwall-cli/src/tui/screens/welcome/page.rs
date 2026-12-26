use pitwall_core::snapshot::Os;
use ratatui::layout::Rect;

use super::cards::{draw_counts, draw_keys, draw_mouse, draw_reads, draw_start, draw_tabs};
use crate::tui::actions::{self, Action};
use crate::tui::screens::{Demand, World};
use crate::tui::ui::{Cols, Tone, Ui, headline_rows, layout};

#[derive(Default)]
pub struct State {
    pub(super) pressed: Option<Pressed>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pressed {
    ByMouse,
    ByKey,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Msg {
    Shown,
    Test(Pressed),
}

pub fn demand(_state: &State) -> Demand {
    Demand {
        usage: true,
        ..Demand::SESSIONS
    }
}

const KEYS_ROWS: u16 = 12;
const COUNT_ROWS: u16 = 3;
const CHECK_ROWS: u16 = 9;
pub fn draw(ui: &mut Ui, area: Rect, state: &State, world: &World) {
    let place = world.place();
    let live = world
        .snapshot
        .sessions
        .iter()
        .filter(|s| actions::is_live(s));
    let (open, found) = match live.count() {
        0 if world.snapshot.processes.at.is_none() => (
            format!("Looking for agents on {place}…"),
            "This takes a moment the first time.",
        ),
        0 => (
            format!("No agents are open on {place}."),
            "Start one and it shows up here.",
        ),
        1 => (
            format!("1 session open on {place}."),
            "pitwall found it by itself.",
        ),
        n => (
            format!("{n} sessions open on {place}."),
            "pitwall found them by itself.",
        ),
    };
    let title = match world.snapshot.host.os {
        Os::Macos => "Your agents, and what they cost your Mac",
        _ => "Your agents, and what they cost your computer",
    };
    let stacked = ui.size.cols < Cols::Wide;
    if stacked {
        draw_stacked(ui, area, state, world, title, &[&open, found]);
    } else {
        draw_wide(ui, area, state, world, title, &[&open, found]);
    }
}

fn draw_wide(ui: &mut Ui, area: Rect, state: &State, world: &World, title: &str, notes: &[&str]) {
    let gap = u16::from(ui.size.tall);
    let above = headline_rows(area.width, title, notes);
    let need = above + COUNT_ROWS + CHECK_ROWS + KEYS_ROWS + 2 * (1 + gap);
    let area = ui.at_least(area, need);
    let body = ui.headline(area, title, Tone::Ink, notes);
    let (counts, body) = layout::top(body, COUNT_ROWS);
    draw_counts(ui, &layout::columns(counts, 3, 2), world);
    let (checks, body) = layout::top(layout::top(body, 1 + gap).1, CHECK_ROWS);
    let slots = layout::columns(checks, 3, 2);
    draw_start(ui, slots[0]);
    draw_mouse(ui, slots[1], state, world);
    draw_reads(ui, slots[2], world);
    let slots = layout::columns(layout::top(body, 1 + gap).1, 2, 2);
    draw_tabs(ui, layout::top(slots[0], KEYS_ROWS).0);
    draw_keys(ui, layout::top(slots[1], KEYS_ROWS).0);
}

fn draw_stacked(
    ui: &mut Ui,
    area: Rect,
    state: &State,
    world: &World,
    title: &str,
    notes: &[&str],
) {
    let across = if ui.size.cols == Cols::Medium { 2 } else { 1 };
    let rows_of = |count: u16, rows: u16| count.div_ceil(across) * (rows + 1);
    let slim = ui.size.width < 56;
    let check = CHECK_ROWS + u16::from(slim);
    let last = if slim { 1 } else { 2 };
    let need = 4 + rows_of(3, check) + rows_of(last, KEYS_ROWS);
    let area = ui.at_least(area, need);
    let mut body = ui.headline(area, title, Tone::Ink, notes);
    let mut take = |count: u16, rows: u16| -> Vec<Rect> {
        let lines = count.div_ceil(across);
        let (band, rest) = layout::top(body, lines * (rows + 1) - 1);
        body = layout::top(rest, 1).1;
        let bands = layout::bands(band, lines, 1).into_iter();
        bands
            .flat_map(|band| layout::columns(band, across, 2))
            .collect()
    };
    let slots = take(3, check);
    draw_start(ui, slots[0]);
    draw_mouse(ui, slots[1], state, world);
    draw_reads(ui, slots[2], world);
    let slots = take(last, KEYS_ROWS);
    if !slim {
        draw_tabs(ui, slots[1]);
    }
    draw_keys(ui, slots[0]);
}

pub fn update(state: &mut State, msg: Msg, _world: &World) -> Option<Action> {
    state.pressed = match msg {
        Msg::Shown => None,
        Msg::Test(how) => Some(how),
    };
    None
}

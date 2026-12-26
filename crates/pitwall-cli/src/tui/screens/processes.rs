mod head;
mod rows;
mod table;

use std::collections::BTreeSet;

use pitwall_core::snapshot::{Os, ProcScope};
use ratatui::layout::Rect;

use super::{Demand, World};
use crate::tui::actions::Action;
use crate::tui::ui::{Tone, Ui};
use rows::{By, Query, RowId, Sort};

pub struct State {
    sort: Sort,
    open: BTreeSet<RowId>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            sort: Sort::first(By::Processor),
            open: BTreeSet::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Msg {
    Shown,
    Sort(By),
    Unfold(RowId),
}

pub fn demand(_state: &State) -> Demand {
    Demand {
        processes: ProcScope::All,
        usage: false,
    }
}

fn act(msg: Msg) -> Action {
    Action::Processes(msg)
}

fn measures_power(world: &World) -> bool {
    let processes = &world.snapshot.processes;
    match processes.scope {
        ProcScope::All => processes.rows.iter().any(|row| row.power.is_some()),
        ProcScope::SessionsOnly => world.snapshot.host.os == Os::Macos,
    }
}

impl State {
    fn sort(&self, world: &World) -> Sort {
        match self.sort.by {
            By::Power if !measures_power(world) => Self::default().sort,
            _ => self.sort,
        }
    }

    fn query(&self, world: &World) -> Query<'_> {
        Query {
            sort: self.sort(world),
            open: &self.open,
        }
    }

    fn unfold(&mut self, id: RowId) {
        if !self.open.remove(&id) {
            self.open.insert(id);
        }
    }
}

pub fn draw(ui: &mut Ui, area: Rect, state: &State, world: &World) {
    let items = rows::items(world, world.me);
    let groups = rows::group(&items);
    let area = ui.at_least(area, if area.width < 60 { 20 } else { 14 });
    let headline = head::Headline::of(state, &groups, world);
    let entries = rows::sorted(groups, state.sort(world));
    let notes: Vec<&str> = headline.notes.iter().map(String::as_str).collect();
    let roomy = ui.size.height >= 36;
    let notes = &notes[..notes.len().min(if ui.size.height >= 28 { 2 } else { 1 })];
    let body = ui.headline(area, &headline.title, Tone::Ink, notes);
    let view = table::View {
        entries,
        state,
        world,
        roomy,
    };
    view.draw(ui, body);
}

pub fn update(state: &mut State, msg: Msg, world: &World) -> Option<Action> {
    match msg {
        Msg::Shown => {}
        Msg::Sort(by) => state.sort = state.sort(world).press(by),
        Msg::Unfold(id) => state.unfold(id),
    }
    None
}

#[cfg(test)]
mod tests;

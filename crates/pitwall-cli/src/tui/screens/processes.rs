mod head;
mod rows;
mod table;

use std::collections::BTreeSet;

use pitwall_core::snapshot::{Os, ProcScope};
use ratatui::layout::Rect;

use super::{Demand, World};
use crate::tui::actions::Action;
use crate::tui::ui::{TextEdit, Ui, layout};
use rows::{By, Query, RowId, Show, Sort};

pub struct State {
    find: String,
    show: Show,
    sort: Sort,
    open: BTreeSet<RowId>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            find: String::new(),
            show: Show::All,
            sort: Sort::first(By::Processor),
            open: BTreeSet::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Msg {
    Shown,
    Find(TextEdit),
    ClearFind,
    Only(String),
    Show(Show),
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
            find: &self.find,
            show: self.show,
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
    let headline = head::Headline::of(state, &groups, &items, world);
    let entries = state.query(world).pick(groups);
    let title = headline.title.unwrap_or_else(|| match entries.len() {
        0 => format!("Nothing matches “{}”", state.find.trim()),
        1 => format!("1 match for “{}”", state.find.trim()),
        n => format!(
            "{} matches for “{}”",
            super::words::whole(n),
            state.find.trim()
        ),
    });
    let notes: Vec<&str> = headline.notes.iter().map(String::as_str).collect();
    let roomy = ui.size.height >= 36;
    let notes = &notes[..notes.len().min(if ui.size.height >= 28 { 2 } else { 1 })];
    let body = ui.headline(area, &title, headline.tone, notes);
    let used = head::controls(ui, body, state, &items, roomy);
    let body = layout::top(body, used + 1).1;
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
        Msg::Find(edit) => edit.apply(&mut state.find),
        Msg::ClearFind => state.find.clear(),
        Msg::Only(name) => {
            state.find = name;
            state.show = Show::All;
        }
        Msg::Show(show) => state.show = show,
        Msg::Sort(by) => state.sort = state.sort(world).press(by),
        Msg::Unfold(id) => state.unfold(id),
    }
    None
}

#[cfg(test)]
mod tests;

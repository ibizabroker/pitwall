mod details;
mod head;
mod rows;
mod table;

use std::cell::RefCell;
use std::collections::BTreeSet;

use pitwall_core::names;
use pitwall_core::snapshot::{Os, ProcScope};
use ratatui::layout::Rect;

use super::{Demand, World};
use crate::tui::actions::Action;
use crate::tui::ui::{Cols, TextEdit, Ui, layout};
use rows::{By, Hold, Query, RowId, Show, Sort};

pub struct State {
    find: String,
    show: Show,
    sort: Sort,
    open: BTreeSet<RowId>,
    picked: Option<Picked>,
    last: Option<RowId>,
    hold: RefCell<Hold>,
}

struct Picked {
    id: RowId,
    name: String,
}

impl Default for State {
    fn default() -> Self {
        Self {
            find: String::new(),
            show: Show::All,
            sort: Sort::first(By::Processor),
            open: BTreeSet::new(),
            picked: None,
            last: None,
            hold: RefCell::default(),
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
    Settle,
    Pick(RowId),
    Press(RowId),
    Unfold(RowId),
    ShowInside(RowId),
    Stop(RowId),
    Close,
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

    fn picked(&self) -> Option<&RowId> {
        self.picked.as_ref().map(|picked| &picked.id)
    }

    fn pick(&mut self, id: RowId, world: &World) {
        let name = match &id {
            RowId::App { name, .. } => name.clone(),
            RowId::One(key) => match world.snapshot.processes.get(*key) {
                Some(process) => names::describe(process).into_title().into_owned(),
                None => "This process".into(),
            },
        };
        self.picked = Some(Picked { id, name });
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
    let chosen = state.picked.as_ref();
    let beside = ui.size.cols >= Cols::Wide;
    if let Some(picked) = chosen.filter(|_| !beside) {
        let found = rows::find(&picked.id, &items, &groups);
        let facts = found.as_ref().map(details::Facts::of);
        details::page(ui, area, picked, facts.as_ref(), world);
        return;
    }
    let area = ui.at_least(area, if area.width < 60 { 20 } else { 14 });
    let summary = details::Summary::of(&groups, &items);
    let picked = chosen.map(|picked| {
        let entry = rows::find(&picked.id, &items, &groups);
        (picked, entry.as_ref().map(details::Facts::of))
    });
    let headline = head::Headline::of(state, &groups, &items, world);
    let apps = groups.iter().map(|entry| entry.id.clone()).collect();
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
    let (body, panel) = if beside {
        let width = if ui.size.cols == Cols::Large { 50 } else { 38 };
        let (list, panel) = layout::right(body, width);
        (layout::right(list, 2).0, Some(panel))
    } else {
        (body, None)
    };
    let used = head::controls(ui, body, state, &items, roomy);
    let body = layout::top(body, used + 1).1;
    let mut panel = panel.map(|panel| {
        let (picked, summary) = (&picked, &summary);
        move |ui: &mut Ui| match picked {
            Some((picked, found)) => {
                let used = details::panel(ui, panel, picked, found.as_ref(), world);
                summary.draw(ui, layout::top(panel, used + 1).1, false, world);
            }
            None => summary.draw(ui, panel, true, world),
        }
    });
    let view = table::View {
        entries,
        state,
        world,
        roomy,
        beside,
        apps,
    };
    view.draw(ui, body, &mut |ui| {
        if let Some(panel) = panel.take() {
            panel(ui);
        }
    });
}

pub fn update(state: &mut State, msg: Msg, world: &World) -> Option<Action> {
    let settles = !matches!(
        msg,
        Msg::Pick(_) | Msg::Press(_) | Msg::Unfold(_) | Msg::Stop(_)
    );
    if settles {
        state.hold.get_mut().release();
    }
    match msg {
        Msg::Shown | Msg::Settle => {}
        Msg::Find(TextEdit::Submit) => {
            let items = rows::items(world, world.me);
            let found = state.query(world).pick(rows::group(&items));
            if let Some(first) = found.first().filter(|_| !state.find.trim().is_empty()) {
                let id = first.id.clone();
                state.pick(id, world);
            }
        }
        Msg::Find(edit) => edit.apply(&mut state.find),
        Msg::ClearFind => state.find.clear(),
        Msg::Only(name) => {
            state.find = name;
            state.show = Show::All;
            state.picked = None;
        }
        Msg::Show(show) => state.show = show,
        Msg::Sort(by) => state.sort = state.sort(world).press(by),
        Msg::Pick(id) => state.pick(id, world),
        Msg::Press(id) => {
            let again = state.picked() == Some(&id);
            let items = rows::items(world, world.me);
            let entry = rows::find(&id, &items, &rows::group(&items));
            let is_app = entry.is_some_and(|entry| entry.is_app());
            if is_app && (again || !state.open.contains(&id)) {
                state.unfold(id.clone());
            }
            state.pick(id, world);
        }
        Msg::Unfold(id) => state.unfold(id),
        Msg::ShowInside(id) => {
            state.open.insert(id);
            state.picked = None;
        }
        Msg::Stop(id) => {
            let items = rows::items(world, world.me);
            let entry = rows::find(&id, &items, &rows::group(&items))?;
            let keys = details::stoppable(&entry, world);
            return (!keys.is_empty()).then_some(Action::AskStop(keys));
        }
        Msg::Close => state.last = state.picked.take().map(|picked| picked.id),
    }
    None
}

#[cfg(test)]
mod tests;

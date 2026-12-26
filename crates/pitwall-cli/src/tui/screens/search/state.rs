use std::cell::RefCell;

use pitwall_core::snapshot::ProcKey;

use super::find::{Library, Section, Subject, terms};
use crate::tui::actions::Action;
use crate::tui::screens::{Demand, World};
use crate::tui::ui::TextEdit;

#[derive(Default)]
pub struct State {
    pub(super) query: String,
    pub(super) stopping: bool,
    found: RefCell<Option<Found>>,
}

struct Found {
    list: Vec<(Section, Subject)>,
    drawn: bool,
    missed: bool,
}

pub(super) struct Results {
    pub list: Vec<(Section, Subject)>,
    pub total: usize,
    pub missed: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Msg {
    Shown,
    Query(TextEdit),
    Choose(Subject),
    Details(ProcKey),
}

pub fn demand(_state: &State) -> Demand {
    Demand::SESSIONS
}

impl State {
    pub(super) fn library<'w>(&self, world: &'w World<'w>) -> Library<'w> {
        Library {
            world,
            terms: terms(&self.query),
        }
    }

    pub(super) fn search(&self, library: &Library) -> Results {
        let mut found = self.found.borrow_mut();
        let found = found.get_or_insert_with(|| Found {
            list: library.matches(self.stopping),
            drawn: false,
            missed: false,
        });
        if !library.terms.is_empty() {
            let late = library.new_sessions(&found.list, self.stopping);
            found
                .list
                .extend(late.into_iter().map(|s| (Section::Late, s)));
        }
        let counted = found.list.iter().filter(|(_, s)| *s != Subject::Everything);
        let total = counted.count();
        found.missed |= found.list.is_empty();
        Results {
            list: found.list.clone(),
            total,
            missed: found.missed,
        }
    }

    pub(super) fn first_draw(&self) -> bool {
        let mut found = self.found.borrow_mut();
        found
            .as_mut()
            .is_some_and(|found| !std::mem::replace(&mut found.drawn, true))
    }

    fn ask(&mut self, query: &str, stopping: bool) {
        self.query = query.into();
        self.stopping = stopping;
        self.found.replace(None);
    }
}

pub fn update(state: &mut State, msg: Msg, world: &World) -> Option<Action> {
    let subject = match msg {
        Msg::Shown => {
            state.ask("", false);
            return None;
        }
        Msg::Query(TextEdit::Focus) => return None,
        Msg::Query(TextEdit::Submit) => {
            let results = state.search(&state.library(world));
            results.list.into_iter().next()?.1
        }
        Msg::Query(TextEdit::Backspace | TextEdit::Word | TextEdit::Clear)
            if state.query.is_empty() =>
        {
            state.ask("", false);
            return None;
        }
        Msg::Query(edit) => {
            let mut query = std::mem::take(&mut state.query);
            edit.apply(&mut query);
            let stopping = state.stopping;
            state.ask(&query, stopping);
            return None;
        }
        Msg::Details(agent) => return Some(Action::Session(agent)),
        Msg::Choose(subject) => subject,
    };
    match subject {
        Subject::PickOneToStop => state.ask("", true),
        Subject::Everything => state.ask("", false),
        subject => {
            let library = state.library(world);
            library.row(&subject)?;
            return library.action(&subject);
        }
    }
    None
}

use std::cell::RefCell;
use std::rc::Rc;

use pitwall_core::snapshot::{ProcKey, ProcScope};

use super::find::{Library, Programs, Section, Subject, name_programs, terms};
use crate::tui::actions::Action;
use crate::tui::screens::{Demand, World};
use crate::tui::ui::TextEdit;

#[derive(Default)]
pub struct State {
    pub(super) query: String,
    pub(super) stopping: bool,
    found: RefCell<Option<Found>>,
    programs: RefCell<Option<Named>>,
}

type Named = ((u64, ProcScope), Rc<Programs>);

struct Found {
    list: Vec<(Section, Subject)>,
    drawn: bool,
    missed: bool,
    noted: bool,
}

pub(super) struct Results {
    pub list: Vec<(Section, Subject)>,
    pub total: usize,
    pub looking: bool,
    pub more: bool,
    pub missed: bool,
    pub noted: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Msg {
    Shown,
    Query(TextEdit),
    Choose(Subject),
    Details(ProcKey),
}

pub fn demand(_state: &State) -> Demand {
    Demand {
        processes: ProcScope::All,
        usage: false,
    }
}

impl State {
    pub(super) fn library<'w>(&self, world: &'w World<'w>) -> Library<'w> {
        let terms = terms(&self.query);
        let programs = if terms.is_empty() || self.stopping {
            Rc::default()
        } else {
            self.programs(world)
        };
        Library {
            world,
            terms,
            programs,
        }
    }

    fn programs(&self, world: &World) -> Rc<Programs> {
        let now = (world.snapshot.seq, world.snapshot.processes.scope);
        let mut kept = self.programs.borrow_mut();
        match &*kept {
            Some((at, programs)) if *at == now => Rc::clone(programs),
            _ => {
                let programs = Rc::new(name_programs(world));
                *kept = Some((now, Rc::clone(&programs)));
                programs
            }
        }
    }

    pub(super) fn search(&self, library: &Library) -> Results {
        let mut found = self.found.borrow_mut();
        let found = found.get_or_insert_with(|| Found {
            list: library.matches(self.stopping),
            drawn: false,
            missed: false,
            noted: false,
        });
        let typed = !library.terms.is_empty();
        let looking = typed && !self.stopping && !library.complete();
        let (mut programs, mut more) = (0, false);
        if typed {
            let late = library.new_sessions(&found.list, self.stopping);
            found
                .list
                .extend(late.into_iter().map(|s| (Section::Late, s)));
        }
        if typed && !self.stopping {
            let (new, total) = library.new_programs(&found.list);
            found
                .list
                .extend(new.into_iter().map(|s| (Section::Programs, s)));
            let open = |s: &Subject| matches!(s, Subject::Program(_)) && library.row(s).is_some();
            programs = total;
            more = total > found.list.iter().filter(|(_, s)| open(s)).count();
        }
        let counts = |s: &Subject| !matches!(s, Subject::Program(_) | Subject::Everything);
        let others = found.list.iter().filter(|(_, s)| counts(s)).count();
        found.missed |= found.list.is_empty() && !looking;
        found.noted |= !found.list.is_empty() && (looking || more);
        Results {
            list: found.list.clone(),
            total: others + programs,
            looking,
            more,
            missed: found.missed,
            noted: found.noted,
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

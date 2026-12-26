use std::sync::Arc;

use pitwall_core::Snapshot;
use pitwall_core::snapshot::{Harness, ProcKey, ProcScope};

use super::rows::LOOKING;
use super::{Msg, State, draw, update};
use crate::tui::actions::Action;
use crate::tui::screens::testing::{sweep_dialog, with_world};
use crate::tui::screens::words::session_name;
use crate::tui::screens::{Overlay, View, World};
use crate::tui::ui::testing::Bench;
use crate::tui::ui::{Size, TextEdit};

struct Desk {
    state: State,
    bench: Bench,
    snapshot: Snapshot,
}

impl Desk {
    fn open(change: impl FnOnce(&mut Snapshot)) -> Self {
        let mut snapshot = crate::tui::screens::testing::fixture();
        snapshot.processes.scope = ProcScope::All;
        change(&mut snapshot);
        let (state, bench) = (State::default(), Bench::new(132, 60));
        let mut desk = Self {
            state,
            bench,
            snapshot,
        };
        desk.send(Msg::Shown);
        desk
    }

    fn send(&mut self, msg: Msg) -> Option<Action> {
        let mut done = None;
        with_world(|world| {
            let world = World {
                snapshot: &self.snapshot,
                ..*world
            };
            done = update(&mut self.state, msg, &world);
        });
        done
    }

    fn typed(&mut self, text: &str) -> &mut Self {
        for c in text.chars() {
            self.send(Msg::Query(TextEdit::Insert(c)));
        }
        self
    }

    fn lines(&mut self) -> Vec<String> {
        with_world(|world| {
            let world = World {
                snapshot: &self.snapshot,
                ..*world
            };
            let state = &self.state;
            let area = self.bench.buf.area;
            self.bench
                .draw(Size::of(132, 60), |ui| draw(ui, area, state, &world));
        });
        self.bench.lines()
    }

    fn find(&mut self, label: &str) -> (u16, u16) {
        let lines = self.lines();
        let found = lines.iter().zip(0u16..).find_map(|(line, y)| {
            let byte = line.find(label)?;
            Some((u16::try_from(line[..byte].chars().count()).unwrap(), y))
        });
        found.unwrap_or_else(|| panic!("no {label:?} in:\n{}", lines.join("\n")))
    }

    fn click(&mut self, label: &str) -> Option<Action> {
        let (x, y) = self.find(label);
        match self.bench.hits.at(x, y).map(|target| target.action.clone()) {
            Some(Action::Search(msg)) => self.send(msg),
            other => other,
        }
    }

    fn enter(&mut self) -> Option<Action> {
        self.send(Msg::Query(TextEdit::Submit))
    }

    fn agent(&self, harness: Harness) -> ProcKey {
        let sessions = self.snapshot.sessions.iter();
        sessions
            .clone()
            .find(|s| s.harness == harness)
            .unwrap()
            .agent
    }

    fn rename(&mut self, from: &str, to: &str) {
        let rows = self.snapshot.processes.rows.iter_mut();
        rows.filter(|p| p.exe == from)
            .for_each(|p| p.exe = to.into());
        self.snapshot.seq += 1;
    }
}

#[test]
fn fits_every_size() {
    for query in ["", "o", "nothing like this"] {
        with_world(|world| {
            let mut state = State::default();
            for c in query.chars() {
                update(&mut state, Msg::Query(TextEdit::Insert(c)), world);
            }
            sweep_dialog(|ui, area, world| draw(ui, area, &state, world));
        });
    }
}

#[test]
fn with_nothing_typed_the_waiting_agents_come_first_and_then_the_screens() {
    let mut desk = Desk::open(|_| {});
    let rows = [
        "Waiting for you",
        "pitwall main",
        "infra",
        "Screens",
        "Machine",
        "Also open",
    ];
    let at: Vec<u16> = rows.iter().map(|row| desk.find(row).1).collect();
    assert!(at.is_sorted(), "{at:?}");
    let longest = desk.agent(Harness::Codex);
    assert_eq!(desk.enter(), Some(Action::Jump(longest)));
}

#[test]
fn a_match_at_the_start_of_a_word_comes_before_one_inside_a_word() {
    let mut desk = Desk::open(|_| {});
    desk.typed("in");
    assert!(desk.find("infra").1 < desk.find("Machine").1);
    let mut desk = Desk::open(|_| {});
    assert_eq!(desk.typed("LIM").enter(), Some(Action::Go(View::Limits)));
    let mut desk = Desk::open(|_| {});
    let shop = desk.snapshot.sessions[0].agent;
    assert_eq!(
        desk.typed("check sho").enter(),
        Some(Action::Jump(shop)),
        "words in any order"
    );
    let mut desk = Desk::open(|_| {});
    let hidden = desk.typed("theme").enter();
    assert_eq!(
        hidden,
        Some(Action::Open(Overlay::Settings)),
        "another word for it"
    );
}

#[test]
fn a_click_does_what_the_row_says() {
    let mut desk = Desk::open(|_| {});
    let ended = desk.agent(Harness::OpenCode);
    desk.typed("blog");
    assert_eq!(
        desk.click("Details"),
        Some(Action::Session(ended)),
        "nowhere to go"
    );
    let mut desk = Desk::open(|_| {});
    let codex = desk.agent(Harness::Codex);
    desk.typed("codex");
    assert_eq!(desk.click("Go to it"), Some(Action::Jump(codex)));
    assert_eq!(desk.click("Details"), Some(Action::Session(codex)));
    assert_eq!(desk.click("Close"), Some(Action::Back));
    let mut desk = Desk::open(|_| {});
    desk.rename("cargo", "Google Chrome Helper");
    desk.typed("chrome");
    let shown = Action::ShowApp("Chrome".into());
    assert_eq!(desk.click("Shows it in Processes"), Some(shown));
}

#[test]
fn stopping_only_ever_asks() {
    let mut desk = Desk::open(|_| {});
    desk.typed("stop");
    let left = desk.snapshot.orphans()[0].key;
    assert_eq!(
        desk.click("Stop leftovers"),
        Some(Action::AskStop(vec![left]))
    );
    assert_eq!(
        desk.click("Stop a session"),
        None,
        "it asks which one first"
    );
    desk.typed("infra");
    let infra = desk.snapshot.sessions[1].agent;
    assert_eq!(desk.enter(), Some(Action::AskStop(vec![infra])));
    assert_eq!(desk.click("Stop it…"), Some(Action::AskStop(vec![infra])));
}

#[test]
fn nothing_on_screen_moves_when_the_data_changes() {
    let mut desk = Desk::open(|_| {});
    desk.typed("n");
    let server = desk.find("Agent tool server").1;
    let infra = desk.find("infra").1;
    let snapshot = &mut desk.snapshot;
    Arc::make_mut(&mut snapshot.sessions).reverse();
    let mut late = snapshot.processes.rows[0].clone();
    late.key.start += 1;
    late.exe = "Nano".into();
    snapshot.processes.rows.push(late);
    snapshot.processes.rows.sort_by_key(|row| row.key);
    snapshot.seq += 1;
    assert_eq!(desk.find("Agent tool server").1, server);
    assert_eq!(desk.find("infra").1, infra);
    assert!(
        desk.find("Nano").1 > server,
        "a new program goes to the end"
    );
    let sessions = Arc::make_mut(&mut desk.snapshot.sessions);
    sessions.retain(|s| session_name(s) != "infra");
    assert_eq!(desk.find("Agent tool server").1, server);
    assert_eq!(desk.find("This has closed.").1, infra);
    assert_eq!(desk.click("This has closed."), Some(Action::Nothing));
}

#[test]
fn no_match_says_so_and_offers_the_screens_but_enter_does_nothing() {
    let mut desk = Desk::open(|_| {});
    desk.typed("zzz");
    desk.find("Nothing here is called “zzz”.");
    desk.find("0 matches");
    assert_eq!(desk.enter(), None);
    assert_eq!(desk.click("Limits"), Some(Action::Go(View::Limits)));
}

#[test]
fn a_long_list_of_programs_says_that_there_are_more() {
    let mut desk = Desk::open(|snapshot| {
        let row = snapshot.processes.rows[0].clone();
        snapshot.processes.rows = (0..60)
            .map(|n| {
                let mut row = row.clone();
                row.key.start = n;
                row.exe = format!("worker{n}");
                row
            })
            .collect();
    });
    desk.typed("worker");
    desk.find("60 matches");
}

#[test]
fn a_program_is_found_by_its_executable_and_the_row_says_which() {
    let mut desk = Desk::open(|_| {});
    desk.typed("cargo");
    let build = Action::ShowApp("Tests".into());
    assert_eq!(desk.click("Tests cargo"), Some(build));
    let mut desk = Desk::open(|_| {});
    desk.rename("cargo", "Google Chrome");
    let chrome = Action::ShowApp("Chrome".into());
    assert_eq!(desk.typed("google chrome").enter(), Some(chrome));
}

#[test]
fn suggestions_wait_for_every_program_and_then_stay_where_they_are() {
    let mut desk = Desk::open(|snapshot| snapshot.processes.scope = ProcScope::SessionsOnly);
    desk.typed("safari").find(LOOKING);
    let shown = desk.lines().join("\n");
    assert!(!shown.contains("You can go to"), "{shown}");
    desk.snapshot.processes.scope = ProcScope::All;
    let machine = desk.find("Machine");
    desk.rename("cargo", "Safari");
    assert_eq!(desk.find("Machine"), machine);
    assert!(desk.find("Safari").1 > machine.1);
    desk.find("1 match");
    let safari = Action::ShowApp("Safari".into());
    assert_eq!(desk.enter(), Some(safari));
}

#[test]
fn a_session_that_opens_after_a_miss_is_offered() {
    let mut desk = Desk::open(|_| {});
    let sessions = std::mem::take(Arc::make_mut(&mut desk.snapshot.sessions));
    desk.typed("infra").find("Nothing here is called “infra”.");
    desk.snapshot.sessions = Arc::new(sessions);
    desk.find("Just opened");
    assert!(desk.enter().is_some());
}

#[test]
fn every_row_is_in_reach_of_the_keys_when_only_a_few_fit() {
    let mut desk = Desk::open(|_| {});
    desk.typed("zzz");
    with_world(|world| {
        let world = World {
            snapshot: &desk.snapshot,
            ..*world
        };
        let area = ratatui::layout::Rect::new(0, 0, 40, 12);
        desk.bench = Bench::new(40, 12);
        let state = &desk.state;
        desk.bench
            .draw(Size::of(40, 12), |ui| draw(ui, area, state, &world));
    });
    for (view, _) in View::ALL {
        let row = Action::Search(Msg::Choose(super::find::Subject::Screen(view)));
        assert!(desk.bench.hits.order().contains(&&row), "{view:?}");
    }
}

#[test]
fn picking_a_session_to_stop_counts_and_offers_only_sessions() {
    let mut desk = Desk::open(|_| {});
    desk.click("Stop a session");
    desk.typed("infra").find("1 match");
    let infra = desk.snapshot.sessions[1].agent;
    assert_eq!(desk.enter(), Some(Action::AskStop(vec![infra])));
    desk.typed("zz")
        .find("No open session is called “infrazz”.");
    desk.click("Search everything again");
    desk.find("Screens");
    desk.click("Stop a session");
    desk.send(Msg::Query(TextEdit::Backspace));
    desk.find("Screens");
}

#[test]
fn a_name_matches_itself_in_other_alphabets() {
    for name in ["İstanbul", "ΟΔΟΣ", "日本語"] {
        let term = &super::find::terms(name)[0];
        assert!(super::find::place(name, term).is_some(), "{name}");
    }
}

#[test]
fn a_setting_is_found_by_what_people_call_it() {
    for (typed, title) in [
        ("dark", "Look"),
        ("emails", "Account emails in exported data"),
    ] {
        let mut desk = Desk::open(|_| {});
        desk.typed(typed).find(title);
        assert_eq!(
            desk.enter(),
            Some(Action::Open(Overlay::Settings)),
            "{typed}"
        );
    }
}

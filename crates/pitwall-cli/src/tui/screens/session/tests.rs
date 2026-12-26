use pitwall_core::Snapshot;
use pitwall_core::snapshot::Session;

use super::*;
use crate::tui::History;
use crate::tui::errands::{About, Stage};
use crate::tui::screens::testing::{config, fixture, sweep};
use crate::tui::ui::Size;
use crate::tui::ui::testing::Bench;

struct Rig {
    snapshot: Snapshot,
    history: History,
    state: State,
    bench: Bench,
    size: Size,
}

impl Rig {
    fn open(project: &str) -> Self {
        Self::with(fixture(), project)
    }

    fn with(snapshot: Snapshot, project: &str) -> Self {
        let named = |s: &&Session| session_name(s) == project;
        let agent = snapshot.sessions.iter().find(named).unwrap().agent;
        let mut rig = Self {
            snapshot,
            history: History::default(),
            state: State {
                agent: Some(agent),
                ..State::default()
            },
            bench: Bench::new(200, 66),
            size: Size::of(204, 50),
        };
        rig.send(Msg::Shown);
        rig
    }

    fn send(&mut self, msg: Msg) -> Option<Action> {
        let config = config();
        let world = World {
            snapshot: &self.snapshot,
            history: &self.history,
            config: &config,
            me: 501,
        };
        update(&mut self.state, msg, &world)
    }

    fn told(&mut self, about: About, stage: Stage, said: &str) {
        let said = said.into();
        self.send(Msg::Told(News { about, stage, said }));
    }

    fn screen(&mut self) -> String {
        let config = config();
        let world = World {
            snapshot: &self.snapshot,
            history: &self.history,
            config: &config,
            me: 501,
        };
        let area = self.bench.buf.area;
        let state = &self.state;
        self.bench
            .draw(self.size, |ui| draw(ui, area, state, &world));
        self.bench.text()
    }

    fn click(&mut self, label: &str) -> Option<Action> {
        let screen = self.screen();
        let spot = screen.lines().zip(0u16..).find_map(|(line, y)| {
            let byte = line.find(label)?;
            Some((text::width(&line[..byte]), y))
        });
        let (x, y) = spot.unwrap_or_else(|| panic!("no {label:?} on screen:\n{screen}"));
        let target = self.bench.hits.at(x, y);
        match target.map(|target| target.action.clone())? {
            Action::OneSession(msg) => self.send(msg),
            shell => Some(shell),
        }
    }
}

#[test]
fn fits_every_size() {
    for index in [0, 3] {
        sweep(|ui, area, world| {
            let agent = world.snapshot.sessions.get(index).map(|s| s.agent);
            let mut state = State {
                agent,
                ..State::default()
            };
            update(&mut state, Msg::Shown, world);
            draw(ui, area, &state, world);
        });
    }
}

#[test]
fn it_says_what_the_agent_needs_and_goes_to_its_terminal() {
    let mut rig = Rig::open("pitwall");
    let agent = rig.state.agent.unwrap();
    let screen = rig.screen();
    assert!(screen.contains("pitwall is asking for permission"));
    assert!(screen.contains("Codex, on the main branch."));
    assert_eq!(rig.click("Go to it in Rex"), Some(Action::Jump(agent)));
}

#[test]
fn how_the_jump_stands_is_said_under_the_button_and_only_for_its_own_agent() {
    let mut rig = Rig::open("pitwall");
    let agent = rig.state.agent.unwrap();
    rig.told(About::Jump(agent), Stage::Busy, "Switching to Rex…");
    rig.send(Msg::Shown);
    assert!(rig.screen().contains("Switching to Rex…"));
    let missed = "pitwall couldn't switch to it. It did not answer in time.";
    rig.told(About::Jump(agent), Stage::Failed, missed);
    let screen = rig.screen();
    assert!(screen.contains(missed) && !screen.contains("Switching"));
    let other = rig.snapshot.sessions.iter().find(|s| s.agent != agent);
    let other = other.unwrap().agent;
    rig.told(About::Jump(other), Stage::Done, "Brought its tab");
    assert!(!rig.screen().contains("Brought its tab"));
}

#[test]
fn a_session_that_goes_away_is_named_and_offers_the_way_back() {
    let mut rig = Rig::open("shop");
    rig.screen();
    let agent = rig.state.agent;
    std::sync::Arc::make_mut(&mut rig.snapshot.sessions).retain(|s| Some(s.agent) != agent);
    assert!(rig.screen().contains("shop has ended"));
    assert_eq!(rig.click("See all agents"), Some(Action::Go(View::Agents)));
    assert_eq!(rig.click("← Back"), Some(Action::Back));
}

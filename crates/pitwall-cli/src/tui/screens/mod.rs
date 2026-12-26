pub mod activity;
pub mod agents;
pub mod limits;
pub mod machine;
pub mod processes;
pub mod search;
pub mod session;
pub mod settings;
pub mod stop;
#[cfg(test)]
pub mod testing;
pub mod welcome;
pub mod words;

use pitwall_core::Snapshot;
use pitwall_core::snapshot::{Os, ProcKey, ProcScope, Session};
use pitwall_core::units::{Bytes, Cores, UnixMillis};
use ratatui::layout::Rect;

use super::History;
use super::actions::Action;
use super::ui::Ui;
use crate::config::Config;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    Machine,
    Agents,
    Processes,
    Limits,
    Activity,
}

impl View {
    pub const ALL: [(View, &'static str); 5] = [
        (View::Machine, "Machine"),
        (View::Agents, "Agents"),
        (View::Processes, "Processes"),
        (View::Limits, "Limits"),
        (View::Activity, "Activity"),
    ];
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Overlay {
    Search,
    Welcome,
    Settings,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Screen {
    Tab(View),
    Session,
    Search,
    Stop,
    Welcome,
    Settings,
}

impl Screen {
    pub fn is_dialog(self) -> bool {
        matches!(self, Self::Search | Self::Stop)
    }
}

impl From<Overlay> for Screen {
    fn from(overlay: Overlay) -> Self {
        match overlay {
            Overlay::Search => Self::Search,
            Overlay::Welcome => Self::Welcome,
            Overlay::Settings => Self::Settings,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Demand {
    pub processes: ProcScope,
    pub usage: bool,
}

impl Demand {
    pub const SESSIONS: Demand = Demand {
        processes: ProcScope::SessionsOnly,
        usage: false,
    };
}

pub struct World<'a> {
    pub snapshot: &'a Snapshot,
    pub history: &'a History,
    pub config: &'a Config,
    pub me: u32,
}

impl World<'_> {
    pub fn now(&self) -> UnixMillis {
        self.snapshot.taken_at
    }

    pub fn place(&self) -> &'static str {
        match self.snapshot.host.os {
            Os::Macos => "this Mac",
            _ => "this computer",
        }
    }

    pub fn session(&self, agent: ProcKey) -> Option<&Session> {
        self.snapshot.sessions.iter().find(|s| s.agent == agent)
    }

    pub fn share(&self, cores: Cores) -> f32 {
        let all = f32::from(self.snapshot.host.logical_cores.max(1));
        (cores.0 / all * 100.0).clamp(0.0, 100.0)
    }

    pub fn processor(&self, cores: Cores) -> String {
        match self.share(cores) {
            share if share > 0.0 && share < 0.5 => "<1%".into(),
            share => format!("{}%", share.round()),
        }
    }

    pub fn load(&self, session: &Session) -> (Cores, Bytes) {
        load(self.snapshot, session)
    }
}

pub fn load(snapshot: &Snapshot, session: &Session) -> (Cores, Bytes) {
    let keys = std::iter::once(&session.agent).chain(&session.descendants);
    keys.filter_map(|key| snapshot.processes.get(*key))
        .fold((Cores(0.0), Bytes(0)), |(cpu, mem), process| {
            (Cores(cpu.0 + process.cpu.0), Bytes(mem.0 + process.mem.0))
        })
}

#[derive(Default)]
pub struct Screens {
    pub machine: machine::State,
    pub agents: agents::State,
    pub processes: processes::State,
    pub limits: limits::State,
    pub activity: activity::State,
    pub session: session::State,
    pub search: search::State,
    pub stop: stop::State,
    pub welcome: welcome::State,
    pub settings: settings::State,
}

impl Screens {
    pub fn demand(&self, screen: Screen) -> Demand {
        match screen {
            Screen::Tab(View::Machine) => machine::demand(&self.machine),
            Screen::Tab(View::Agents) => agents::demand(&self.agents),
            Screen::Tab(View::Processes) => processes::demand(&self.processes),
            Screen::Tab(View::Limits) => limits::demand(&self.limits),
            Screen::Tab(View::Activity) => activity::demand(&self.activity),
            Screen::Session => session::demand(&self.session),
            Screen::Search => search::demand(&self.search),
            Screen::Stop => stop::demand(&self.stop),
            Screen::Welcome => welcome::demand(&self.welcome),
            Screen::Settings => settings::demand(&self.settings),
        }
    }

    pub fn draw(&self, screen: Screen, ui: &mut Ui, area: Rect, world: &World) {
        match screen {
            Screen::Tab(View::Machine) => machine::draw(ui, area, &self.machine, world),
            Screen::Tab(View::Agents) => agents::draw(ui, area, &self.agents, world),
            Screen::Tab(View::Processes) => processes::draw(ui, area, &self.processes, world),
            Screen::Tab(View::Limits) => limits::draw(ui, area, &self.limits, world),
            Screen::Tab(View::Activity) => activity::draw(ui, area, &self.activity, world),
            Screen::Session => session::draw(ui, area, &self.session, world),
            Screen::Search => search::draw(ui, area, &self.search, world),
            Screen::Stop => stop::draw(ui, area, &self.stop, world),
            Screen::Welcome => welcome::draw(ui, area, &self.welcome, world),
            Screen::Settings => settings::draw(ui, area, &self.settings, world),
        }
    }

    pub fn shown(screen: Screen) -> Action {
        match screen {
            Screen::Tab(View::Machine) => Action::Machine(machine::Msg::Shown),
            Screen::Tab(View::Agents) => Action::Agents(agents::Msg::Shown),
            Screen::Tab(View::Processes) => Action::Processes(processes::Msg::Shown),
            Screen::Tab(View::Limits) => Action::Limits(limits::Msg::Shown),
            Screen::Tab(View::Activity) => Action::Activity(activity::Msg::Shown),
            Screen::Session => Action::OneSession(session::Msg::Shown),
            Screen::Search => Action::Search(search::Msg::Shown),
            Screen::Stop => Action::StopDialog(stop::Msg::Shown),
            Screen::Welcome => Action::Welcome(welcome::Msg::Shown),
            Screen::Settings => Action::Settings(settings::Msg::Shown),
        }
    }

    pub fn update(&mut self, action: Action, world: &World) -> Result<Option<Action>, Action> {
        Ok(match action {
            Action::Machine(msg) => machine::update(&mut self.machine, msg, world),
            Action::Agents(msg) => agents::update(&mut self.agents, msg, world),
            Action::Processes(msg) => processes::update(&mut self.processes, msg, world),
            Action::Limits(msg) => limits::update(&mut self.limits, msg, world),
            Action::Activity(msg) => activity::update(&mut self.activity, msg, world),
            Action::OneSession(msg) => session::update(&mut self.session, msg, world),
            Action::Search(msg) => search::update(&mut self.search, msg, world),
            Action::StopDialog(msg) => stop::update(&mut self.stop, msg, world),
            Action::Welcome(msg) => welcome::update(&mut self.welcome, msg, world),
            Action::Settings(msg) => settings::update(&mut self.settings, msg, world),
            shell => return Err(shell),
        })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::tui::ui::Size;
    use crate::tui::ui::testing::Bench;

    #[test]
    fn a_mac_is_named_on_a_mac_only() {
        let everything = testing::fixture();
        let mut nothing = everything.clone();
        nothing.sessions = Arc::default();
        nothing.usage = Arc::default();
        nothing.events = Arc::default();
        let tabs = View::ALL.map(|(view, _)| Screen::Tab(view));
        let rest = [
            Screen::Session,
            Screen::Search,
            Screen::Stop,
            Screen::Welcome,
            Screen::Settings,
        ];
        let agent = everything.sessions[0].agent;
        for (mut snapshot, os) in [everything, nothing]
            .into_iter()
            .flat_map(|snapshot| [Os::Macos, Os::Linux].map(|os| (snapshot.clone(), os)))
        {
            Arc::make_mut(&mut snapshot.host).os = os;
            testing::with_world(|world| {
                let world = &World {
                    snapshot: &snapshot,
                    ..*world
                };
                let mut screens = Screens::default();
                screens.session.agent = Some(agent);
                screens.stop.plan = crate::tui::actions::plan(world.me, &snapshot, &[agent]);
                let mut named = 0;
                for screen in tabs.into_iter().chain(rest) {
                    let mut bench = Bench::new(200, 200);
                    let area = bench.buf.area;
                    bench.draw(Size::of(204, 72), |ui| {
                        screens.draw(screen, ui, area, world);
                    });
                    let text = bench.text();
                    let mut words = text.split(|c: char| !c.is_alphanumeric());
                    let mac = words.any(|word| word == "Mac" || word == "Option");
                    assert!(os == Os::Macos || !mac, "{screen:?}:\n{text}");
                    named += usize::from(mac);
                }
                assert!(os == Os::Linux || named >= 5, "{named} screens name it");
            });
        }
    }

    #[test]
    fn processor_use_is_a_share_of_the_whole_computer() {
        testing::with_world(|world| {
            assert_eq!(world.snapshot.host.logical_cores, 14);
            let said = |cores| world.processor(Cores(cores));
            assert_eq!(said(7.0), "50%");
            assert_eq!(said(0.14), "1%");
            assert_eq!(said(0.01), "<1%", "a little is not nothing");
            assert_eq!(said(0.07), "1%", "half of one is not nothing");
            assert_eq!(said(0.0), "0%");
            assert_eq!(said(20.0), "100%");
        });
    }
}

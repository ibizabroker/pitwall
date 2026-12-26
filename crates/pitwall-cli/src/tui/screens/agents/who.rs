use std::collections::HashMap;

use pitwall_core::names::{self, ProcessKind};
use pitwall_core::snapshot::{Activity, BindScope, Port, ProcKey, Process, Session, SessionState};
use ratatui::layout::Rect;

use super::super::World;
use super::super::words::{self, Spent};
use crate::tui::ui::text::{fit, width};
use crate::tui::ui::{Tone, Ui};
use pitwall_cli::clock::Clock;

pub struct Who<'a> {
    pub session: &'a Session,
    pub name: String,
    pub branch: &'a str,
    shares_name: bool,
    apart: Option<String>,
}

pub struct Agents<'a> {
    pub waiting: Vec<Who<'a>>,
    pub running: Vec<Who<'a>>,
}

impl<'a> Agents<'a> {
    pub fn of(world: &World<'a>) -> Self {
        let ended = |s: &&Session| matches!(s.state, SessionState::Ended { .. });
        let open: Vec<&Session> = world
            .snapshot
            .sessions
            .iter()
            .filter(|s| !ended(s))
            .collect();
        let mut twins: HashMap<(String, &str), Vec<&Session>> = HashMap::new();
        for session in &open {
            let same = twins.entry((words::session_name(session), branch(session)));
            same.or_default().push(session);
        }
        let mut named: HashMap<String, usize> = HashMap::new();
        for session in &open {
            *named.entry(words::session_name(session)).or_default() += 1;
        }
        let who = |session: &'a Session| {
            let (name, branch) = (words::session_name(session), branch(session));
            let same = &twins[&(name.clone(), branch)];
            let apart = (same.len() > 1).then(|| apart(session, same, world));
            Who {
                session,
                shares_name: named[&name] > 1,
                name,
                branch,
                apart,
            }
        };
        let waiting = world.snapshot.waiting();
        let running = open
            .iter()
            .filter(|s| !waiting.iter().any(|w| w.agent == s.agent));
        let mut running: Vec<Who> = running.map(|session| who(session)).collect();
        running.sort_by_key(|who| !who.works(world));
        Self {
            waiting: waiting.into_iter().map(who).collect(),
            running,
        }
    }

    pub fn all(&self) -> impl Iterator<Item = &Who<'a>> {
        self.waiting.iter().chain(&self.running)
    }

    pub fn into_all(self) -> impl Iterator<Item = Who<'a>> {
        self.waiting.into_iter().chain(self.running)
    }

    pub fn is_empty(&self) -> bool {
        self.waiting.is_empty() && self.running.is_empty()
    }

    pub fn find(&self, agent: ProcKey) -> Option<&Who<'a>> {
        self.all().find(|who| who.session.agent == agent)
    }

    pub fn busiest(&self, world: &World) -> Option<ProcKey> {
        let load = |who: &&Who| world.load(who.session).0.0;
        let most = |agents: &[Who]| {
            let top = agents.iter().max_by(|a, b| load(a).total_cmp(&load(b)));
            top.map(|who| who.session.agent)
        };
        most(&self.running).or_else(|| most(&self.waiting))
    }

    pub fn still_reading(&self) -> bool {
        self.all().any(|who| who.session.reading_transcript)
    }

    pub fn spent(&self) -> Option<Spent> {
        let sessions: Vec<&Session> = self.all().map(|who| who.session).collect();
        words::total(&words::alike(&sessions))
    }
}

impl Who<'_> {
    pub fn place(&self, room: u16) -> String {
        let Some(apart) = &self.apart else {
            return self.branch.to_string();
        };
        let both = format!("{}, {apart}", self.branch);
        if self.branch.is_empty() || width(&both) > room {
            apart.clone()
        } else {
            both
        }
    }

    pub fn title(&self, ui: &mut Ui, area: Rect) -> u16 {
        let room = area.width.saturating_sub(width(&self.name) + 1);
        let place = self.place(room);
        let kept = if self.shares_name && !place.is_empty() {
            let left = area.width.saturating_sub(width(&place) + 1);
            left.max(area.width / 5)
        } else {
            area.width
        };
        let name = fit(&self.name, kept);
        let place = format!(" {place}");
        let useful = self.shares_name || width(&place) - 1 <= room || room >= 6;
        let place = if place.len() > 1 && useful {
            &place
        } else {
            ""
        };
        ui.spans(
            area,
            &[(&name, Tone::Ink.bold()), (place, Tone::Mute.into())],
        )
    }

    pub fn has_twin(&self) -> bool {
        self.apart.is_some()
    }

    pub fn title_width(&self) -> u16 {
        width(&self.name) + 1 + width(&self.place(u16::MAX))
    }

    pub fn works(&self, world: &World) -> bool {
        words::doing(self.session, world.now()).1 == Tone::Mint
    }

    pub fn unsure(&self, world: &World) -> bool {
        words::doing(self.session, world.now()).0 == words::NOT_SURE
    }

    pub fn unknown(&self) -> bool {
        matches!(
            self.session.state,
            SessionState::Unknown
                | SessionState::Live {
                    activity: Activity::Unknown
                }
        )
    }

    pub fn waited(&self, world: &World, room: u16) -> String {
        let SessionState::Live {
            activity: Activity::Waiting { since, .. },
        } = self.session.state
        else {
            return String::new();
        };
        let (now, clock) = (world.now(), Clock::default());
        let short = words::duration(now.0.saturating_sub(since.0));
        let from = match clock.day_name(since, now) {
            day if day == "today" => clock.time(since),
            day => day,
        };
        let long = format!("{short}, since {from}");
        if width(&long) <= room { long } else { short }
    }

    pub fn terminal(&self) -> Option<&'static str> {
        words::terminal_name(self.session.terminal.as_ref()?)
    }

    pub fn agent_in_terminal(&self) -> String {
        let agent = words::agent_name(self.session.harness);
        match self.terminal() {
            Some(terminal) => format!("{agent} in {terminal}"),
            None => agent.into(),
        }
    }

    pub fn age(&self, world: &World) -> Option<String> {
        let row = world.snapshot.processes.get(self.session.agent)?;
        Some(words::duration(
            world.now().0.saturating_sub(row.started_at.0),
        ))
    }

    pub fn programs<'w>(&self, world: &World<'w>) -> Vec<&'w Process> {
        let rows = self.session.descendants.iter();
        let mut programs: Vec<&Process> = rows
            .filter_map(|key| world.snapshot.processes.get(*key))
            .filter(|process| names::describe(process).kind() != ProcessKind::Shell)
            .collect();
        programs.sort_by_key(|process| std::cmp::Reverse(process.mem.0));
        programs
    }

    pub fn ports(&self) -> Vec<&Port> {
        let reach = |port: &Port| match port.scope {
            BindScope::AllInterfaces => 2,
            BindScope::OneInterface => 1,
            _ => 0,
        };
        let mut ports: Vec<&Port> = Vec::new();
        for port in &self.session.ports {
            match ports.iter_mut().find(|known| known.port == port.port) {
                Some(known) if reach(port) > reach(known) => *known = port,
                Some(_) => {}
                None => ports.push(port),
            }
        }
        ports
    }

    pub fn port_of(&self, process: ProcKey) -> Option<u16> {
        let port = self.session.ports.iter().find(|port| port.owner == process);
        port.map(|port| port.port)
    }

    pub fn started(&self, world: &World) -> String {
        let mut parts: Vec<String> = Vec::new();
        for process in self.programs(world) {
            let title = names::describe(process).into_title().into_owned();
            let part = match self.port_of(process.key) {
                Some(port) => format!("{title} :{port}"),
                None => title,
            };
            if !parts.contains(&part) {
                parts.push(part);
            }
        }
        match parts.as_slice() {
            [] => "No programs of its own".into(),
            [one] => one.clone(),
            [first, second] => format!("{first}, {second}"),
            [first, second, third] => format!("{first}, {second}, {third}"),
            [first, second, rest @ ..] => {
                format!("{first}, {second} and {} more", rest.len())
            }
        }
    }
}

fn branch(session: &Session) -> &str {
    let branch = session
        .repo
        .as_ref()
        .and_then(|repo| repo.branch.as_deref());
    branch.unwrap_or_default()
}

fn apart(session: &Session, same: &[&Session], world: &World) -> String {
    let started = |s: &Session| {
        let row = world.snapshot.processes.get(s.agent)?;
        let ago = world.now().0.saturating_sub(row.started_at.0);
        Some(format!("started {} ago", words::duration(ago)))
    };
    let mine = started(session);
    let shared = same.iter().filter(|s| started(s) == mine).count() > 1;
    let tty = session.terminal.as_ref().and_then(|t| t.tty.as_deref());
    match (mine, tty) {
        (Some(mine), _) if !shared => mine,
        (_, Some(tty)) => format!("in {}", tty.trim_start_matches("/dev/")),
        _ => format!("process {}", session.agent.pid.0),
    }
}

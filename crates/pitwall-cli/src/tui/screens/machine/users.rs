use std::collections::HashMap;
use std::hash::{BuildHasher, RandomState};

use pitwall_core::names::{self, ProcessKind};
use pitwall_core::snapshot::{Os, ProcKey, Process, Session, SessionState, Snapshot};
use pitwall_core::units::{Bytes, Cores, Watts};

use super::super::{View, World, words};
use crate::tui::actions::{self, Action};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Resource {
    Memory,
    Processor,
    Power,
}

pub struct User {
    pub name: String,
    pub kind: String,
    pub open: Action,
    pub leftover: bool,
    cpu: Cores,
    memory: Bytes,
    power: Option<Watts>,
}

impl User {
    pub fn amount(&self, of: Resource) -> f64 {
        match of {
            Resource::Memory => self.memory.0 as f64,
            Resource::Processor => f64::from(self.cpu.0),
            Resource::Power => self.power.map_or(0.0, |watts| f64::from(watts.0)),
        }
    }

    pub fn text(&self, of: Resource, world: &World) -> String {
        match of {
            Resource::Memory => words::memory(self.memory),
            Resource::Processor => world.processor(self.cpu),
            Resource::Power => format!("{:.1} W", self.amount(of)),
        }
    }

    fn add(&mut self, process: &Process) {
        self.cpu.0 += process.cpu.0;
        self.memory.0 += process.mem.0;
        if let Some(watts) = process.power {
            self.power = Some(Watts(self.power.map_or(0.0, |sum| sum.0) + watts.0));
        }
    }
}

pub struct Leftovers {
    pub ask: Action,
    pub count: usize,
    pub memory: Bytes,
    pub from: String,
    keys: Vec<ProcKey>,
}

pub fn leftovers(world: &World) -> Option<Leftovers> {
    let snapshot = world.snapshot;
    let roots: Vec<ProcKey> = snapshot.orphans().iter().map(|p| p.key).collect();
    let plan = actions::plan(world.me, snapshot, &roots).filter(|plan| !plan.live_agent())?;
    let keys = plan.keys();
    let left_some =
        |s: &&Session| is_ended(s) && s.descendants.iter().any(|key| keys.contains(key));
    let sessions = snapshot.sessions.iter().filter(left_some);
    let mut projects: Vec<String> = sessions.map(words::session_name).collect();
    projects.sort();
    projects.dedup();
    Some(Leftovers {
        ask: Action::AskStop(roots),
        count: keys.len(),
        memory: plan.frees(),
        from: match &projects[..] {
            [only] => only.clone(),
            many => format!("{} projects", many.len()),
        },
        keys,
    })
}

pub fn is_ended(session: &Session) -> bool {
    matches!(session.state, SessionState::Ended { .. })
}

fn session_kind(session: &Session, world: &World) -> String {
    let agent = words::agent_name(session.harness);
    let name = words::session_name(session);
    let twin = |other: &Session| other.agent != session.agent && words::session_name(other) == name;
    let branch = session.repo.as_ref().and_then(|repo| repo.branch.as_ref());
    match branch.filter(|_| world.snapshot.sessions.iter().any(twin)) {
        Some(branch) => format!("{agent}, {branch}"),
        None => format!("{agent} session"),
    }
}

#[derive(PartialEq, Eq, Hash)]
enum Group {
    Session(ProcKey),
    Leftovers,
    App(String),
}

struct Named {
    hash: u64,
    name: String,
    kind: &'static str,
}

#[derive(Default)]
pub struct Names {
    hasher: RandomState,
    known: HashMap<ProcKey, Named>,
}

impl Names {
    fn of(&mut self, process: &Process, os: Os) -> &Named {
        let hash = self.hasher.hash_one((&process.exe, &process.args));
        let known = self.known.entry(process.key);
        let known = known.or_insert_with(|| named(process, os, hash));
        if known.hash != hash {
            *known = named(process, os, hash);
        }
        known
    }

    fn forget_ended(&mut self, snapshot: &Snapshot) {
        if self.known.len() > snapshot.processes.rows.len() * 2 {
            self.known
                .retain(|key, _| snapshot.processes.get(*key).is_some());
        }
    }
}

fn named(process: &Process, os: Os, hash: u64) -> Named {
    let app = names::app_name(process);
    let label = names::describe(process);
    Named {
        hash,
        kind: match app {
            Some(_) => "app",
            None => kind(label.kind(), os),
        },
        name: app.unwrap_or_else(|| label.into_title()).into_owned(),
    }
}

pub fn users(world: &World, leftovers: Option<&Leftovers>, names: &mut Names) -> Vec<User> {
    let snapshot = world.snapshot;
    let mut owner = HashMap::new();
    for session in snapshot.sessions.iter().filter(|s| !is_ended(s)) {
        owner.insert(session.agent, session);
        owner.extend(session.descendants.iter().map(|key| (*key, session)));
    }
    let left = leftovers.map_or(&[][..], |left| &left.keys);
    let mut found: HashMap<Group, User> = HashMap::new();
    for process in &snapshot.processes.rows {
        let new = |name, kind: &str, open| User {
            name,
            kind: kind.to_string(),
            open,
            leftover: false,
            cpu: Cores(0.0),
            memory: Bytes(0),
            power: None,
        };
        let session = owner.get(&process.key);
        let user = if let Some(session) = session {
            found
                .entry(Group::Session(session.agent))
                .or_insert_with(|| {
                    new(
                        words::session_name(session),
                        &session_kind(session, world),
                        Action::Session(session.agent),
                    )
                })
        } else if let Some(left) = leftovers.filter(|_| left.contains(&process.key)) {
            found.entry(Group::Leftovers).or_insert_with(|| User {
                leftover: true,
                ..new("Leftovers".into(), &left.from, left.ask.clone())
            })
        } else {
            let Named { name, kind, .. } = names.of(process, snapshot.host.os);
            let user = found
                .entry(Group::App(name.clone()))
                .or_insert_with(|| new(name.clone(), kind, Action::Go(View::Processes)));
            if *kind == "app" {
                user.kind = (*kind).into();
            }
            user
        };
        user.add(process);
    }
    names.forget_ended(snapshot);
    found.into_values().collect()
}

fn kind(kind: ProcessKind, os: Os) -> &'static str {
    match kind {
        ProcessKind::Agent => "agent",
        ProcessKind::DevServer => "dev server",
        ProcessKind::TestRunner => "tests",
        ProcessKind::Build => "build",
        ProcessKind::Mcp => "agent helper",
        ProcessKind::Shell => "terminal",
        ProcessKind::Editor | ProcessKind::Browser | ProcessKind::App => "app",
        ProcessKind::System => match os {
            Os::Macos => "part of macOS",
            Os::Linux | Os::Unknown => "part of the system",
        },
        ProcessKind::Other => "program",
    }
}

pub fn most(users: &[User], of: Resource) -> Vec<&User> {
    let floor = match of {
        Resource::Memory => 1.0,
        Resource::Processor => 0.005,
        Resource::Power => 0.05,
    };
    let mut most: Vec<&User> = users.iter().filter(|u| u.amount(of) >= floor).collect();
    most.sort_by(|a, b| {
        let size = b.amount(of).total_cmp(&a.amount(of));
        size.then_with(|| a.name.cmp(&b.name))
    });
    most
}

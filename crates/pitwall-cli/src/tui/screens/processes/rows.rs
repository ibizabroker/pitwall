use std::cmp::{Ordering, Reverse};
use std::collections::{BTreeSet, HashMap, HashSet};

use pitwall_core::names::{self, ProcessKind, ProcessLabel};
use pitwall_core::snapshot::{Port, ProcKey, Process, Session, SessionState};
use pitwall_core::units::{Bytes, BytesPerSec, Cores, UnixMillis, Watts};

use crate::tui::actions;
use crate::tui::screens::World;
use crate::tui::screens::words::session_name;

const HOLD_MS: u64 = 10_000;

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum RowId {
    One(ProcKey),
    App {
        name: String,
        session: Option<ProcKey>,
        uid: u32,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum By {
    Name,
    Owner,
    Processor,
    Memory,
    Port,
    Power,
    Disk,
    Started,
    Pid,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sort {
    pub by: By,
    pub ascending: bool,
}

impl Sort {
    pub fn first(by: By) -> Self {
        let ascending = matches!(by, By::Name | By::Owner | By::Port | By::Pid);
        Self { by, ascending }
    }

    pub fn press(self, by: By) -> Self {
        if self.by == by {
            Self {
                ascending: !self.ascending,
                ..self
            }
        } else {
            Self::first(by)
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Show {
    #[default]
    All,
    Agents,
    Leftovers,
    Ports,
}

#[derive(Clone, Copy)]
pub enum Owner<'a> {
    Agent(&'a Session),
    Left(&'a Session),
    User,
    OtherAccount,
    System,
}

impl<'a> Owner<'a> {
    fn of(process: &Process, kind: ProcessKind, session: Option<&'a Session>, me: u32) -> Self {
        match session {
            Some(session) if matches!(session.state, SessionState::Ended { .. }) => {
                Self::Left(session)
            }
            Some(session) => Self::Agent(session),
            None if process.uid != me && is_person(process.uid) => Self::OtherAccount,
            None if process.uid != me || kind == ProcessKind::System => Self::System,
            None => Self::User,
        }
    }

    pub fn session(self) -> Option<&'a Session> {
        match self {
            Self::Agent(session) | Self::Left(session) => Some(session),
            _ => None,
        }
    }

    pub fn text(self) -> String {
        match self {
            Self::Agent(session) => session_name(session),
            Self::Left(session) => format!("Left by {}", session_name(session)),
            Self::User => "Not from an agent".into(),
            Self::OtherAccount => "Another account".into(),
            Self::System => "System".into(),
        }
    }
}

fn is_person(uid: u32) -> bool {
    let first = if cfg!(target_os = "macos") { 501 } else { 1000 };
    (first..60_000).contains(&uid)
}

pub struct Item<'a> {
    pub process: &'a Process,
    pub label: ProcessLabel,
    pub owner: Owner<'a>,
    pub ports: Vec<&'a Port>,
    app: Option<String>,
}

impl Item<'_> {
    fn has(&self, find: &str) -> bool {
        if let Some(port) = find.strip_prefix(':') {
            return self.on_port(port);
        }
        let (title, detail) = (self.label.title(), self.label.detail());
        let named = format!("{title} {}", detail.unwrap_or_default());
        let app = self.app.as_deref().unwrap_or_default();
        let owner = match self.owner {
            Owner::User => String::new(),
            owner => owner.text(),
        };
        let texts = [&named, app, &self.process.exe, &owner];
        texts.iter().any(|text| text.to_lowercase().contains(find))
            || self.process.key.pid.0.to_string().starts_with(find)
            || self.on_port(find)
    }

    fn on_port(&self, find: &str) -> bool {
        let mut ports = self.ports.iter();
        ports.any(|port| port.port.to_string().starts_with(find))
    }

    pub fn shown_by(&self, show: Show) -> bool {
        match show {
            Show::All => true,
            Show::Agents => matches!(self.owner, Owner::Agent(_)),
            Show::Leftovers => matches!(self.owner, Owner::Left(_)),
            Show::Ports => !self.ports.is_empty(),
        }
    }
}

pub fn items<'a>(world: &World<'a>, me: u32) -> Vec<Item<'a>> {
    let mut sessions: HashMap<ProcKey, &Session> = HashMap::new();
    let mut ports: HashMap<ProcKey, Vec<&Port>> = HashMap::new();
    for session in world.snapshot.sessions.iter() {
        let keys = session.descendants.iter().chain([&session.agent]);
        sessions.extend(keys.map(|key| (*key, session)));
        for port in &session.ports {
            ports.entry(port.owner).or_default().push(port);
        }
    }
    let rows = &world.snapshot.processes.rows;
    let mut items: Vec<Item> = rows
        .iter()
        .map(|process| {
            let label = names::describe(process);
            let session = sessions.get(&process.key).copied();
            let mut ports = ports.remove(&process.key).unwrap_or_default();
            ports.sort_by_key(|port| port.port);
            Item {
                process,
                owner: Owner::of(process, label.kind(), session, me),
                ports,
                app: names::app_name(process).map(Into::into),
                label,
            }
        })
        .collect();
    let apps: HashSet<String> = items.iter().filter_map(|item| item.app.clone()).collect();
    for item in &mut items {
        let joins = matches!(item.label.kind(), ProcessKind::App | ProcessKind::Other);
        if item.app.is_none() && joins && apps.contains(item.label.title()) {
            item.app = Some(item.label.title().to_string());
        }
        if item.label.kind() == ProcessKind::Shell && item.owner.session().is_some() {
            item.app = Some("Shell commands".into());
        }
    }
    items
}

pub struct Entry<'t, 'a> {
    pub id: RowId,
    pub items: Vec<&'t Item<'a>>,
    pub cpu: Cores,
    pub mem: Bytes,
    pub power: Option<Watts>,
    pub disk: Option<BytesPerSec>,
    pub started: UnixMillis,
}

impl<'t, 'a> Entry<'t, 'a> {
    fn new(id: RowId, mut items: Vec<&'t Item<'a>>) -> Self {
        items.sort_by_key(|item| (item.process.started_at, item.process.key));
        let all = || items.iter().map(|item| item.process);
        let power: Vec<f32> = all().filter_map(|p| Some(p.power?.0)).collect();
        let disk: Vec<u64> = all().filter_map(disk).collect();
        Self {
            id,
            cpu: Cores(all().map(|p| p.cpu.0).sum()),
            mem: Bytes(all().map(|p| p.mem.0).sum()),
            power: (!power.is_empty()).then(|| Watts(power.iter().sum())),
            disk: (!disk.is_empty()).then(|| BytesPerSec(disk.iter().sum())),
            started: items[0].process.started_at,
            items,
        }
    }

    fn one(item: &'t Item<'a>) -> Self {
        Self::new(RowId::One(item.process.key), vec![item])
    }

    pub fn lead(&self) -> &'t Item<'a> {
        self.items[0]
    }

    pub fn is_app(&self) -> bool {
        self.items.len() > 1
    }

    pub fn answers_to(&self, id: &RowId) -> bool {
        self.id == *id || !self.is_app() && RowId::One(self.lead().process.key) == *id
    }

    pub fn name(&self) -> &str {
        match &self.id {
            RowId::App { name, .. } if self.is_app() => name,
            _ => self.lead().label.title(),
        }
    }

    pub fn detail(&self) -> Option<String> {
        if self.is_app() {
            Some(actions::count(self.items.len()))
        } else {
            self.lead().label.detail().map(str::to_owned)
        }
    }

    pub fn port(&self) -> Option<&'a Port> {
        self.items
            .iter()
            .find_map(|item| item.ports.first().copied())
    }

    fn rank(&self, by: By) -> Rank {
        let number = |value: f64| Rank::Number(value);
        match by {
            By::Name => Rank::Text(format!(
                "{} {}",
                self.name().to_lowercase(),
                self.detail().unwrap_or_default()
            )),
            By::Owner => Rank::Text(self.lead().owner.text().to_lowercase()),
            By::Processor => number(f64::from(self.cpu.0)),
            By::Memory => number(self.mem.0 as f64),
            By::Port => self
                .port()
                .map_or(Rank::Missing, |p| number(f64::from(p.port))),
            By::Power => self.power.map_or(Rank::Missing, |w| number(f64::from(w.0))),
            By::Disk => self.disk.map_or(Rank::Missing, |d| number(d.0 as f64)),
            By::Started => number(self.started.0 as f64),
            By::Pid => number(f64::from(self.lead().process.key.pid.0)),
        }
    }
}

fn disk(process: &Process) -> Option<u64> {
    match (process.disk_read, process.disk_write) {
        (None, None) => None,
        (read, write) => Some(read.map_or(0, |r| r.0) + write.map_or(0, |w| w.0)),
    }
}

enum Rank {
    Text(String),
    Number(f64),
    Missing,
}

impl Rank {
    fn compare(&self, other: &Self, ascending: bool) -> Ordering {
        let order = match (self, other) {
            (Self::Text(a), Self::Text(b)) => a.cmp(b),
            (Self::Number(a), Self::Number(b)) => a.total_cmp(b),
            (Self::Missing, Self::Missing) => return Ordering::Equal,
            (Self::Missing, _) => return Ordering::Greater,
            (_, Self::Missing) => return Ordering::Less,
            _ => return Ordering::Equal,
        };
        if ascending { order } else { order.reverse() }
    }
}

fn sorted<'t, 'a>(entries: Vec<Entry<'t, 'a>>, sort: Sort) -> Vec<Entry<'t, 'a>> {
    let mut ranked: Vec<(Rank, Entry)> = entries
        .into_iter()
        .map(|entry| (entry.rank(sort.by), entry))
        .collect();
    ranked.sort_by(|(a, left), (b, right)| {
        let order = a.compare(b, sort.ascending);
        order.then_with(|| left.id.cmp(&right.id))
    });
    ranked.into_iter().map(|(_, entry)| entry).collect()
}

pub fn group<'t, 'a>(items: &'t [Item<'a>]) -> Vec<Entry<'t, 'a>> {
    let mut groups: HashMap<RowId, Vec<&Item>> = HashMap::new();
    for item in items {
        let id = match &item.app {
            Some(name) => RowId::App {
                name: name.clone(),
                session: item.owner.session().map(|session| session.agent),
                uid: item.process.uid,
            },
            None => RowId::One(item.process.key),
        };
        groups.entry(id).or_default().push(item);
    }
    groups
        .into_iter()
        .map(|(id, items)| Entry::new(id, items))
        .collect()
}

pub fn find<'t, 'a>(
    id: &RowId,
    items: &'t [Item<'a>],
    groups: &[Entry<'t, 'a>],
) -> Option<Entry<'t, 'a>> {
    if let Some(entry) = groups.iter().find(|entry| entry.answers_to(id)) {
        return Some(Entry::new(entry.id.clone(), entry.items.clone()));
    }
    let one = |item: &&Item| RowId::One(item.process.key) == *id;
    items.iter().find(one).map(Entry::one)
}

pub struct Query<'q> {
    pub find: &'q str,
    pub show: Show,
    pub sort: Sort,
    pub open: &'q BTreeSet<RowId>,
}

impl Query<'_> {
    pub fn pick<'t, 'a>(&self, groups: Vec<Entry<'t, 'a>>) -> Vec<Entry<'t, 'a>> {
        let find = self.find.trim().to_lowercase();
        let fits = |item: &Item| item.shown_by(self.show) && (find.is_empty() || item.has(&find));
        let mut kept = Vec::new();
        for entry in groups {
            let fitting: Vec<&Item> = entry.items.iter().copied().filter(|i| fits(i)).collect();
            if fitting.len() == entry.items.len() {
                kept.push(entry);
            } else {
                kept.extend(fitting.into_iter().map(Entry::one));
            }
        }
        sorted(kept, self.sort)
    }
}

pub enum Line<'t, 'a> {
    Live {
        entry: Entry<'t, 'a>,
        child: bool,
        open: bool,
    },
    Gone {
        id: RowId,
        name: String,
    },
}

impl Line<'_, '_> {
    pub fn answers_to(&self, id: &RowId) -> bool {
        match self {
            Self::Live { entry, .. } => entry.answers_to(id),
            Self::Gone { id: gone, .. } => gone == id,
        }
    }

    pub fn id(&self) -> &RowId {
        match self {
            Self::Live { entry, .. } => &entry.id,
            Self::Gone { id, .. } => id,
        }
    }
}

#[derive(Default)]
pub struct Hold {
    shown: Vec<(RowId, String)>,
    watched: Option<(RowId, UnixMillis)>,
}

impl Hold {
    pub fn release(&mut self) {
        self.shown.clear();
    }

    pub fn is_pointing(&mut self, watched: Option<&RowId>, now: UnixMillis) -> bool {
        let Some(id) = watched else {
            self.watched = None;
            return false;
        };
        match &self.watched {
            Some((before, since)) if before == id => now.0.saturating_sub(since.0) < HOLD_MS,
            _ => {
                self.watched = Some((id.clone(), now));
                true
            }
        }
    }

    pub fn arrange<'t, 'a>(
        &mut self,
        entries: Vec<Entry<'t, 'a>>,
        query: &Query,
        held: bool,
        gone: Option<&dyn Fn(&RowId) -> bool>,
    ) -> (Vec<Line<'t, 'a>>, bool) {
        let places: HashMap<&RowId, usize> = match held {
            true => (0..).zip(&self.shown).map(|(i, (id, _))| (id, i)).collect(),
            false => HashMap::new(),
        };
        let mut stale = false;
        let mut settle = |entries: Vec<Entry<'t, 'a>>| {
            let mut placed: Vec<(usize, usize, Entry)> = (0..)
                .zip(entries)
                .map(|(i, e)| (*places.get(&e.id).unwrap_or(&usize::MAX), i, e))
                .collect();
            placed.sort_by_key(|(place, natural, _)| (*place, *natural));
            stale |= !placed.is_sorted_by_key(|(_, natural, _)| *natural);
            placed.into_iter().map(|(_, _, entry)| entry)
        };
        let mut lines = Vec::new();
        for entry in settle(entries) {
            let open = entry.is_app() && query.open.contains(&entry.id);
            let inside = if open {
                let ones = entry.items.iter().copied().map(Entry::one).collect();
                sorted(ones, query.sort)
            } else {
                Vec::new()
            };
            lines.push(Line::Live {
                entry,
                child: false,
                open,
            });
            lines.extend(settle(inside).map(|entry| Line::Live {
                entry,
                child: true,
                open: false,
            }));
        }
        if let Some(gone) = gone.filter(|_| held) {
            self.keep_gone(&mut lines, gone);
        }
        self.shown = lines
            .iter()
            .map(|line| match line {
                Line::Live { entry, .. } => (entry.id.clone(), entry.name().to_string()),
                Line::Gone { id, name } => (id.clone(), name.clone()),
            })
            .collect();
        (lines, stale)
    }

    fn keep_gone(&self, lines: &mut Vec<Line>, gone: &dyn Fn(&RowId) -> bool) {
        for (i, (id, name)) in self.shown.iter().enumerate() {
            if !gone(id) {
                continue;
            }
            let mut above = self.shown[..i].iter().rev();
            let after = above.find_map(|(above, _)| lines.iter().position(|l| l.id() == above));
            let at = after.map_or(0, |at| at + 1);
            let (id, name) = (id.clone(), name.clone());
            lines.insert(at, Line::Gone { id, name });
        }
        while matches!(lines.last(), Some(Line::Gone { .. })) {
            lines.pop();
        }
    }
}

pub fn most<'e, 't, 'a>(
    entries: &'e [Entry<'t, 'a>],
    by: By,
    count: usize,
) -> Vec<&'e Entry<'t, 'a>> {
    let mut top: Vec<&Entry> = entries.iter().collect();
    match by {
        By::Memory => top.sort_by_key(|entry| Reverse(entry.mem)),
        _ => top.sort_by(|a, b| b.cpu.0.total_cmp(&a.cpu.0)),
    }
    top.truncate(count);
    top
}

use pitwall_cli::clock::{self, Clock};
use pitwall_core::history::LastSeen;
use pitwall_core::snapshot::{
    Activity, Event, EventKind, Os, PressureLevel, ProcKey, Session, SessionState, Snapshot,
    WaitReason,
};
use pitwall_core::units::UnixMillis;

use super::Msg;
use crate::tui::actions::Action;
use crate::tui::screens::words::{self, limit_news};
use crate::tui::screens::{View, World};
use crate::tui::ui::Tone;

const CLOSED: &str = "A closed session";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    NeedsYou,
    Limits,
    Machine,
    Sessions,
}

impl Kind {
    pub const ALL: [(Kind, &'static str); 4] = [
        (Kind::NeedsYou, "Needs you"),
        (Kind::Limits, "Limits"),
        (Kind::Machine, "Machine"),
        (Kind::Sessions, "Sessions"),
    ];

    pub fn name(self) -> &'static str {
        Self::ALL
            .iter()
            .find(|(kind, _)| *kind == self)
            .map_or("", |(_, name)| name)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Section {
    New,
    Today { part: &'static str, now: bool },
    Day { day: i64, today: i64 },
}

impl Section {
    fn of(new: bool, at: UnixMillis, now: UnixMillis, clock: Clock) -> Self {
        let (then, today) = (clock.local(at), clock.local(now));
        if new {
            Self::New
        } else if then.day == today.day {
            Self::Today {
                part: part(then.hour),
                now: part(then.hour) == part(today.hour),
            }
        } else {
            Self::Day {
                day: then.day,
                today: today.day,
            }
        }
    }

    pub fn title(&self) -> String {
        match self {
            Self::New => "Since you last looked".into(),
            Self::Today { part, now: true } => format!("Earlier this {part}"),
            Self::Today { part, now: false } => format!("This {part}"),
            Self::Day { day, today } if today - day == 1 => "Yesterday".into(),
            Self::Day { day, .. } => format!("{}, {}", clock::weekday(*day), clock::date(*day)),
        }
    }
}

fn part(hour: u8) -> &'static str {
    match hour {
        0..12 => "morning",
        12..17 => "afternoon",
        _ => "evening",
    }
}

pub struct Row {
    pub seq: u64,
    pub at: UnixMillis,
    pub new: bool,
    pub kind: Kind,
    pub section: Section,
    pub time: String,
    pub ago: Option<String>,
    pub who: String,
    pub says: String,
    pub goes: Option<(&'static str, Action)>,
    agent: Option<ProcKey>,
    pub waited: bool,
    pub times: Vec<UnixMillis>,
}

impl Row {
    pub fn open(&self) -> Action {
        Action::Activity(Msg::Open(self.seq))
    }

    pub fn tone(&self) -> Tone {
        if self.kind == Kind::NeedsYou {
            Tone::Flag
        } else {
            Tone::Sky
        }
    }

    fn repeats(&self, other: &Row) -> bool {
        (self.kind, &self.who, &self.says, self.agent)
            == (other.kind, &other.who, &other.says, other.agent)
            && self.section == other.section
    }
}

pub fn rows(world: &World, before: Option<LastSeen>, clock: Clock) -> Vec<Row> {
    let mut rows: Vec<Row> = Vec::new();
    for event in world.snapshot.events.iter().rev() {
        let Some(row) = row(event, world, before, clock) else {
            continue;
        };
        match rows.iter_mut().find(|earlier| earlier.repeats(&row)) {
            Some(earlier) => {
                earlier.seq = row.seq;
                earlier.times.extend(row.times);
            }
            None => rows.push(row),
        }
    }
    for row in rows.iter_mut().filter(|row| row.times.len() > 1) {
        let says = row.says.split(',').next().unwrap_or_default();
        row.says = match row.times.len() {
            2 => format!("{says}, twice"),
            n => format!("{says}, {n} times"),
        };
    }
    rows.sort_by_key(|row| (!row.new, std::cmp::Reverse(row.at)));
    rows
}

fn row(event: &Event, world: &World, before: Option<LastSeen>, clock: Clock) -> Option<Row> {
    let now = world.now();
    let new = before.is_some_and(|before| event.seq > before.seq);
    let same_day = clock.local(event.at).day == clock.local(now).day;
    let time = clock.stamp(event.at);
    let said = say(event, world)?;
    let age = words::duration(now.0.saturating_sub(event.at.0));
    Some(Row {
        seq: event.seq,
        at: event.at,
        new,
        kind: said.kind,
        section: Section::of(new, event.at, now, clock),
        time: if same_day || !new {
            time
        } else {
            let day = clock::weekday(clock.local(event.at).day);
            format!("{} {time}", &day[..3])
        },
        ago: new.then(|| format!("{age} ago")),
        who: said.who,
        says: said.says,
        goes: said.goes,
        agent: said.agent,
        waited: matches!(event.kind, EventKind::SessionWaiting { agent, .. }
            if world.session(agent).is_some()),
        times: vec![event.at],
    })
}

struct Said {
    kind: Kind,
    who: String,
    says: String,
    goes: Option<(&'static str, Action)>,
    agent: Option<ProcKey>,
}

fn say(event: &Event, world: &World) -> Option<Said> {
    let snapshot = world.snapshot;
    let of_session = |agent: ProcKey, says: String| {
        let session = world.session(agent);
        Said {
            kind: Kind::Sessions,
            who: session.map_or(CLOSED.into(), |session| name(session, snapshot)),
            says,
            goes: session.map(|_| ("Open session", Action::Session(agent))),
            agent: Some(agent),
        }
    };
    Some(match &event.kind {
        EventKind::UsageThreshold { .. } | EventKind::UsageRenewed { .. } => {
            let (name, says) = limit_news(&snapshot.usage, &event.kind)?;
            Said {
                kind: Kind::Limits,
                who: name.title(),
                says,
                goes: Some(("Open limits", Action::Go(View::Limits))),
                agent: None,
            }
        }
        EventKind::MemoryPressure { level } => Said {
            kind: Kind::Machine,
            who: "Memory".into(),
            says: match level {
                PressureLevel::Normal => "went back to normal",
                PressureLevel::Warning => "got tight",
                PressureLevel::Critical => "got very tight",
            }
            .into(),
            goes: Some((
                match snapshot.host.os {
                    Os::Macos => "See this Mac",
                    Os::Linux | Os::Unknown => "See this computer",
                },
                Action::Go(View::Machine),
            )),
            agent: None,
        },
        EventKind::SessionWaiting { agent, reason } => {
            if waits_now(event, *agent, *reason, snapshot) {
                Said {
                    kind: Kind::NeedsYou,
                    goes: Some(("Go to it", Action::Jump(*agent))),
                    ..of_session(*agent, waits(*reason).into())
                }
            } else {
                of_session(*agent, waited(*reason).into())
            }
        }
        EventKind::SessionEnded { agent, orphans } => {
            let left = world.session(*agent).map_or(0, |s| s.descendants.len());
            let what = match orphans {
                0 => "ended".into(),
                1 => "ended and left 1 program on".into(),
                n => format!("ended and left {n} programs on"),
            };
            let mut said = of_session(*agent, what);
            if left > 0 {
                said.goes = Some(("Clean up", Action::AskStop(vec![*agent])));
            }
            said
        }
        EventKind::PortExposed { agent, port } => {
            of_session(*agent, format!("opened port {port} to the network"))
        }
        EventKind::Unknown => return None,
    })
}

fn waits_now(event: &Event, agent: ProcKey, reason: WaitReason, snapshot: &Snapshot) -> bool {
    let waiting = snapshot.waiting().into_iter().any(|session| {
        let SessionState::Live {
            activity: Activity::Waiting { reason: now, since },
        } = &session.state
        else {
            return false;
        };
        session.agent == agent && *now == reason && *since <= event.at
    });
    let newest = snapshot.events.iter().rev().find(|other| {
        matches!(&other.kind, EventKind::SessionWaiting { agent: other, .. } if *other == agent)
    });
    waiting && newest.is_some_and(|newest| newest.seq == event.seq)
}

fn waits(reason: WaitReason) -> &'static str {
    match reason {
        WaitReason::Permission => "is asking for permission",
        WaitReason::TurnDone => "finished its turn",
        WaitReason::Unknown => "is waiting for you",
    }
}

fn waited(reason: WaitReason) -> &'static str {
    match reason {
        WaitReason::Permission => "asked for permission",
        WaitReason::TurnDone => "finished its turn",
        WaitReason::Unknown => "waited for you",
    }
}

fn name(session: &Session, snapshot: &Snapshot) -> String {
    let name = words::session_name(session);
    let twins = snapshot
        .sessions
        .iter()
        .filter(|other| words::session_name(other) == name);
    let branch = session.repo.as_ref().and_then(|repo| repo.branch.as_ref());
    match branch.filter(|_| twins.count() > 1) {
        Some(branch) => format!("{name} ({branch})"),
        None => name,
    }
}

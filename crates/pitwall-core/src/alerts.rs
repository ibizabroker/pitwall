use std::collections::{BTreeSet, HashMap};

use crate::snapshot::{
    Activity, BindScope, Event, EventKind, PressureLevel, ProcKey, Session, SessionState, Snapshot,
};
use crate::units::UnixMillis;

pub fn detect(prev: &Snapshot, next: &Snapshot) -> Vec<EventKind> {
    let mut events = Vec::new();
    if let Some(level) = pressure_change(prev, next) {
        events.push(EventKind::MemoryPressure { level });
    }
    let before: HashMap<ProcKey, &Session> = prev
        .sessions
        .iter()
        .map(|session| (session.agent, session))
        .collect();
    let started = UnixMillis(next.taken_at.0.saturating_sub(next.pitwall.uptime_ms));
    for session in next.sessions.iter() {
        session_events(
            before.get(&session.agent).copied(),
            session,
            &prev.events,
            started,
            &mut events,
        );
    }
    events
}

fn pressure_change(prev: &Snapshot, next: &Snapshot) -> Option<PressureLevel> {
    let level = |snapshot: &Snapshot| snapshot.system.memory.as_ref()?.pressure.level();
    let (before, after) = (level(prev), level(next)?);
    match before {
        Some(before) => (before != after).then_some(after),
        None if after == PressureLevel::Normal => None,
        None => {
            let told = prev.events.iter().rev().find_map(|event| match event.kind {
                EventKind::MemoryPressure { level } => Some(level),
                _ => None,
            });
            (told != Some(after)).then_some(after)
        }
    }
}

fn session_events(
    before: Option<&Session>,
    session: &Session,
    told: &[Event],
    started: UnixMillis,
    events: &mut Vec<EventKind>,
) {
    let agent = session.agent;
    let already_told = |is_same: &dyn Fn(&EventKind) -> bool| {
        before.is_none() && told.iter().any(|event| is_same(&event.kind))
    };
    match &session.state {
        SessionState::Live {
            activity: Activity::Waiting { since, reason },
        } => {
            let was_waiting = before.is_some_and(|before| {
                matches!(&before.state, SessionState::Live { activity: Activity::Waiting { since: old, .. } } if old == since)
            });
            if !was_waiting && *since >= started {
                events.push(EventKind::SessionWaiting {
                    agent,
                    reason: *reason,
                });
            }
        }
        SessionState::Ended { .. } => {
            let was_ended =
                before.is_some_and(|before| matches!(before.state, SessionState::Ended { .. }));
            let same = |kind: &EventKind| matches!(kind, EventKind::SessionEnded { agent: ended, .. } if *ended == agent);
            if !was_ended && !already_told(&same) {
                events.push(EventKind::SessionEnded {
                    agent,
                    orphans: u16::try_from(session.descendants.len()).unwrap_or(u16::MAX),
                });
            }
        }
        _ => {}
    }
    let exposed_before = before.map(exposed_ports).unwrap_or_default();
    for port in exposed_ports(session).difference(&exposed_before) {
        let exposed = EventKind::PortExposed { agent, port: *port };
        if !already_told(&|kind| *kind == exposed) {
            events.push(exposed);
        }
    }
}

fn exposed_ports(session: &Session) -> BTreeSet<u16> {
    session
        .ports
        .iter()
        .filter(|port| port.scope == BindScope::AllInterfaces)
        .map(|port| port.port)
        .collect()
}

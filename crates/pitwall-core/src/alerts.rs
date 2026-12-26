use std::collections::{BTreeSet, HashMap};

use crate::limits::{renewed_between, window_begin};
use crate::snapshot::{
    Account, AccountId, Activity, BindScope, Event, EventKind, PressureLevel, ProcKey, Session,
    SessionState, Snapshot, Threshold, UsageWindow, WindowKind,
};
use crate::units::UnixMillis;

const SAME_RENEWAL_MS: u64 = 60_000;

pub fn detect(prev: &Snapshot, next: &Snapshot, thresholds: &[Threshold]) -> Vec<EventKind> {
    let mut events = Vec::new();
    for account in next.usage.iter() {
        for window in &account.windows {
            usage_events(prev, account, window, thresholds, &mut events);
        }
    }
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

pub fn occurred_at(
    kind: &EventKind,
    prev: &Snapshot,
    next: &Snapshot,
    wall: UnixMillis,
) -> UnixMillis {
    let EventKind::UsageRenewed { account, window } = kind else {
        return wall;
    };
    let seen = |snapshot| find_window(snapshot, account, *window);
    seen(prev)
        .zip(seen(next))
        .and_then(|(before, after)| renewed_between(before, after))
        .map_or(wall, |at| at.min(wall))
}

fn find_window<'a>(
    snapshot: &'a Snapshot,
    account: &AccountId,
    kind: WindowKind,
) -> Option<&'a UsageWindow> {
    let account = snapshot.usage.iter().find(|known| known.id == *account)?;
    account.windows.iter().find(|window| window.kind == kind)
}

fn usage_events(
    prev: &Snapshot,
    account: &Account,
    window: &UsageWindow,
    thresholds: &[Threshold],
    events: &mut Vec<EventKind>,
) {
    let before = find_window(prev, &account.id, window.kind);
    let renewed_at = before.and_then(|before| renewed_between(before, window));
    let is_news = renewed_at.is_some_and(|at| !renewal_known(prev, &account.id, window.kind, at));
    if is_news {
        events.push(EventKind::UsageRenewed {
            account: account.id.clone(),
            window: window.kind,
        });
    }

    let Some(used) = window.used() else { return };
    let Some(reached) = Threshold::reached(used, thresholds) else {
        return;
    };
    let shown = before
        .filter(|_| renewed_at.is_none())
        .and_then(UsageWindow::used)
        .and_then(|used| Threshold::reached(used, thresholds));
    let fired = if is_news {
        None
    } else {
        fired_this_period(prev, &account.id, window)
    };
    let announced = shown.into_iter().chain(fired).max_by(by_level);
    if announced.is_none_or(|announced| by_level(&reached, &announced).is_gt()) {
        events.push(EventKind::UsageThreshold {
            account: account.id.clone(),
            window: window.kind,
            threshold: reached,
            used,
        });
    }
}

fn renewal_known(prev: &Snapshot, account: &AccountId, kind: WindowKind, at: UnixMillis) -> bool {
    prev.events.iter().rev().any(|event| {
        matches!(&event.kind, EventKind::UsageRenewed { account: renewed, window }
            if renewed == account && *window == kind)
            && event.at.0.saturating_add(SAME_RENEWAL_MS) >= at.0
    })
}

fn fired_this_period(
    prev: &Snapshot,
    account: &AccountId,
    window: &UsageWindow,
) -> Option<Threshold> {
    let kind = window.kind;
    let begin = window_begin(window);
    prev.events
        .iter()
        .rev()
        .filter(|event| event.at >= begin)
        .map_while(|event| match &event.kind {
            EventKind::UsageRenewed {
                account: renewed,
                window,
            } if renewed == account && *window == kind => None,
            other => Some(other),
        })
        .filter_map(|event| match event {
            EventKind::UsageThreshold {
                account: fired,
                window,
                threshold,
                ..
            } if fired == account && *window == kind => Some(*threshold),
            _ => None,
        })
        .max_by(by_level)
}

fn by_level(a: &Threshold, b: &Threshold) -> std::cmp::Ordering {
    let level = |threshold: &Threshold| threshold.percent().map_or(-1.0, |p| p.get());
    level(a).total_cmp(&level(b))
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

use std::net::IpAddr;
use std::path::PathBuf;
use std::sync::Arc;

use pitwall_core::alerts::detect;
use pitwall_core::snapshot::{
    Activity, Event, EventKind, Harness, Memory, MemoryPressure, Port, PressureLevel, ProcKey,
    Session, SessionState, Snapshot, WaitReason,
};
use pitwall_core::units::{Pid, UnixMillis};

const T0: u64 = 1_800_000_000_000;

fn at(minutes: u64) -> UnixMillis {
    UnixMillis(T0 + minutes * 60_000)
}

fn fixture() -> Snapshot {
    serde_json::from_str(include_str!("fixtures/snapshot-v1.json")).unwrap()
}

fn base() -> Snapshot {
    let mut snapshot = fixture();
    snapshot.sessions = Arc::default();
    snapshot.events = Arc::default();
    snapshot.system.memory = None;
    snapshot
}

fn with_pressure(level: Option<PressureLevel>) -> Snapshot {
    let mut snapshot = base();
    snapshot.system.memory = level.map(|level| Memory {
        pressure: MemoryPressure::Level { level },
        ..fixture().system.memory.unwrap()
    });
    snapshot
}

#[test]
fn memory_pressure_reports_each_change_of_level() {
    use PressureLevel::{Critical, Normal, Warning};
    let cases = [
        (None, Some(Normal), vec![]),
        (None, Some(Warning), vec![Warning]),
        (Some(Normal), Some(Warning), vec![Warning]),
        (Some(Warning), Some(Critical), vec![Critical]),
        (Some(Critical), Some(Normal), vec![Normal]),
        (Some(Warning), Some(Warning), vec![]),
        (Some(Warning), None, vec![]),
    ];
    for (before, after, expected) in cases {
        let expected: Vec<EventKind> = expected
            .into_iter()
            .map(|level| EventKind::MemoryPressure { level })
            .collect();
        let events = detect(&with_pressure(before), &with_pressure(after));
        assert_eq!(events, expected, "{before:?} → {after:?}");
    }
}

fn agent() -> ProcKey {
    ProcKey {
        pid: Pid(4100),
        start: 7,
    }
}

fn waiting(since: u64) -> SessionState {
    SessionState::Live {
        activity: Activity::Waiting {
            since: at(since),
            reason: WaitReason::Permission,
        },
    }
}

fn working() -> SessionState {
    SessionState::Live {
        activity: Activity::Working { since: at(0) },
    }
}

fn ended() -> SessionState {
    SessionState::Ended { ended_at: at(5) }
}

fn with_session(state: Option<SessionState>, ports: &[(u16, &str)]) -> Snapshot {
    let mut snapshot = base();
    let child = ProcKey {
        pid: Pid(4180),
        start: 9,
    };
    snapshot.sessions = Arc::new(
        state
            .into_iter()
            .map(|state| Session {
                agent: agent(),
                harness: Harness::ClaudeCode,
                account: None,
                cwd: PathBuf::from("/home/u/code/shop"),
                repo: None,
                transcript: None,
                reading_transcript: false,
                state,
                descendants: vec![
                    child,
                    ProcKey {
                        pid: Pid(4181),
                        start: 9,
                    },
                ],
                ports: ports
                    .iter()
                    .map(|(port, addr)| Port::new(*port, addr.parse::<IpAddr>().unwrap(), child))
                    .collect(),
                terminal: None,
            })
            .collect(),
    );
    snapshot
}

#[test]
fn sessions_report_waiting_and_ending_once() {
    let waits = EventKind::SessionWaiting {
        agent: agent(),
        reason: WaitReason::Permission,
    };
    let ends = EventKind::SessionEnded {
        agent: agent(),
        orphans: 2,
    };
    let cases = [
        ("starts waiting", Some(working()), waiting(3), Some(&waits)),
        ("first seen waiting", None, waiting(3), Some(&waits)),
        ("still the same wait", Some(waiting(3)), waiting(3), None),
        ("a new wait", Some(waiting(3)), waiting(9), Some(&waits)),
        ("back to work", Some(waiting(3)), working(), None),
        ("ends with orphans", Some(working()), ended(), Some(&ends)),
        ("stays ended", Some(ended()), ended(), None),
    ];
    for (name, before, after, expected) in cases {
        let prev = with_session(before, &[]);
        let next = with_session(Some(after), &[]);
        let events = detect(&prev, &next);
        assert_eq!(events, Vec::from_iter(expected.cloned()), "{name}");
    }
}

#[test]
fn a_wait_that_began_before_pitwall_started_is_not_news() {
    let started_at = |minutes: u64, snapshot: &mut Snapshot| {
        snapshot.taken_at = at(20);
        snapshot.pitwall.uptime_ms = (20 - minutes) * 60_000;
    };
    let mut prev = with_session(Some(working()), &[]);
    let mut next = with_session(Some(waiting(3)), &[]);
    started_at(5, &mut prev);
    started_at(5, &mut next);
    assert_eq!(detect(&prev, &next), Vec::new());

    let mut later = with_session(Some(waiting(9)), &[]);
    started_at(5, &mut later);
    assert_eq!(
        detect(&next, &later),
        vec![EventKind::SessionWaiting {
            agent: agent(),
            reason: WaitReason::Permission,
        }]
    );
}

#[test]
fn a_port_bound_on_every_interface_is_reported_once() {
    let exposed = |port| EventKind::PortExposed {
        agent: agent(),
        port,
    };
    let cases = [
        (
            vec![(3000, "127.0.0.1")],
            vec![
                (3000, "0.0.0.0"),
                (3000, "::"),
                (5173, "0.0.0.0"),
                (8811, "::1"),
            ],
            vec![exposed(3000), exposed(5173)],
        ),
        (
            vec![(3000, "0.0.0.0")],
            vec![(3000, "::"), (5173, "192.168.1.4")],
            vec![],
        ),
    ];
    for (before, after, expected) in cases {
        let prev = with_session(Some(working()), &before);
        let next = with_session(Some(working()), &after);
        assert_eq!(detect(&prev, &next), expected, "{after:?}");
    }
}

#[test]
fn a_restarted_daemon_does_not_repeat_what_an_earlier_one_told() {
    let fixture = fixture();
    let mut open: Session = fixture.sessions[0].clone();
    open.ports = vec![Port {
        scope: pitwall_core::snapshot::BindScope::AllInterfaces,
        ..fixture.sessions[0].ports[0].clone()
    }];
    let mut ended = open.clone();
    ended.agent.pid = Pid(77);
    ended.ports.clear();
    ended.state = SessionState::Ended { ended_at: at(1) };
    let mut next = with_pressure(Some(PressureLevel::Warning));
    next.sessions = Arc::new(vec![open, ended]);

    let mut before = base();
    let told = detect(&before, &next);
    assert_eq!(told.len(), 3, "{told:?}");
    let told = told.into_iter().zip(0..).map(|(kind, seq)| Event {
        seq,
        at: at(0),
        kind,
    });
    before.events = Arc::new(told.collect());
    assert_eq!(detect(&before, &next), []);
}

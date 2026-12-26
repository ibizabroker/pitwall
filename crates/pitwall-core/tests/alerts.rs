use std::net::IpAddr;
use std::path::PathBuf;
use std::sync::Arc;

use pitwall_core::alerts::detect;
use pitwall_core::snapshot::{
    Account, AccountId, Activity, Event, EventKind, Harness, LiveCheckState, Memory,
    MemoryPressure, Port, PressureLevel, ProcKey, Reading, ReadingSource, ResetTime, Session,
    SessionState, Snapshot, Threshold, UsageWindow, WaitReason, WindowKind, WindowState,
};
use pitwall_core::units::{Percent, Pid, UnixMillis};

const T0: u64 = 1_800_000_000_000;
const ALL: [Threshold; 4] = Threshold::ALL;

fn at(minutes: u64) -> UnixMillis {
    UnixMillis(T0 + minutes * 60_000)
}

fn fixture() -> Snapshot {
    serde_json::from_str(include_str!("fixtures/snapshot-v1.json")).unwrap()
}

fn base() -> Snapshot {
    let mut snapshot = fixture();
    snapshot.usage = Arc::default();
    snapshot.sessions = Arc::default();
    snapshot.events = Arc::default();
    snapshot.system.memory = None;
    snapshot
}

fn account() -> AccountId {
    AccountId {
        harness: Harness::ClaudeCode,
        dir: PathBuf::from("/home/u/.claude"),
    }
}

fn known(used: f32, observed: u64, reset: u64) -> Option<WindowState> {
    Some(WindowState::Known {
        reading: Reading {
            used: Percent::new(used),
            resets_at: Some(ResetTime::Reported { at: at(reset) }),
            source: ReadingSource::ClaudeConfigCache,
            observed_at: at(observed),
        },
        pace: None,
        forecast: None,
    })
}

fn renewed() -> Option<WindowState> {
    let Some(WindowState::Known { reading, .. }) = known(80.0, 0, 60) else {
        unreachable!()
    };
    Some(WindowState::Renewed {
        renewed_at: at(60),
        last: reading,
    })
}

fn with_window(state: Option<WindowState>, ring: &[EventKind]) -> Snapshot {
    let mut snapshot = base();
    snapshot.usage = Arc::new(vec![Account {
        id: account(),
        label: "claude".to_owned(),
        email: None,
        plan: None,
        windows: state
            .into_iter()
            .map(|state| UsageWindow {
                kind: WindowKind::ClaudeFiveHour,
                length_s: Some(18_000),
                state,
                history: Vec::new(),
            })
            .collect(),
        extra: None,
        live_check: LiveCheckState::Off,
    }]);
    snapshot.events = Arc::new(
        ring.iter()
            .enumerate()
            .map(|(seq, kind)| Event {
                seq: seq as u64,
                at: at(0),
                kind: kind.clone(),
            })
            .collect(),
    );
    snapshot
}

fn threshold(threshold: Threshold, used: f32) -> EventKind {
    EventKind::UsageThreshold {
        account: account(),
        window: WindowKind::ClaudeFiveHour,
        threshold,
        used: Percent::new(used),
    }
}

fn renewal() -> EventKind {
    EventKind::UsageRenewed {
        account: account(),
        window: WindowKind::ClaudeFiveHour,
    }
}

type Case = (
    &'static str,
    Option<WindowState>,
    Option<WindowState>,
    Vec<EventKind>,
    &'static [Threshold],
    Vec<EventKind>,
);

fn check(cases: Vec<Case>) {
    for (name, before, after, ring, enabled, expected) in cases {
        let prev = with_window(before, &ring);
        let next = with_window(after, &[]);
        assert_eq!(detect(&prev, &next, enabled), expected, "{name}");
    }
}

#[test]
fn a_threshold_fires_when_the_share_first_reaches_it() {
    check(vec![
        (
            "below every threshold",
            None,
            known(40.0, 1, 60),
            vec![],
            &ALL,
            vec![],
        ),
        (
            "first sight above one",
            None,
            known(80.0, 1, 60),
            vec![],
            &ALL,
            vec![threshold(Threshold::P75, 80.0)],
        ),
        (
            "crossing up",
            known(60.0, 0, 60),
            known(80.0, 1, 60),
            vec![],
            &ALL,
            vec![threshold(Threshold::P75, 80.0)],
        ),
        (
            "a jump fires only the most severe",
            known(60.0, 0, 60),
            known(95.0, 1, 60),
            vec![],
            &ALL,
            vec![threshold(Threshold::P90, 95.0)],
        ),
        (
            "still within the same level",
            known(80.0, 0, 60),
            known(85.0, 1, 60),
            vec![],
            &ALL,
            vec![],
        ),
        (
            "a disabled threshold is silent",
            known(60.0, 0, 60),
            known(80.0, 1, 60),
            vec![],
            &[Threshold::P90][..],
            vec![],
        ),
        (
            "one hundred percent",
            known(95.0, 0, 60),
            known(100.0, 1, 60),
            vec![],
            &ALL,
            vec![threshold(Threshold::P100, 100.0)],
        ),
    ]);
}

#[test]
fn a_threshold_fires_again_only_after_its_window_renews() {
    let without_reset = |used, observed| {
        let mut state = known(used, observed, 0);
        if let Some(WindowState::Known { reading, .. }) = &mut state {
            reading.resets_at = None;
        }
        state
    };
    check(vec![
        (
            "a dip under a level and back does not refire",
            known(74.8, 0, 60),
            known(75.3, 1, 60),
            vec![threshold(Threshold::P75, 75.2)],
            &ALL,
            vec![],
        ),
        (
            "an older period's event does not hold it back",
            known(60.0, 0, 60),
            known(80.0, 1, 60),
            vec![threshold(Threshold::P90, 95.0), renewal()],
            &ALL,
            vec![threshold(Threshold::P75, 80.0)],
        ),
        (
            "the window lapses",
            known(80.0, 0, 60),
            renewed(),
            vec![],
            &ALL,
            vec![renewal()],
        ),
        (
            "a renewed window is seen again",
            renewed(),
            known(60.0, 70, 360),
            vec![renewal()],
            &ALL,
            vec![threshold(Threshold::P50, 60.0)],
        ),
        (
            "a reading after the reset time",
            known(80.0, 0, 60),
            known(55.0, 61, 360),
            vec![threshold(Threshold::P75, 80.0)],
            &ALL,
            vec![renewal(), threshold(Threshold::P50, 55.0)],
        ),
        (
            "no reset time, and the next reading is six hours later",
            without_reset(55.0, 20),
            without_reset(56.0, 380),
            vec![threshold(Threshold::P50, 55.0)],
            &ALL,
            vec![renewal(), threshold(Threshold::P50, 56.0)],
        ),
    ]);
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
        let events = detect(
            &with_pressure(before),
            &with_pressure(after),
            &Threshold::ALL,
        );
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
        let events = detect(&prev, &next, &ALL);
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
    assert_eq!(detect(&prev, &next, &ALL), Vec::new());

    let mut later = with_session(Some(waiting(9)), &[]);
    started_at(5, &mut later);
    assert_eq!(
        detect(&next, &later, &ALL),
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
        assert_eq!(detect(&prev, &next, &ALL), expected, "{after:?}");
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
    let told = detect(&before, &next, &ALL);
    assert_eq!(told.len(), 3, "{told:?}");
    before.events = with_window(None, &told).events;
    assert_eq!(detect(&before, &next, &ALL), []);
}

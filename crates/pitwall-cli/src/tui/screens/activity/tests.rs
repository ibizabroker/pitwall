use pitwall_core::Snapshot;
use pitwall_core::snapshot::{
    AccountId, Activity as Doing, Event, EventKind, PressureLevel, ProcKey, SessionState,
    Threshold, WaitReason, WindowKind,
};
use pitwall_core::units::{Percent, UnixMillis};

use super::*;
use crate::config::Config;
use crate::tui::History;
use crate::tui::errands::Stage;
use crate::tui::screens::View;
use crate::tui::screens::testing::{fixture, sweep};
use crate::tui::ui::Size;
use crate::tui::ui::testing::Bench;

const MINUTE: u64 = 60_000;
const HOUR: u64 = 60 * MINUTE;
const NOW: u64 = 1_797_259_320_000;

struct Scene {
    snapshot: Snapshot,
    state: State,
}

fn scene(events: &[(u64, EventKind)]) -> Scene {
    let mut snapshot = fixture();
    snapshot.taken_at = UnixMillis(NOW);
    let events = events.iter().zip(1..).map(|((ago, kind), seq)| Event {
        seq,
        at: UnixMillis(NOW - ago * MINUTE),
        kind: kind.clone(),
    });
    snapshot.events = events.collect::<Vec<_>>().into();
    let mut sessions = snapshot.sessions.to_vec();
    for session in &mut sessions {
        if let SessionState::Live {
            activity: Doing::Waiting { since, .. },
        } = &mut session.state
        {
            *since = UnixMillis(NOW - HOUR);
        }
    }
    snapshot.sessions = sessions.into();
    let state = State {
        clock: Clock(|_| 0),
        ..State::default()
    };
    Scene { snapshot, state }
}

impl Scene {
    fn seen(mut self, seq: u64, minutes_ago: u64) -> Self {
        self.state.before = Some(LastSeen {
            seq,
            at: UnixMillis(NOW - minutes_ago * MINUTE),
        });
        self
    }

    fn on<T>(&mut self, run: impl FnOnce(&mut State, &World) -> T) -> T {
        let world = World {
            snapshot: &self.snapshot,
            history: &History::default(),
            config: &Config::default(),
            me: 501,
        };
        run(&mut self.state, &world)
    }

    fn send(&mut self, msg: Msg) -> Option<Action> {
        self.on(|state, world| update(state, msg, world))
    }

    fn bench(&mut self, width: u16, height: u16) -> Bench {
        let mut bench = Bench::new(width, height.max(64));
        self.draw(&mut bench, width, height);
        bench
    }

    fn draw(&mut self, bench: &mut Bench, width: u16, height: u16) {
        let area = Rect::new(0, 0, width, height);
        self.on(|state, world| {
            bench.draw(Size::of(width + 4, height + 5), |ui| {
                draw(ui, area, state, world)
            });
        });
    }

    fn reads(&mut self) -> Vec<String> {
        let lines = self.bench(128, 60).lines();
        let squeeze = |line: &String| line.split_whitespace().collect::<Vec<_>>().join(" ");
        lines
            .iter()
            .map(squeeze)
            .filter(|line| !line.is_empty())
            .collect()
    }
}

fn agent(at: usize) -> ProcKey {
    fixture().sessions[at].agent
}

fn gone() -> ProcKey {
    ProcKey {
        start: 7,
        ..agent(0)
    }
}

fn waiting(agent: ProcKey, reason: WaitReason) -> EventKind {
    EventKind::SessionWaiting { agent, reason }
}

fn memory(level: PressureLevel) -> EventKind {
    EventKind::MemoryPressure { level }
}

fn claude() -> AccountId {
    fixture().usage[0].id.clone()
}

fn passed(threshold: Threshold) -> EventKind {
    EventKind::UsageThreshold {
        account: claude(),
        window: WindowKind::ClaudeFiveHour,
        threshold,
        used: Percent::new(80.0),
    }
}

#[track_caller]
fn assert_line(lines: &[String], wanted: &str) {
    let found = lines.iter().any(|line| line.contains(wanted));
    assert!(found, "no {wanted:?} in:\n{}", lines.join("\n"));
}

#[test]
fn fits_every_size() {
    sweep(|ui, area, world| draw(ui, area, &State::default(), world));
    let seen = State {
        before: Some(LastSeen {
            seq: 103,
            at: UnixMillis(0),
        }),
        ..State::default()
    };
    sweep(|ui, area, world| draw(ui, area, &seen, world));
}

#[test]
fn new_things_come_first_and_the_rest_is_grouped_by_day() {
    let mut scene = scene(&[
        (3 * 24 * 60, passed(Threshold::P50)),
        (24 * 60, memory(PressureLevel::Critical)),
        (4 * 60, memory(PressureLevel::Normal)),
        (60, passed(Threshold::P75)),
        (18, memory(PressureLevel::Warning)),
        (4, waiting(agent(2), WaitReason::Permission)),
    ])
    .seen(4, 22);
    let lines = scene.reads();
    assert_line(&lines, "2 new things since you last looked");
    assert_line(&lines, "You last looked at 2:20 PM.");
    assert_line(&lines, "One of them is an agent waiting for you.");
    let at = |wanted: &str| {
        let found = lines.iter().position(|line| line.contains(wanted));
        found.unwrap_or_else(|| panic!("no {wanted:?} in:\n{}", lines.join("\n")))
    };
    let order = [
        "Since you last looked",
        "● New 2:38 PM",
        "Memory got tight 18 min ago",
        "Earlier this afternoon",
        "1:42 PM Claude 5 hours passed 75% used",
        "This morning",
        "10:42 AM Memory went back to normal",
        "Yesterday",
        "Memory got very tight",
        "Friday, Dec 11",
        "passed 50% used",
    ];
    let places: Vec<usize> = order.into_iter().map(at).collect();
    assert!(places.is_sorted(), "{places:?} in:\n{}", lines.join("\n"));
}

#[test]
fn a_click_on_a_row_goes_where_it_says() {
    let ended = EventKind::SessionEnded {
        agent: agent(3),
        orphans: 1,
    };
    let port = EventKind::PortExposed {
        agent: agent(0),
        port: 5173,
    };
    let mut scene = scene(&[
        (50, passed(Threshold::P90)),
        (40, memory(PressureLevel::Warning)),
        (30, ended),
        (20, port),
        (10, waiting(agent(2), WaitReason::Permission)),
    ]);
    let lines = scene.reads();
    for label in [
        "Open limits",
        "See this Mac",
        "Clean up",
        "Open session",
        "Go to it",
    ] {
        assert_line(&lines, label);
    }
    let goes: Vec<_> = (1..=5).map(|seq| scene.send(Msg::Open(seq))).collect();
    let wanted = [
        Action::Go(View::Limits),
        Action::Go(View::Machine),
        Action::AskStop(vec![agent(3)]),
        Action::Session(agent(0)),
        Action::Jump(agent(2)),
    ];
    assert_eq!(goes, wanted.map(Some));
}

#[test]
fn the_row_that_was_clicked_says_that_pitwall_is_on_its_way() {
    let mut scene = scene(&[(10, waiting(agent(2), WaitReason::Permission))]);
    for (stage, label) in [(Stage::Busy, "Going…"), (Stage::Failed, "Go to it")] {
        scene.send(Msg::Told(News {
            about: About::Jump(agent(2)),
            stage,
            said: String::new(),
        }));
        assert_line(&scene.reads(), label);
    }
}

#[test]
fn a_row_about_a_session_that_is_gone_has_no_link() {
    let mut scene = scene(&[
        (9, waiting(gone(), WaitReason::TurnDone)),
        (
            5,
            EventKind::PortExposed {
                agent: gone(),
                port: 80,
            },
        ),
    ]);
    let lines = scene.reads();
    assert_line(&lines, "A closed session finished its turn");
    assert_line(&lines, "A closed session opened port 80 to the network");
    assert!(!lines.iter().any(|line| line.contains("Open session")));
    let bench = scene.bench(128, 60);
    let rows = |action: &&&Action| matches!(action, Action::Activity(Msg::Open(_)));
    assert_eq!(bench.hits.order().iter().filter(rows).count(), 0);
    assert_eq!(scene.send(Msg::Open(1)), None);
}

#[test]
fn an_agent_that_no_longer_waits_does_not_need_you() {
    let events = [
        (30, waiting(agent(2), WaitReason::Permission)),
        (10, waiting(agent(2), WaitReason::Permission)),
    ];
    let mut scene = scene(&events);
    let lines = scene.reads();
    assert_line(&lines, "is asking for permission");
    assert_line(&lines, "asked for permission");
    assert_line(&lines, "Needs you 1");
    let ask = scene.snapshot.events[1].clone();
    let early = Event {
        at: UnixMillis(NOW - 2 * HOUR),
        ..ask
    };
    let events = std::mem::replace(&mut scene.snapshot.events, vec![early].into());
    assert_line(&scene.reads(), "asked for permission");
    scene.snapshot.events = events;
    let mut sessions = scene.snapshot.sessions.to_vec();
    sessions[2].state = SessionState::Live {
        activity: Doing::Working {
            since: UnixMillis(NOW),
        },
    };
    scene.snapshot.sessions = sessions.into();
    let lines = scene.reads();
    assert_line(&lines, "asked for permission, twice");
    assert!(!lines.iter().any(|line| line.contains("Needs you")));
}

#[test]
fn a_filter_shows_one_kind_and_repeats_share_a_row() {
    let mut events = vec![(200, passed(Threshold::P50))];
    for i in 0..5 {
        events.push((100 - 2 * i, memory(PressureLevel::Warning)));
        events.push((99 - 2 * i, memory(PressureLevel::Normal)));
    }
    let mut scene = scene(&events);
    let lines = scene.reads();
    assert_line(&lines, "11 things happened in the last 7 days");
    assert_line(&lines, "All 11 Limits 1 Machine 10");
    assert_line(&lines, "Memory got tight, 5 times");
    let first = Some(Action::Go(View::Machine));
    assert_eq!(scene.send(Msg::Open(2)), first, "named by its first event");
    assert_eq!(scene.send(Msg::Only(Some(Kind::Limits))), None);
    let lines = scene.reads();
    assert_line(&lines, "passed 50% used");
    assert!(!lines.iter().any(|line| line.contains("Memory")));
}

#[test]
fn the_time_of_the_last_look_never_contradicts_the_list() {
    let renewed = EventKind::UsageRenewed {
        account: claude(),
        window: WindowKind::ClaudeFiveHour,
    };
    let mut scene = scene(&[(90, renewed)]).seen(0, 22);
    let lines = scene.reads();
    assert_line(&lines, "1 new thing since you last looked");
    assert!(!lines.iter().any(|line| line.contains("You last looked")));
    scene.state.before = Some(LastSeen {
        seq: 1,
        at: UnixMillis(NOW + HOUR),
    });
    let lines = scene.reads();
    assert_line(&lines, "Nothing new since you last looked");
    assert!(!lines.iter().any(|line| line.contains("You last looked")));
}

#[test]
fn a_row_stays_new_while_the_tab_is_open_and_not_after() {
    let dir = tempfile::tempdir().unwrap();
    let store = dir.path().join("state");
    let now = UnixMillis::now();
    let marker = || history::last_seen_in(&store, now).map(|seen| seen.seq);
    let mut scene = scene(&[(30, memory(PressureLevel::Warning))]);
    scene.state.store = Some(store.clone());
    scene.send(Msg::Shown);
    scene.reads();
    assert_eq!(
        marker(),
        None,
        "only the shell knows whether the user could see it"
    );
    scene.send(Msg::Seen);
    assert_eq!(marker(), Some(1));

    scene.send(Msg::Shown);
    let mut events = scene.snapshot.events.to_vec();
    events.push(Event {
        seq: 2,
        at: UnixMillis(NOW),
        kind: memory(PressureLevel::Normal),
    });
    scene.snapshot.events = events.into();
    scene.send(Msg::Seen);
    assert_eq!(marker(), Some(2));
    assert_line(&scene.reads(), "1 new thing since you last looked");
    scene.send(Msg::Shown);
    assert_line(&scene.reads(), "Nothing new since you last looked");
}

#[test]
fn a_long_list_scrolls_by_wheel_and_follows_the_keyboard() {
    let events: Vec<_> = (0..60)
        .map(|i| {
            let port = 3000 + i;
            (
                i as u64,
                EventKind::PortExposed {
                    agent: agent(0),
                    port,
                },
            )
        })
        .collect();
    let mut scene = scene(&events);
    let mut bench = scene.bench(100, 24);
    assert!(bench.text().contains("port 3000 ") && !bench.text().contains("port 3040 "));
    bench.memory.wheel(LIST, 30);
    scene.draw(&mut bench, 100, 24);
    assert!(!bench.text().contains("port 3000 "));
    bench.pointer.focus = Some(Action::Activity(Msg::Open(51)));
    bench.memory.reveal = true;
    scene.draw(&mut bench, 100, 24);
    assert!(bench.text().contains("port 3050 "));
    bench.memory.wheel(LIST, 300);
    scene.draw(&mut bench, 100, 24);
    assert!(bench.text().contains("port 3059 "));
}

#[test]
fn closed_sessions_are_not_taken_for_one() {
    let other = ProcKey { start: 8, ..gone() };
    let mut scene = scene(&[
        (9, waiting(gone(), WaitReason::TurnDone)),
        (8, waiting(other, WaitReason::TurnDone)),
        (7, waiting(other, WaitReason::TurnDone)),
    ]);
    let lines = scene.bench(200, 60).lines();
    let closed = lines
        .iter()
        .filter(|line| line.contains("A closed session"));
    assert_eq!(closed.count(), 2, "{}", lines.join("\n"));
}

#[test]
fn a_sentence_keeps_its_end_at_every_width() {
    let port = EventKind::PortExposed {
        agent: agent(0),
        port: 5173,
    };
    let mut scene = scene(&[(4, port)]).seen(0, 30);
    for width in 40..=200 {
        let text = scene.bench(width, 40).text();
        assert!(text.contains("5173 to the network"), "{width}:\n{text}");
    }
}

#[test]
fn the_week_counts_the_day_it_began_in() {
    let mut scene = scene(&[(7 * 24 * 60 - 30, memory(PressureLevel::Warning))]);
    assert!(scene.bench(200, 60).text().contains("Dec 7"));
}

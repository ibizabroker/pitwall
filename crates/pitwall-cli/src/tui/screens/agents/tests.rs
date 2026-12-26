use std::sync::Arc;

use pitwall_core::Snapshot;
use pitwall_core::snapshot::{Activity, BindScope, Session, SessionState, WaitReason};
use pitwall_core::units::{Pid, UnixMillis, Usd};

use super::*;
use crate::tui::History;
use crate::tui::screens::testing::{config, fixture, sweep};
use crate::tui::ui::Size;
use crate::tui::ui::testing::{self, Bench};

const MIN: u64 = 60_000;

fn with<T>(snapshot: &Snapshot, test: impl FnOnce(&World) -> T) -> T {
    test(&World {
        snapshot,
        history: &History::default(),
        config: &config(),
        me: 501,
    })
}

fn seen(snapshot: &Snapshot, width: u16, height: u16) -> Bench {
    let shell_margin = if width < 80 { 1 } else { 2 };
    let room = width - 2 * shell_margin;
    let mut bench = Bench::new(room, height.max(64));
    let view = Rect::new(0, 0, room, height - 5);
    let size = Size::of(width, height);
    with(snapshot, |world| {
        bench.draw(size, |ui| draw(ui, view, world))
    });
    bench
}

fn sessions(snapshot: &mut Snapshot) -> &mut Vec<Session> {
    Arc::make_mut(&mut snapshot.sessions)
}

fn key(snapshot: &Snapshot, pid: u32) -> ProcKey {
    let agents = snapshot.sessions.iter().map(|s| s.agent);
    let mut keys = agents.chain(snapshot.processes.rows.iter().map(|row| row.key));
    keys.find(|key| key.pid == Pid(pid))
        .expect("the fixture has it")
}

fn crowd(count: u32) -> Snapshot {
    let mut snapshot = fixture();
    let now = snapshot.taken_at.0;
    let model = snapshot.sessions[1].clone();
    let waiting = |i: u32| {
        let mut session = model.clone();
        session.agent.pid = Pid(10_000 + i);
        session.repo = None;
        session.cwd = format!("/Users/dev/code/project-{i}").into();
        session.state = SessionState::Live {
            activity: Activity::Waiting {
                since: UnixMillis(now - u64::from(i + 1) * MIN),
                reason: WaitReason::Permission,
            },
        };
        session
    };
    *sessions(&mut snapshot) = (0..count).map(waiting).collect();
    snapshot
}

fn everyone(snapshot: &mut Snapshot, activity: Activity) {
    for session in sessions(snapshot).iter_mut() {
        session.transcript = None;
        session.state = SessionState::Live {
            activity: activity.clone(),
        };
    }
}

#[test]
fn fits_every_size() {
    sweep(draw);
    let crowd = crowd(30);
    let mut leftovers = fixture();
    sessions(&mut leftovers).retain(|s| matches!(s.state, SessionState::Ended { .. }));
    let mut nothing = fixture();
    sessions(&mut nothing).clear();
    for snapshot in [crowd, leftovers, nothing] {
        with(&snapshot, |world| {
            testing::sweep(testing::Kind::Page, |ui, area| draw(ui, area, world));
        });
    }
}

#[test]
fn the_longest_wait_comes_first() {
    let text = seen(&fixture(), 132, 40).text();
    assert!(text.contains("2 agents need you"));
    let at = |what: &str| {
        text.find(what)
            .unwrap_or_else(|| panic!("no {what:?}:\n{text}"))
    };
    assert!(at("● pitwall") < at("● infra"), "10 min before 1 min");
    assert!(at("● infra") < at("● shop"), "nobody waits for shop");
}

#[test]
fn a_whole_row_goes_to_the_terminal() {
    let snapshot = fixture();
    let bench = seen(&snapshot, 132, 40);
    let row = bench
        .lines()
        .iter()
        .position(|line| line.contains("● shop"));
    let y = u16::try_from(row.expect("a running row")).unwrap();
    let shop = go_to(key(&snapshot, 4100));
    for x in [2, 60, 125] {
        assert_eq!(bench.hits.at(x, y).map(|t| &t.action), Some(&shop));
    }
}

#[test]
fn every_agent_is_reachable_when_the_list_does_not_fit() {
    let snapshot = crowd(30);
    for (width, height) in [(208, 72), (132, 40), (56, 40)] {
        let bench = seen(&snapshot, width, height);
        for session in snapshot.sessions.iter() {
            assert!(bench.hits.order().contains(&&go_to(session.agent)));
        }
    }
}

#[test]
fn two_sessions_in_the_same_folder_and_branch_can_be_told_apart() {
    let mut snapshot = fixture();
    let repo = sessions(&mut snapshot)[0].repo.as_mut();
    repo.expect("the fixture has it").root = "/Users/dev/code/customer-dashboard".into();
    let mut twin = snapshot.sessions[0].clone();
    twin.agent = key(&snapshot, 4180);
    twin.descendants.clear();
    sessions(&mut snapshot).push(twin);
    let now = snapshot.taken_at.0;
    for row in &mut snapshot.processes.rows {
        let hours = if row.key.pid == Pid(4180) { 9 } else { 3 };
        row.started_at = UnixMillis(now - hours * 60 * MIN);
    }
    for (width, height) in [(208, 72), (132, 40), (80, 24), (56, 40)] {
        let text = seen(&snapshot, width, height).text();
        for age in ["started 3 h ago", "started 9 h ago"] {
            assert!(text.contains(age), "{width}x{height}:\n{text}");
        }
    }
}

#[test]
fn an_unknown_state_is_never_told_as_nobody_needs_you() {
    let mut snapshot = fixture();
    everyone(&mut snapshot, Activity::Unknown);
    let title = |snapshot: &Snapshot| seen(snapshot, 132, 40).lines()[0].clone();
    snapshot.pitwall.uptime_ms = 5_000;
    assert!(title(&snapshot).starts_with("Checking on 4 agents…"));
    snapshot.pitwall.uptime_ms = 60 * MIN;
    assert!(title(&snapshot).starts_with("4 agents are running"));
    assert!(title(&snapshot).contains("4 not sure yet"));
    let since = snapshot.taken_at;
    let quiet = fixture().sessions[0].transcript.clone();
    for session in sessions(&mut snapshot).iter_mut() {
        session.transcript = quiet.clone();
        let transcript = session.transcript.as_mut().unwrap();
        transcript.last_write = UnixMillis(since.0 - 120 * MIN);
    }
    assert!(title(&snapshot).starts_with("4 agents are running"));
    assert!(title(&snapshot).contains("4 quiet"));
    everyone(&mut snapshot, Activity::Working { since });
    assert!(title(&snapshot).starts_with("No agent needs you"));
}

#[test]
fn the_headline_says_today_only_when_it_is_todays_cost() {
    let mut snapshot = fixture();
    sessions(&mut snapshot).truncate(1);
    let text = seen(&snapshot, 132, 40).text();
    assert!(text.contains("Cost today is about $1.48"), "{text}");

    let mut undated = snapshot.sessions[0].clone();
    undated.agent.pid = Pid(9_999);
    undated.transcript.as_mut().unwrap().today = None;
    sessions(&mut snapshot).push(undated);
    let text = seen(&snapshot, 132, 40).text();
    assert!(text.contains("Cost so far is about $6.82"), "{text}");

    sessions(&mut snapshot)[0]
        .transcript
        .as_mut()
        .unwrap()
        .unpriced = vec!["new-model".into()];
    let text = seen(&snapshot, 132, 40).text();
    assert!(text.contains("Cost so far is at least $6.82"), "{text}");
}

#[test]
fn the_headline_never_shows_an_unfinished_sum_as_the_whole() {
    let mut snapshot = fixture();
    sessions(&mut snapshot).truncate(1);
    let mut unknown = snapshot.sessions[0].clone();
    unknown.agent.pid = Pid(9_999);
    unknown.transcript = None;
    sessions(&mut snapshot).push(unknown);
    let text = seen(&snapshot, 132, 40).text();
    let left_out = "Cost today is at least $1.48, an estimate";
    assert!(text.contains(left_out), "{text}");

    sessions(&mut snapshot).truncate(1);
    sessions(&mut snapshot)[0].reading_transcript = true;
    let text = seen(&snapshot, 132, 40).text();
    let so_far = "Cost today is at least $1.48, still adding up";
    assert!(text.contains(so_far), "{text}");

    let transcript = sessions(&mut snapshot)[0].transcript.as_mut().unwrap();
    let today = transcript.today.as_mut().unwrap();
    today.cost.as_mut().unwrap().usd = Usd(0);
    for (width, height) in [(208, 72), (132, 40), (80, 24)] {
        let text = seen(&snapshot, width, height).text();
        assert!(!text.contains("$0.00"), "{text}");
        assert!(text.contains("cost is still adding up"), "{text}");
    }
    sessions(&mut snapshot)[0].reading_transcript = false;
    let text = seen(&snapshot, 132, 40).text();
    assert!(text.contains("$0.00 today"), "{text}");
    assert!(!text.to_lowercase().contains("adding up"), "{text}");
}

#[test]
fn sessions_that_differ_only_by_branch_show_it_even_in_a_narrow_window() {
    let mut snapshot = crowd(8);
    let repo = fixture().sessions[0].repo.clone();
    for (i, session) in sessions(&mut snapshot).iter_mut().enumerate() {
        session.repo = repo.clone();
        let repo = session.repo.as_mut().unwrap();
        repo.root = "/Users/dev/code/customer-dashboard".into();
        repo.branch = Some(format!("feature-{i}"));
    }
    for (width, height) in [(80, 24), (56, 40)] {
        let text = seen(&snapshot, width, height).text();
        for branch in ["feature-7", "feature-5", "feature-4"] {
            assert!(text.contains(branch), "{width}x{height}:\n{text}");
        }
    }
}

#[test]
fn a_port_open_on_two_addresses_counts_once_with_its_widest_reach() {
    let mut snapshot = fixture();
    let session = &mut sessions(&mut snapshot)[0];
    let mut port = session.ports[0].clone();
    port.addr = "0.0.0.0".parse().unwrap();
    port.scope = BindScope::AllInterfaces;
    let number = port.port;
    session.ports.truncate(1);
    session.ports.push(port);
    with(&snapshot, |world| {
        let agents = Agents::of(world);
        let who = agents.all().find(|who| who.name == "shop").unwrap();
        let ports: Vec<_> = who.ports().iter().map(|p| (p.port, p.scope)).collect();
        assert_eq!(ports, [(number, BindScope::AllInterfaces)]);
    });
}

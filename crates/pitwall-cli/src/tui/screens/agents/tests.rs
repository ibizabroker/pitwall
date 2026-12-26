use std::sync::Arc;

use pitwall_core::Snapshot;
use pitwall_core::snapshot::{Activity, BindScope, Session, SessionState, WaitReason};
use pitwall_core::units::{Pid, Usd};

use super::*;
use crate::tui::History;
use crate::tui::errands::Stage;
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

fn seen(snapshot: &Snapshot, state: &State, width: u16, height: u16) -> Bench {
    let shell_margin = if width < 80 { 1 } else { 2 };
    let room = width - 2 * shell_margin;
    let mut bench = Bench::new(room, height.max(64));
    let view = Rect::new(0, 0, room, height - 5);
    let size = Size::of(width, height);
    with(snapshot, |world| {
        bench.draw(size, |ui| draw(ui, view, state, world))
    });
    bench
}

fn at_first(snapshot: &Snapshot, width: u16, height: u16) -> Bench {
    seen(snapshot, &State::default(), width, height)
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
    sweep(|ui, area, world| draw(ui, area, &State::default(), world));
    let crowd = crowd(30);
    let state = State {
        jumped: Some(Jumped {
            agent: crowd.sessions[29].agent,
            said: "Brought its app to the front. ".repeat(8),
            busy: false,
            at: crowd.taken_at,
        }),
        ..State::default()
    };
    let mut leftovers = fixture();
    sessions(&mut leftovers).retain(|s| matches!(s.state, SessionState::Ended { .. }));
    let mut nothing = fixture();
    sessions(&mut nothing).clear();
    for snapshot in [crowd, leftovers, nothing] {
        with(&snapshot, |world| {
            testing::sweep(testing::Kind::Page, |ui, area| {
                draw(ui, area, &state, world)
            });
        });
    }
}

#[test]
fn the_longest_wait_comes_first_and_running_does_not_repeat_it() {
    let text = at_first(&fixture(), 132, 40).text();
    assert!(text.contains("2 agents need you"));
    let at = |what: &str| {
        text.find(what)
            .unwrap_or_else(|| panic!("no {what:?}:\n{text}"))
    };
    assert!(at("pitwall main") < at("infra"), "10 min before 1 min");
    let running = &text[at("Running")..at("Leftovers")];
    assert!(running.contains("shop") && running.contains("Working"));
    assert!(!running.contains("infra") && !running.contains("Finished its turn"));
}

#[test]
fn a_card_offers_its_terminal_and_its_details_and_a_whole_row_opens_its_session() {
    let snapshot = fixture();
    let bench = at_first(&snapshot, 132, 40);
    for pid in [4700, 5200] {
        let agent = key(&snapshot, pid);
        assert!(bench.hits.order().contains(&&go_to(agent)));
        assert!(bench.hits.order().contains(&&Action::Session(agent)));
    }
    let row = bench
        .lines()
        .iter()
        .position(|line| line.contains("● shop"));
    let y = u16::try_from(row.expect("a running row")).unwrap();
    let shop = Action::Session(key(&snapshot, 4100));
    for x in [2, 60, 125] {
        assert_eq!(bench.hits.at(x, y).map(|t| &t.action), Some(&shop));
    }
}

#[test]
fn every_waiting_agent_is_reachable_when_the_cards_do_not_fit() {
    let snapshot = crowd(30);
    for (width, height) in [(208, 72), (132, 40), (56, 40)] {
        let bench = at_first(&snapshot, width, height);
        let text = bench.text();
        let cards = text.matches("Asking for permission").count();
        let more = text.split(" more are waiting").next().unwrap();
        let more = more.split_whitespace().last().unwrap().parse::<usize>();
        let more = more.unwrap_or_else(|_| panic!("{width}x{height}:\n{text}"));
        assert!(more < 30 && more + cards >= 30);
        for session in snapshot.sessions.iter() {
            let details = Action::Session(session.agent);
            assert!(bench.hits.order().contains(&&details));
        }
    }
}

#[test]
fn clean_up_asks_about_every_leftover() {
    let snapshot = fixture();
    let bench = at_first(&snapshot, 132, 40);
    assert!(bench.text().contains("A finished blog session left"));
    let leftovers = snapshot.orphans().iter().map(|p| p.key).collect();
    let clean_up = Action::AskStop(leftovers);
    assert!(bench.hits.order().contains(&&clean_up));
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
        let text = at_first(&snapshot, width, height).text();
        for age in ["started 3 h ago", "started 9 h ago"] {
            assert!(text.contains(age), "{width}x{height}:\n{text}");
        }
    }
}

#[test]
fn an_unknown_state_is_never_told_as_nobody_needs_you() {
    let mut snapshot = fixture();
    everyone(&mut snapshot, Activity::Unknown);
    let title = |snapshot: &Snapshot| at_first(snapshot, 132, 40).lines()[0].clone();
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
    let text = at_first(&snapshot, 132, 40).text();
    assert!(text.contains("Cost today is about $1.48"), "{text}");

    let mut undated = snapshot.sessions[0].clone();
    undated.agent.pid = Pid(9_999);
    undated.transcript.as_mut().unwrap().today = None;
    sessions(&mut snapshot).push(undated);
    let text = at_first(&snapshot, 132, 40).text();
    assert!(text.contains("Cost so far is about $6.82"), "{text}");

    sessions(&mut snapshot)[0]
        .transcript
        .as_mut()
        .unwrap()
        .unpriced = vec!["new-model".into()];
    let text = at_first(&snapshot, 132, 40).text();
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
    let text = at_first(&snapshot, 132, 40).text();
    let left_out = "Cost today is at least $1.48, an estimate";
    assert!(text.contains(left_out), "{text}");

    sessions(&mut snapshot).truncate(1);
    sessions(&mut snapshot)[0].reading_transcript = true;
    let text = at_first(&snapshot, 132, 40).text();
    let so_far = "Cost today is at least $1.48, still adding up";
    assert!(text.contains(so_far), "{text}");

    let transcript = sessions(&mut snapshot)[0].transcript.as_mut().unwrap();
    let today = transcript.today.as_mut().unwrap();
    today.cost.as_mut().unwrap().usd = Usd(0);
    for (width, height) in [(208, 72), (132, 40), (80, 24)] {
        let text = at_first(&snapshot, width, height).text();
        assert!(!text.contains("$0.00"), "{text}");
        assert!(text.contains("cost is still adding up"), "{text}");
    }
    sessions(&mut snapshot)[0].reading_transcript = false;
    let text = at_first(&snapshot, 132, 40).text();
    assert!(text.contains("$0.00 today"), "{text}");
    assert!(!text.to_lowercase().contains("adding up"), "{text}");
}

fn told(agent: ProcKey, stage: Stage, said: &str) -> Msg {
    Msg::Told(News {
        about: About::Jump(agent),
        stage,
        said: said.into(),
    })
}

#[test]
fn a_jump_says_how_it_stands_until_it_is_closed() {
    let mut snapshot = fixture();
    let agent = key(&snapshot, 5200);
    let mut state = State::default();
    let busy = told(agent, Stage::Busy, "Switching to Rex…");
    with(&snapshot, |world| update(&mut state, busy, world));
    snapshot.taken_at.0 += RESULT_STAYS_MS;
    with(&snapshot, |world| update(&mut state, Msg::Shown, world));
    let text = seen(&snapshot, &state, 80, 24).text();
    assert!(
        text.contains("Switching to Rex…"),
        "still under way:\n{text}"
    );

    let missed = told(agent, Stage::Failed, "pitwall couldn't switch to it.");
    with(&snapshot, |world| update(&mut state, missed, world));
    for (width, height) in [(208, 72), (80, 24)] {
        let text = seen(&snapshot, &state, width, height).text();
        assert!(text.contains("couldn't switch to it.") && !text.contains("Switching"));
    }
    with(&snapshot, |world| {
        update(&mut state, Msg::CloseResult, world)
    });
    assert!(!seen(&snapshot, &state, 80, 24).text().contains("switch"));
}

#[test]
fn a_big_window_shows_the_busiest_agent_up_close() {
    let snapshot = fixture();
    let mut state = State::default();
    with(&snapshot, |world| update(&mut state, Msg::Shown, world));
    let bench = seen(&snapshot, &state, 208, 72);
    let text = bench.text();
    for part in ["What it started", "localhost:3000", "only on this computer"] {
        assert!(text.contains(part), "no {part:?}:\n{text}");
    }
    let (program, agent) = (key(&snapshot, 4180), key(&snapshot, 4100));
    let row = Msg::Program { program, agent };
    assert!(bench.hits.order().contains(&&Action::Agents(row.clone())));
    let opened = with(&snapshot, |world| update(&mut state, row, world));
    assert_eq!(opened, Some(Action::Session(agent)));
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
        let text = at_first(&snapshot, width, height).text();
        for branch in ["feature-7", "feature-5", "feature-4"] {
            assert!(text.contains(branch), "{width}x{height}:\n{text}");
        }
    }
}

#[test]
fn a_result_in_the_waiting_list_is_in_sight_and_moves_no_row() {
    let snapshot = crowd(9);
    for (width, height) in [(80, 24), (100, 30), (132, 40), (208, 72)] {
        let mut state = State::default();
        let row = |bench: &Bench| {
            let listed = |action: &Action| bench.hits.find(action).map(|target| target.rect);
            listed(&go_to(key(&snapshot, 10_002)))
        };
        let before = row(&seen(&snapshot, &state, width, height));
        let missed = told(
            key(&snapshot, 10_002),
            Stage::Failed,
            "pitwall couldn't switch to it. Look for it in Rex.",
        );
        with(&snapshot, |world| update(&mut state, missed, world));
        let bench = seen(&snapshot, &state, width, height);
        assert_eq!(row(&bench), before, "{width}x{height}");
        let lines = bench.lines();
        let sight = lines[..usize::from(height - 5)].join("\n");
        assert!(
            sight.contains("couldn't switch"),
            "{width}x{height}:\n{sight}"
        );
    }
}

#[test]
fn the_panel_stays_on_an_agent_until_another_one_is_reached() {
    let snapshot = fixture();
    let state = State::default();
    let ids: Vec<ProcKey> = with(&snapshot, |world| {
        let agents = Agents::of(world);
        agents.all().map(|who| who.session.agent).collect()
    });
    let (first, other) = (ids[0], ids[1]);
    let mut bench = Bench::new(204, 72);
    let mut shown_at = |hover: Option<Action>, focus: Option<Action>| {
        (bench.pointer.hover, bench.pointer.focus) = (hover, focus);
        with(&snapshot, |world| {
            let size = Size::of(208, 72);
            bench.draw(size, |ui| draw(ui, Rect::new(0, 0, 204, 67), &state, world));
        });
        state.picked.get()
    };
    let row = |agent| Some(Action::Session(agent));
    assert_eq!(shown_at(row(first), None), Some(first));
    assert_eq!(shown_at(None, None), Some(first), "over the gap");
    assert_eq!(shown_at(Some(go_to(first)), None), Some(first));
    assert_eq!(shown_at(row(first), row(other)), Some(other), "by key");
    assert_eq!(shown_at(row(first), Some(go_to(other))), Some(other));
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
        let who = agents.find(world.snapshot.sessions[0].agent).unwrap();
        let ports: Vec<_> = who.ports().iter().map(|p| (p.port, p.scope)).collect();
        assert_eq!(ports, [(number, BindScope::AllInterfaces)]);
    });
}

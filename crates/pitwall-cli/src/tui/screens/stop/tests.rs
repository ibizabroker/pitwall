use pitwall_core::Snapshot;
use pitwall_core::units::Pid;

use super::*;
use crate::tui::screens::testing::{sweep_dialog, with_world};
use crate::tui::ui::{Size, testing::Bench};

fn plan_for(world: &World, pid: u32) -> Option<StopPlan> {
    let rows = &world.snapshot.processes.rows;
    let key = rows.iter().find(|row| row.key.pid == Pid(pid))?.key;
    actions::plan(world.me, world.snapshot, &[key])
}

#[test]
fn fits_every_size() {
    sweep_dialog(|ui, area, world| {
        let state = State {
            plan: plan_for(world, 4100),
            ..State::default()
        };
        draw(ui, area, &state, world);
    });
}

#[test]
fn a_running_agent_is_stopped_only_after_the_tick() {
    with_world(|world| {
        let mut state = State {
            plan: plan_for(world, 4100),
            agent_too: true,
            ..State::default()
        };
        update(&mut state, Msg::Shown, world);
        assert_eq!(update(&mut state, Msg::Confirm, world), None);
        assert!(state.plan.is_some(), "the dialog stays open");
        update(&mut state, Msg::AgentToo, world);
        let sent = update(&mut state, Msg::Confirm, world);
        assert_eq!(sent, plan_for(world, 4100).map(Action::Stop));
    });
}

#[test]
fn an_unticked_row_is_left_alone_and_nothing_ticked_stops_nothing() {
    with_world(|world| {
        let mut state = State {
            plan: plan_for(world, 4100),
            agent_too: true,
            ..State::default()
        };
        let all = state.plan.clone().unwrap();
        let agent = all.targets()[0].key;
        update(&mut state, Msg::Toggle(agent), world);
        let Some(Action::Stop(sent)) = update(&mut state, Msg::Confirm, world) else {
            panic!("the helpers are still ticked");
        };
        assert!(sent.targets().iter().all(|target| target.key != agent));
        assert_eq!(sent.targets().len(), all.targets().len() - 1);
        assert!(!sent.live_agent(), "so no second yes is needed");
        for target in all.targets() {
            state.skip.insert(target.key);
        }
        assert_eq!(update(&mut state, Msg::Confirm, world), None);
        update(&mut state, Msg::Shown, world);
        assert!(
            state.skip.is_empty(),
            "a new dialog starts with every row ticked"
        );
    });
}

#[test]
fn processes_with_the_same_name_share_one_row_and_one_tick() {
    with_world(|world| {
        let mut snapshot = world.snapshot.clone();
        let twin = snapshot
            .processes
            .rows
            .iter()
            .find(|row| row.key.pid == Pid(4205));
        let mut twin = twin.unwrap().clone();
        twin.key.pid = Pid(4206);
        snapshot.processes.rows.push(twin);
        snapshot.processes.rows.sort_by_key(|row| row.key);
        let world = &World {
            snapshot: &snapshot,
            ..*world
        };
        let mut state = State {
            plan: plan_for(world, 4100),
            ..State::default()
        };
        let plan = state.plan.clone().unwrap();
        let rows = rows(&plan);
        let pair = rows
            .iter()
            .find(|row| row.keys.len() == 2)
            .expect("a shared row");
        update(&mut state, Msg::Toggle(pair.keys[1]), world);
        assert!(pair.keys.iter().all(|key| state.skip.contains(key)));
        update(&mut state, Msg::Toggle(pair.keys[0]), world);
        assert!(state.skip.is_empty());
    });
}

fn drawn(state: &State, world: &World, width: u16, height: u16) -> Bench {
    let mut bench = Bench::new(width, height);
    let screen = Rect::new(0, 0, width, height);
    bench.draw(Size::of(width, height), |ui| draw(ui, screen, state, world));
    bench
}

fn said_at(state: &State, world: &World, width: u16, height: u16) -> String {
    let text = drawn(state, world, width, height).text();
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn said(state: &State, world: &World) -> String {
    said_at(state, world, 132, 40)
}

#[test]
fn the_title_the_button_and_the_memory_follow_the_ticks() {
    with_world(|world| {
        let mut state = State {
            plan: plan_for(world, 4100),
            ..State::default()
        };
        let all = state.plan.clone().unwrap();
        let whole = said(&state, world);
        assert!(
            whole.contains("Stop Claude?") && whole.contains("Keep them"),
            "{whole}"
        );
        assert!(whole.contains("Yes, stop this agent's session."), "{whole}");
        let count = actions::count(all.targets().len());
        assert!(
            whole.contains(&format!("Stop {count} Keep them")),
            "{whole}"
        );

        let helper = all.targets()[1].key;
        update(&mut state, Msg::Toggle(helper), world);
        let partly = said(&state, world);
        let kept = "Stopping it ends the session. What you unticked stays on.";
        assert!(partly.contains(kept), "{partly}");
        update(&mut state, Msg::Toggle(helper), world);

        update(&mut state, Msg::Toggle(all.targets()[0].key), world);
        let helpers = said(&state, world);
        assert!(!helpers.contains("ends the session"), "{helpers}");
        assert!(!helpers.contains("Stop Claude?"), "{helpers}");
        assert!(
            !helpers.contains("Yes, stop"),
            "no agent is ticked: {helpers}"
        );
        let freed = words::memory(chosen(&state).unwrap().frees());
        assert!(
            helpers.contains(&format!("Frees about {freed} of memory")),
            "{helpers}"
        );

        for target in &all.targets()[2..] {
            update(&mut state, Msg::Toggle(target.key), world);
        }
        let one = said(&state, world);
        let name = all.targets()[1].full();
        assert!(one.contains(&format!("Stop {name}?")), "{one}");
        assert!(
            one.contains("Keep it") && one.contains("asks it to close"),
            "{one}"
        );

        update(&mut state, Msg::Toggle(all.targets()[1].key), world);
        let none = said(&state, world);
        assert!(none.contains("Nothing is ticked"), "{none}");
        assert!(none.contains("Frees about 0 MB of memory"), "{none}");
    });
}

#[test]
fn leftovers_stop_with_one_confirmation() {
    with_world(|world| {
        let mut state = State {
            plan: plan_for(world, 6410),
            ..State::default()
        };
        let sent = update(&mut state, Msg::Confirm, world);
        assert_eq!(sent, plan_for(world, 6410).map(Action::Stop));
        state.plan = None;
        assert_eq!(
            update(&mut state, Msg::Confirm, world),
            None,
            "a closed dialog"
        );
    });
}

const ME: u32 = 501;
const SYSTEM: u32 = 0;

fn with_rows(world: &World, rows: &[(u32, u32, u32, &str, &str)]) -> Snapshot {
    let mut snapshot = world.snapshot.clone();
    let like = snapshot.processes.rows[0].clone();
    for (pid, parent, user, exe, args) in rows {
        let mut row = like.clone();
        row.key = ProcKey {
            pid: Pid(*pid),
            start: like.key.start + u64::from(*pid),
        };
        (row.ppid, row.uid) = (Pid(*parent), *user);
        (row.exe, row.args) = ((*exe).into(), Some((*args).into()));
        snapshot.processes.rows.push(row);
    }
    snapshot.processes.rows.sort_by_key(|row| row.key);
    snapshot
}

fn under_a_shell(world: &World, agents: &[u32]) -> Snapshot {
    let mut snapshot = with_rows(world, &[(4000, 1, ME, "zsh", "")]);
    for row in &mut snapshot.processes.rows {
        if row.key.pid == Pid(4000) {
            row.key.start = 1;
        }
        if agents.contains(&row.key.pid.0) {
            row.ppid = Pid(4000);
        }
    }
    snapshot.processes.rows.sort_by_key(|row| row.key);
    snapshot
}

fn key(snapshot: &Snapshot, pid: u32) -> ProcKey {
    let mut keys = snapshot.processes.rows.iter().map(|row| row.key);
    keys.find(|key| key.pid == Pid(pid)).unwrap()
}

fn asked(snapshot: &Snapshot, pid: u32, test: impl FnOnce(&World, State)) {
    with_world(|world| {
        let world = &World { snapshot, ..*world };
        let plan = plan_for(world, pid);
        assert!(plan.is_some());
        test(
            world,
            State {
                plan,
                ..State::default()
            },
        );
    });
}

#[test]
fn a_helper_with_children_is_not_the_whole_app() {
    with_world(|world| {
        let snapshot = with_rows(
            world,
            &[
                (8000, 1, ME, "Code", ""),
                (8001, 8000, ME, "Code Helper (Plugin)", ""),
                (8002, 8001, ME, "tsserver", ""),
                (8003, 8001, ME, "zsh", ""),
            ],
        );
        asked(&snapshot, 8001, |world, state| {
            let plan = state.plan.as_ref().unwrap();
            assert!(plan.targets().iter().all(|t| t.key.pid != Pid(8000)));
            let text = said(&state, world);
            assert!(!text.contains("Stop VS Code?"), "{text}");
        });
    });
}

#[test]
fn the_title_never_names_something_that_stays_on() {
    with_world(|world| {
        let snapshot = with_rows(
            world,
            &[
                (8000, 1, SYSTEM, "login", ""),
                (8001, 8000, ME, "zsh", ""),
                (8002, 8001, ME, "sleep", "600"),
            ],
        );
        asked(&snapshot, 8000, |world, state| {
            let text = said(&state, world);
            assert!(text.contains("Stop 2 processes?"), "{text}");
        });
    });
}

#[test]
fn what_was_unticked_is_not_said_to_stop() {
    with_world(|world| {
        let shell = with_rows(
            world,
            &[(8001, 1, ME, "zsh", ""), (8002, 8001, ME, "sleep", "600")],
        );
        let agent = under_a_shell(world, &[4100]);
        for (snapshot, root, unticked, never) in [
            (&shell, 8001, &[8002][..], "also stops what it started"),
            (&agent, 4000, &[4000, 4180, 4205], "and what it started"),
        ] {
            asked(snapshot, root, |world, mut state| {
                for pid in unticked {
                    update(&mut state, Msg::Toggle(key(snapshot, *pid)), world);
                }
                assert_eq!(chosen(&state).unwrap().targets().len(), 1);
                let text = said(&state, world);
                assert!(!text.contains(never), "{text}");
            });
        }
    });
}

#[test]
fn a_yes_for_one_agent_does_not_cover_two() {
    with_world(|world| {
        let snapshot = under_a_shell(world, &[4100, 5200]);
        let (shell, codex) = (key(&snapshot, 4000), key(&snapshot, 5200));
        asked(&snapshot, 4000, |world, mut state| {
            update(&mut state, Msg::Toggle(shell), world);
            update(&mut state, Msg::Toggle(codex), world);
            assert!(said(&state, world).contains("Yes, stop this agent's session."));
            update(&mut state, Msg::AgentToo, world);
            update(&mut state, Msg::Toggle(codex), world);
            assert_eq!(chosen(&state).unwrap().live_agents(), 2);
            assert_eq!(
                update(&mut state, Msg::Confirm, world),
                None,
                "the second agent was never confirmed"
            );
        });
    });
}

#[test]
fn a_shell_over_an_unticked_live_agent_still_needs_the_box() {
    with_world(|world| {
        let snapshot = under_a_shell(world, &[4100]);
        asked(&snapshot, 4000, |world, mut state| {
            update(&mut state, Msg::Toggle(key(&snapshot, 4100)), world);
            let text = said(&state, world);
            assert!(
                text.contains("also closes the agent running in it"),
                "{text}"
            );
            assert_eq!(
                update(&mut state, Msg::Confirm, world),
                None,
                "its shell goes, so the agent is hung up"
            );
        });
    });
}

#[test]
fn what_stopping_costs_is_whole_at_every_width() {
    with_world(|world| {
        let few = with_rows(world, &[]);
        let more = with_rows(
            world,
            &[
                (8001, 4100, ME, "zsh", ""),
                (8002, 4100, ME, "sleep", ""),
                (8003, 4100, SYSTEM, "sudo", ""),
            ],
        );
        let stays = "1 more belongs to the system and will stay on.";
        for (snapshot, says) in [(&few, None), (&more, Some(stays))] {
            asked(snapshot, 4100, |world, state| {
                for (width, height) in (40..=90).map(|width| (width, 40)).chain([(80, 24)]) {
                    let text = said_at(&state, world, width, height);
                    let whole = ["Frees about", "after 3 seconds."];
                    for part in whole.into_iter().chain(says) {
                        assert!(text.contains(part), "{part} at {width}x{height}: {text}");
                    }
                }
            });
        }
    });
}

#[test]
fn an_unknown_helper_of_an_agent_is_not_a_session() {
    with_world(|world| {
        let snapshot = with_rows(world, &[(8001, 1, ME, "codex", "app-server")]);
        asked(&snapshot, 8001, |world, state| {
            let text = said(&state, world);
            assert!(!text.contains("ends the session"), "{text}");
        });
    });
}

#[test]
fn unsaved_work_is_said_however_much_else_stops() {
    with_world(|world| {
        let snapshot = with_rows(
            world,
            &[
                (8000, 1, ME, "zsh", ""),
                (8001, 8000, ME, "node", "node_modules/.bin/vite"),
                (8002, 8000, ME, "cargo", "build"),
                (8003, 8000, ME, "vim", "notes.txt"),
            ],
        );
        asked(&snapshot, 8000, |world, mut state| {
            let text = said(&state, world);
            assert!(text.contains("Work you haven't saved"), "{text}");
            update(&mut state, Msg::Toggle(key(&snapshot, 8000)), world);
            let text = said(&state, world);
            assert!(text.contains("Work you haven't saved"), "{text}");
        });
    });
}

#[test]
fn there_is_no_red_button_before_the_box_is_ticked() {
    with_world(|world| {
        asked(world.snapshot, 4100, |world, mut state| {
            for (width, height) in [(40, 12), (60, 20), (80, 24), (132, 40), (208, 72)] {
                let hits = drawn(&state, world, width, height).hits;
                assert!(hits.find(&Action::StopDialog(Msg::Confirm)).is_none());
            }
            let agent = key(world.snapshot, 4100);
            update(&mut state, Msg::AgentToo, world);
            update(&mut state, Msg::Toggle(agent), world);
            update(&mut state, Msg::Toggle(agent), world);
            assert!(
                !state.agent_too,
                "a yes does not outlive the ticks it was given for"
            );
        });
    });
}

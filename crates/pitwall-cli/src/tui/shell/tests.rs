use pitwall_core::Snapshot;
use pitwall_core::snapshot::{EventKind, ProcKey, ProcScope, TerminalApp, TerminalRef};
use pitwall_core::units::{Bytes, Cores};

use super::*;
use crate::config::Change;
use crate::tui::actions::StopPlan;
use crate::tui::errands::About;
use crate::tui::screens::testing::with_world;
use crate::tui::ui::theme::{Depth, Look};

struct Rig {
    shell: Shell,
    buf: Buffer,
}

impl Rig {
    fn new(width: u16, height: u16) -> Self {
        let theme = Theme::new(Look::RacingGreen, Depth::True);
        let mut shell = Shell::new(theme, Tier::Standard);
        let buf = Buffer::empty(Rect::new(0, 0, width, height));
        shell.screen = buf.area;
        shell.cost = Some(OwnCost {
            cpu: Cores(0.03),
            mem: Bytes(38 << 20),
        });
        Self { shell, buf }
    }

    fn draw(&mut self, world: &World) -> Vec<String> {
        self.buf.reset();
        self.shell.draw(&mut self.buf, Some(world));
        let area = self.buf.area;
        let line = |y| (0..area.width).map(|x| self.buf[(x, y)].symbol()).collect();
        (0..area.height).map(line).collect()
    }

    fn resize(&mut self, width: u16, height: u16, world: &World) -> Vec<String> {
        self.buf = Buffer::empty(Rect::new(0, 0, width, height));
        self.shell
            .on_event(Event::Resize(width, height), Some(world));
        self.draw(world)
    }

    fn find(&mut self, label: &str, world: &World) -> (u16, u16) {
        let lines = self.draw(world);
        let found = lines.iter().zip(0u16..).find_map(|(line, y)| {
            let byte = line.find(label)?;
            Some((u16::try_from(line[..byte].chars().count()).unwrap(), y))
        });
        found.unwrap_or_else(|| panic!("no {label:?} on screen:\n{}", lines.join("\n")))
    }

    fn mouse(&mut self, kind: MouseEventKind, at: (u16, u16), world: &World) -> (Flow, bool) {
        let (column, row) = at;
        let modifiers = KeyModifiers::NONE;
        let event = Event::Mouse(MouseEvent {
            kind,
            column,
            row,
            modifiers,
        });
        self.shell.on_event(event, Some(world))
    }

    fn click(&mut self, label: &str, world: &World) {
        let at = self.find(label, world);
        self.mouse(MouseEventKind::Down(MouseButton::Left), at, world);
        self.mouse(MouseEventKind::Up(MouseButton::Left), at, world);
    }

    fn footer(&mut self, world: &World) -> String {
        let lines = self.draw(world);
        let own_row = is_narrow(self.buf.area) && is_roomy(self.buf.area);
        lines[lines.len() - 1 - usize::from(own_row)..].join("\n")
    }

    fn key(&mut self, code: KeyCode, world: &World) -> Flow {
        let event = Event::Key(KeyEvent::new(code, KeyModifiers::NONE));
        let (flow, _) = self.shell.on_event(event, Some(world));
        self.draw(world);
        flow
    }

    fn told(&mut self, agent: ProcKey, stage: Stage, said: &str, world: &World) {
        let (about, said) = (About::Jump(agent), said.into());
        self.shell.told(News { about, stage, said }, Some(world));
    }

    fn keys(&mut self, keys: &str, world: &World) {
        for c in keys.chars() {
            self.key(KeyCode::Char(c), world);
        }
    }
}

#[test]
fn no_text_from_an_argument_is_on_any_screen() {
    with_world(|world| {
        let mut snapshot = world.snapshot.clone();
        snapshot.processes.scope = ProcScope::All;
        let programs = [
            "node", "python3", "npm", "npx", "uv", "bash", "sudo", "claude",
        ];
        let arguments = [
            "a/swordfish.js",
            "run swordfish",
            "exec mcp-swordfish",
            "--key swordfish x.js",
            "-c swordfish",
            "https://bob:swordfish@h",
        ];
        let row = snapshot.processes.rows[0].clone();
        let commands = programs
            .iter()
            .flat_map(|exe| arguments.map(|args| (exe, args)));
        for ((exe, args), start) in commands.zip(1..) {
            let mut row = row.clone();
            row.key.start = start;
            (row.exe, row.args) = (exe.to_string(), Some(args.into()));
            snapshot.processes.rows.push(row);
        }
        let world = &World {
            snapshot: &snapshot,
            ..*world
        };
        let mut rig = Rig::new(208, 72);
        for key in ["1", "2", "3", "4", "5", "/", "n", "o"] {
            rig.keys(key, world);
            let screen = rig.draw(world).join("\n");
            assert!(!screen.contains("swordfish"), "after {key}:\n{screen}");
        }
    });
}

#[test]
fn it_opens_on_machine_and_keys_1_to_5_switch_tabs_and_what_the_daemon_collects() {
    with_world(|world| {
        let mut rig = Rig::new(132, 40);
        assert!(rig.draw(world)[4].contains("Memory is getting tight"));
        assert_eq!(rig.shell.demand().processes, ProcScope::All);
        rig.keys("3", world);
        assert_eq!(rig.shell.page(), Screen::Tab(View::Processes));
        let demand = rig.shell.demand();
        assert_eq!(
            (demand.processes, demand.usage_visible),
            (ProcScope::All, false)
        );
        rig.keys("4", world);
        assert!(rig.shell.demand().usage_visible);
        rig.keys("2", world);
        let demand = rig.shell.demand();
        assert_eq!(
            (demand.processes, demand.usage_visible),
            (ProcScope::SessionsOnly, false)
        );
        rig.keys("5", world);
        assert_eq!(rig.shell.page(), Screen::Tab(View::Activity));
    });
}

#[test]
fn a_click_on_an_app_in_machine_opens_processes_with_only_that_app() {
    with_world(|world| {
        let mut snapshot = world.snapshot.clone();
        snapshot.processes.scope = ProcScope::All;
        let mut browser = snapshot.processes.rows[0].clone();
        (browser.key.pid.0, browser.exe) = (900_001, "Google Chrome".into());
        browser.mem.0 = 30 << 30;
        snapshot.processes.rows.push(browser);
        let world = &World {
            snapshot: &snapshot,
            ..*world
        };
        let mut rig = Rig::new(132, 40);
        rig.click("Chrome ", world);
        assert_eq!(rig.shell.page(), Screen::Tab(View::Processes));
        let shown = rig.draw(world).join("\n");
        assert!(shown.contains("Chrome") && !shown.contains("codex"));
    });
}

#[test]
fn the_agents_tab_carries_the_number_waiting_on_every_screen() {
    with_world(|world| {
        let mut rig = Rig::new(132, 40);
        assert!(rig.draw(world)[1].contains("Agents  2 "));
        rig.keys("4", world);
        assert!(rig.draw(world)[1].contains("Agents  2 "));
    });
}

#[test]
fn a_click_is_a_press_and_a_release_on_the_same_target() {
    with_world(|world| {
        let mut rig = Rig::new(132, 40);
        let (limits, activity) = (rig.find("Limits", world), rig.find("Activity", world));
        rig.mouse(MouseEventKind::Down(MouseButton::Left), limits, world);
        rig.mouse(MouseEventKind::Up(MouseButton::Left), activity, world);
        assert_eq!(
            rig.shell.page(),
            Screen::Tab(View::Machine),
            "released elsewhere"
        );
        rig.mouse(MouseEventKind::Up(MouseButton::Left), limits, world);
        assert_eq!(
            rig.shell.page(),
            Screen::Tab(View::Machine),
            "never pressed"
        );
        rig.click("Limits", world);
        assert_eq!(rig.shell.page(), Screen::Tab(View::Limits));
    });
}

#[test]
fn moving_the_pointer_redraws_only_when_the_target_under_it_changes() {
    with_world(|world| {
        let mut rig = Rig::new(132, 40);
        let (x, y) = rig.find("Limits", world);
        let moved = MouseEventKind::Moved;
        assert!(rig.mouse(moved, (x, y), world).1, "onto the tab");
        assert!(!rig.mouse(moved, (x + 1, y), world).1, "within the tab");
        assert!(rig.mouse(moved, (x, y + 1), world).1, "off the tab");
        assert!(!rig.mouse(moved, (x + 1, y + 1), world).1, "over nothing");
    });
}

#[test]
fn tab_and_arrows_move_the_focus_and_enter_presses_it() {
    with_world(|world| {
        let mut rig = Rig::new(132, 40);
        rig.draw(world);
        rig.key(KeyCode::Tab, world);
        rig.key(KeyCode::Down, world);
        rig.keys("j", world);
        rig.key(KeyCode::Up, world);
        rig.key(KeyCode::Enter, world);
        assert_eq!(rig.shell.page(), Screen::Tab(View::Agents));
        for _ in 0..9 {
            rig.key(KeyCode::Tab, world);
        }
        rig.key(KeyCode::BackTab, world);
        rig.key(KeyCode::Enter, world);
        assert_eq!(
            rig.shell.page(),
            Screen::Welcome,
            "Help follows the tabs and Settings"
        );
        rig.key(KeyCode::Esc, world);
        assert_eq!(rig.shell.page(), Screen::Tab(View::Agents));
    });
}

#[test]
fn typing_in_search_never_triggers_a_shortcut_and_esc_closes_it() {
    with_world(|world| {
        let mut rig = Rig::new(132, 40);
        rig.draw(world);
        rig.keys("/q3?", world);
        assert_eq!(rig.shell.top(), Screen::Search);
        assert!(rig.draw(world).join("\n").contains("/ q3?▏"));
        assert_eq!(rig.key(KeyCode::Esc, world), Flow::Continue);
        assert_eq!(rig.shell.top(), Screen::Tab(View::Machine));
        assert_eq!(rig.key(KeyCode::Char('q'), world), Flow::Quit);
    });
}

#[test]
fn esc_on_processes_puts_the_chosen_row_down_and_stays_on_the_tab() {
    with_world(|world| {
        let mut rig = Rig::new(132, 40);
        rig.keys("3", world);
        rig.click("Codex", world);
        rig.find("Stop it", world);
        rig.key(KeyCode::Esc, world);
        assert!(!rig.draw(world).join("\n").contains("Stop it"));
        assert_eq!(rig.shell.top(), Screen::Tab(View::Processes));
    });
}

#[test]
fn welcome_opens_by_itself_once_and_enter_starts() {
    with_world(|world| {
        let mut rig = Rig::new(132, 40);
        rig.shell.greet(world, || true);
        assert_eq!(rig.shell.top(), Overlay::Welcome.into());
        rig.draw(world);
        rig.key(KeyCode::Enter, world);
        assert_eq!(rig.shell.top(), Screen::Tab(View::Machine));
        rig.shell.greet(world, || false);
        assert_eq!(rig.shell.top(), Screen::Tab(View::Machine));
        rig.keys(",", world);
        rig.shell
            .greet(world, || panic!("a page the user opened stays"));
        rig.keys("?", world);
        assert_eq!(rig.shell.top(), Overlay::Welcome.into());
    });
}

#[test]
fn typing_goes_to_the_dialogs_field_wherever_the_focus_is() {
    with_world(|world| {
        let mut rig = Rig::new(132, 40);
        rig.draw(world);
        rig.keys("/", world);
        rig.key(KeyCode::Down, world);
        rig.keys("jk x", world);
        assert!(rig.draw(world).join("\n").contains("/ jk x▏"));
        rig.key(KeyCode::Down, world);
        rig.key(KeyCode::Backspace, world);
        assert!(rig.draw(world).join("\n").contains("/ jk ▏"));
        assert_eq!(rig.shell.top(), Screen::Search);
    });
}

#[test]
fn jumping_from_a_dialog_closes_it_so_the_footer_can_be_read() {
    with_world(|world| {
        let ended = world
            .snapshot
            .sessions
            .iter()
            .find(|s| !actions::is_live(s));
        let mut rig = Rig::new(132, 40);
        rig.draw(world);
        rig.keys("/", world);
        let ended = ended.unwrap().agent;
        let flow = rig.shell.apply(Action::Jump(ended), world);
        let Flow::Start(Errand::Jump(agent, Err(said))) = flow else {
            panic!("{flow:?}")
        };
        rig.told(agent, Stage::Failed, &said, world);
        assert_eq!(rig.shell.top(), Screen::Tab(View::Machine));
        let footer = rig.draw(world).pop().unwrap();
        assert!(footer.contains("That session has ended."), "{footer}");
    });
}

#[test]
fn the_footer_names_the_agent_unless_the_page_says_it_already() {
    with_world(|world| {
        let agent = world.snapshot.sessions[0].agent;
        let mut rig = Rig::new(132, 40);
        rig.draw(world);
        rig.told(agent, Stage::Busy, "Switching to Rex…", world);
        let footer = |rig: &mut Rig| rig.draw(world).pop().unwrap();
        let said = format!(
            "{}: Switching",
            words::session_name(&world.snapshot.sessions[0])
        );
        assert!(footer(&mut rig).contains(&said));
        rig.keys("4", world);
        assert!(footer(&mut rig).contains(&said), "still under way");
        rig.keys("2", world);
        assert!(!footer(&mut rig).contains("Switching"));
        assert!(rig.draw(world).join("\n").contains(&said), "on the page");

        let mut rig = Rig::new(80, 24);
        rig.draw(world);
        let ghostty = TerminalRef {
            app: TerminalApp::Ghostty,
            mux: None,
            tty: None,
        };
        rig.told(agent, Stage::Busy, &actions::may_ask(&ghostty), world);
        let asks = "Choose Allow if macOS asks to let your terminal control Gho";
        assert!(footer(&mut rig).contains(asks));

        for (height, covers) in [(20, true), (40, false)] {
            let mut rig = Rig::new(56, height);
            rig.draw(world);
            rig.told(agent, Stage::Busy, "Switching to Rex…", world);
            rig.keys("5", world);
            assert!(rig.footer(world).contains("Switching"), "not shown before");
            assert_eq!(!rig.footer(world).contains("Limits"), covers);
            rig.shell.presented(Some(world));
            rig.keys("4", world);
            assert!(rig.footer(world).contains("Limits"), "the tabs are back");
            assert_eq!(!rig.footer(world).contains("Switching"), covers);
        }
    });
}

fn glance(rig: &mut Rig, world: &World) {
    rig.shell.presented(Some(world));
    let news = rig.shell.news.iter_mut().map(|(_, seen)| seen);
    let ended = rig.shell.ended.iter_mut().map(|ended| &mut ended.seen);
    for seen in news.chain(ended) {
        let later = Instant::now() + Duration::from_secs(3600);
        seen.0 = seen.0.map(|_| later);
    }
}

fn read_news(rig: &mut Rig, world: &World) {
    rig.draw(world);
    rig.shell.presented(Some(world));
    let (_, seen) = rig.shell.news.as_mut().unwrap();
    assert!(seen.0.is_some(), "it is in sight");
    seen.0 = Instant::now().checked_sub(READING);
}

#[test]
fn a_result_is_always_somewhere_in_sight_until_it_was_read() {
    with_world(|world| {
        let said = "Couldn't find it";
        for (width, height) in [(40, 12), (56, 40), (80, 24), (132, 14)] {
            for session in world.snapshot.sessions.iter() {
                let agent = session.agent;
                for (from, to) in [("1", "2"), ("2", "2"), ("2", "4"), ("1", ""), ("1", "3")] {
                    for (down, late) in [(0, false), (0, true), (99, false), (99, true)] {
                        let mut rig = Rig::new(width, height);
                        rig.keys(from, world);
                        if !late {
                            rig.told(agent, Stage::Failed, said, world);
                            glance(&mut rig, world);
                        }
                        if to.is_empty() {
                            rig.shell.apply(Action::Session(agent), world);
                        }
                        rig.keys(to, world);
                        if late {
                            rig.told(agent, Stage::Failed, said, world);
                        }
                        rig.shell.scroll = down;
                        let lines = rig.draw(world).join("\n");
                        let case = format!("{width}x{height} {from}>{to} at {down}, {late}");
                        assert!(lines.contains("Couldn't"), "{case}\n{lines}");
                    }
                }
            }
        }
    });
}

#[test]
fn a_session_tells_a_result_once_and_always_in_sight() {
    with_world(|world| {
        let session = world.snapshot.sessions.iter().find(|s| !s.ports.is_empty());
        let agent = session.unwrap().agent;
        let sizes = [(40, 12), (80, 24), (208, 72)];
        let abouts = [About::Visit(agent, 3000), About::Jump(agent)];
        for ((width, height), about) in sizes.iter().flat_map(|s| abouts.map(|a| (*s, a))) {
            let mut rig = Rig::new(width, height);
            rig.shell.apply(Action::Session(agent), world);
            let (stage, said) = (Stage::Failed, "Couldn't open it.".into());
            rig.shell.told(News { about, stage, said }, Some(world));
            for scroll in 0..60 {
                rig.shell.scroll = scroll;
                let lines = rig.draw(world).join("\n");
                let times = lines.matches("Couldn't").count();
                assert_eq!(times, 1, "{width}x{height} {about:?} at {scroll}\n{lines}");
            }
        }
    });
}

#[test]
fn a_result_that_its_own_page_shows_is_read_there() {
    with_world(|world| {
        let agent = world.snapshot.sessions[0].agent;
        let mut rig = Rig::new(132, 40);
        rig.keys("2", world);
        rig.told(agent, Stage::Failed, "Couldn't find it.", world);
        rig.shell.notice = Some("Not saved.".into());
        read_news(&mut rig, world);
        rig.shell.presented(Some(world));
        assert!(rig.shell.news.is_none(), "the page has the only copy now");
        rig.keys("4", world);
        assert!(!rig.footer(world).contains("Couldn't find it."));

        rig.keys("2", world);
        rig.told(agent, Stage::Failed, "Couldn't find it.", world);
        assert_eq!(rig.shell.unread().count(), 1, "leaving now would hide it");
        let close = Action::Agents(agents::Msg::CloseResult);
        rig.shell.apply(close, world);
        assert_eq!(rig.shell.unread().count(), 0, "closing it is reading it");
        assert!(
            !rig.draw(world)
                .join(
                    "
"
                )
                .contains("Couldn't find it.")
        );
    });
}

#[test]
fn the_daemon_collects_for_the_page_and_for_the_dialog_over_it() {
    with_world(|world| {
        let mut rig = Rig::new(132, 40);
        rig.draw(world);
        rig.keys("4", world);
        assert_eq!(rig.shell.demand().processes, ProcScope::SessionsOnly);
        rig.keys("/", world);
        let demand = rig.shell.demand();
        assert_eq!(demand.processes, ProcScope::All, "Search looks at them all");
        assert!(demand.usage_visible, "Limits is still in view");
        rig.key(KeyCode::Esc, world);
        assert_eq!(rig.shell.demand().processes, ProcScope::SessionsOnly);
    });
}

#[test]
fn a_dialog_covers_the_tabs_and_a_click_outside_closes_it() {
    with_world(|world| {
        let mut rig = Rig::new(132, 40);
        rig.keys("/", world);
        rig.click("Limits", world);
        assert_eq!(
            rig.shell.top(),
            Screen::Tab(View::Machine),
            "closed, tab not taken"
        );
        rig.keys("/", world);
        rig.click("Find an agent", world);
        assert_eq!(
            rig.shell.top(),
            Screen::Search,
            "a click inside keeps it open"
        );
    });
}

fn open_stop_for_a_live_session(rig: &mut Rig, world: &World) {
    let agent = world.snapshot.sessions[0].agent;
    rig.shell.apply(Action::Session(agent), world);
    rig.click("Stop session", world);
    assert_eq!(rig.shell.top(), Screen::Stop);
}

fn open_stop_for_a_helper(rig: &mut Rig, world: &World) -> (u16, u16) {
    let agent = world.snapshot.sessions[0].agent;
    rig.shell.apply(Action::Session(agent), world);
    rig.click(" Stop  ", world);
    assert_eq!(rig.shell.top(), Screen::Stop);
    rig.draw(world);
    let confirm = Action::StopDialog(crate::tui::screens::stop::Msg::Confirm);
    let button = rig
        .shell
        .hits
        .find(&confirm)
        .expect("an enabled red button")
        .rect;
    (button.x + 1, button.y)
}

fn click_at(rig: &mut Rig, at: (u16, u16), world: &World) -> Flow {
    rig.mouse(MouseEventKind::Down(MouseButton::Left), at, world);
    rig.mouse(MouseEventKind::Up(MouseButton::Left), at, world)
        .0
}

#[test]
fn the_red_button_ignores_a_click_that_comes_right_after_the_dialog_opens() {
    with_world(|world| {
        let mut rig = Rig::new(80, 24);
        let before = Instant::now();
        let stop = open_stop_for_a_helper(&mut rig, world);
        assert!(rig.shell.armed_at >= before + ARMING);
        rig.shell.armed_at = Instant::now() + Duration::from_secs(3600);
        assert_eq!(click_at(&mut rig, stop, world), Flow::Continue, "too soon");
        rig.shell.armed_at = Instant::now();
        let plan = rig.shell.screens.stop.plan.clone().unwrap();
        assert_eq!(click_at(&mut rig, stop, world), Flow::Stop(plan));
        assert_eq!(click_at(&mut rig, stop, world), Flow::Continue, "once");
    });
}

fn confirm_stop(rig: &mut Rig, world: &World) -> StopPlan {
    let stop = open_stop_for_a_helper(rig, world);
    rig.shell.armed_at = Instant::now();
    match click_at(rig, stop, world) {
        Flow::Stop(plan) => plan,
        other => panic!("{other:?}"),
    }
}

#[test]
fn the_dialog_says_that_it_is_stopping_and_then_what_came_of_it() {
    with_world(|world| {
        let mut rig = Rig::new(56, 24);
        let plan = confirm_stop(&mut rig, world);
        let busy = rig.draw(world).join("\n");
        assert!(busy.contains("Stopping "), "{busy}");
        assert_eq!(rig.key(KeyCode::Tab, world), Flow::Continue);
        let said = "pitwall's background helper did not answer.".to_string();
        let stage = Stage::Failed;
        rig.shell.stopped(Stopped { plan, stage, said });
        let over = rig.draw(world).join("\n");
        assert!(over.contains("did not answer"), "{over}");
        assert!(!over.contains("Stopping "), "{over}");
        rig.shell.settled_at = Instant::now();
        rig.key(KeyCode::Enter, world);
        assert_eq!(rig.shell.top(), Screen::Session, "Enter closes it");
    });
}

#[test]
fn a_stop_that_is_done_closes_its_dialog_by_itself() {
    with_world(|world| {
        let mut rig = Rig::new(132, 40);
        let plan = confirm_stop(&mut rig, world);
        let before = rig.shell.resume.clone();
        assert!(before.is_some());
        let (stage, said) = (Stage::Done, "Stopped node.".to_string());
        rig.shell.stopped(Stopped { plan, stage, said });
        assert_eq!(rig.shell.top(), Screen::Session);
        assert_eq!(rig.shell.pointer.focus, before);
        assert!(rig.footer(world).contains("Stopped node."));
        rig.key(KeyCode::Esc, world);
        assert_eq!(rig.shell.top(), Screen::Session, "Esc was for the dialog");
        rig.shell.settled_at = Instant::now();
        rig.key(KeyCode::Esc, world);
        assert_eq!(rig.shell.top(), Screen::Tab(View::Machine));
        assert!(rig.footer(world).contains("Stopped node."), "not read yet");
    });
}

fn ended(rig: &mut Rig, plan: &StopPlan, stage: Stage, said: &str) {
    let (plan, said) = (plan.clone(), said.to_string());
    rig.shell.stopped(Stopped { plan, stage, said });
}

fn read(rig: &mut Rig, world: &World) {
    rig.shell.presented(Some(world));
    let newest = rig.shell.ended.last_mut().unwrap();
    assert!(newest.seen.0.is_some(), "it is in sight");
    newest.seen.0 = Instant::now().checked_sub(READING);
}

#[test]
fn how_a_stop_ended_waits_until_it_was_read() {
    with_world(|world| {
        let mut rig = Rig::new(132, 40);
        let plan = confirm_stop(&mut rig, world);
        rig.key(KeyCode::Esc, world);
        rig.key(KeyCode::Char('/'), world);
        let agent = world.snapshot.sessions[0].agent;
        let other = actions::plan(world.me, world.snapshot, &[agent]).unwrap();
        let codex = other.without(&plan.keys().into_iter().collect()).unwrap();
        ended(&mut rig, &codex, Stage::Failed, "Codex is still running.");
        ended(&mut rig, &codex, Stage::Done, "Stopped codex.");
        ended(&mut rig, &plan, Stage::Failed, "node is still running.");
        rig.shell.presented(Some(world));
        assert!(rig.shell.ended.iter().all(|ended| ended.seen.0.is_none()));
        rig.keys("no", world);
        rig.key(KeyCode::Esc, world);
        assert_eq!(
            rig.shell.unread().count(),
            2,
            "the second try replaced the first"
        );
        for said in ["node is still running.", "Stopped codex."] {
            assert!(rig.footer(world).contains(said), "the newest first");
            glance(&mut rig, world);
            rig.keys("1", world);
            assert!(rig.footer(world).contains(said), "too quick to be read");
            read(&mut rig, world);
            rig.keys("2", world);
        }
        assert_eq!(rig.shell.unread().count(), 0);
        assert!(rig.shell.ended.is_empty());
    });
}

#[test]
fn typing_in_a_page_puts_a_result_away_only_once_it_was_read() {
    with_world(|world| {
        let mut rig = Rig::new(132, 40);
        let plan = confirm_stop(&mut rig, world);
        rig.key(KeyCode::Esc, world);
        rig.keys("3", world);
        rig.click("Find an app", world);
        ended(&mut rig, &plan, Stage::Failed, "node is still running.");
        rig.keys("nod", world);
        assert!(rig.footer(world).contains("still running"));
        read(&mut rig, world);
        rig.keys("e", world);
        assert!(!rig.footer(world).contains("still running"));
        assert!(rig.draw(world).join("\n").contains("/ node"));
    });
}

#[test]
fn only_time_in_sight_counts_as_reading() {
    with_world(|world| {
        let mut rig = Rig::new(132, 40);
        let plan = confirm_stop(&mut rig, world);
        rig.key(KeyCode::Esc, world);
        ended(&mut rig, &plan, Stage::Failed, "node is still running.");
        assert!(!rig.footer(world).contains("Stopping "), "that is over");
        type Cover = fn(&mut Rig, &World);
        let covers: [Cover; 4] = [
            |rig, _| rig.shell.layers.push(Overlay::Search.into()),
            |rig, _| rig.shell.notice = Some("Not saved.".into()),
            |rig, _| rig.shell.focused = false,
            |rig, world| drop(rig.resize(39, 12, world)),
        ];
        for cover in covers {
            read(&mut rig, world);
            cover(&mut rig, world);
            rig.shell.presented(Some(world));
            assert!(rig.shell.ended[0].seen.0.is_none());
            rig.resize(132, 40, world);
            (rig.shell.notice, rig.shell.focused) = (None, true);
            rig.shell.layers.clear();
        }
    });
}

#[test]
fn a_long_name_leaves_room_for_where_to_look() {
    with_world(|world| {
        let mut snapshot = world.snapshot.clone();
        let mut session = snapshot.sessions[0].clone();
        (session.repo, session.cwd) = (None, "/made/up/a-name-that-goes-on-and-on-and-on".into());
        let agent = session.agent;
        snapshot.sessions = vec![session].into();
        let snapshot = &snapshot;
        let world = &World { snapshot, ..*world };
        for width in [56, 80, 100] {
            let mut rig = Rig::new(width, 24);
            rig.draw(world);
            rig.told(agent, Stage::Failed, "Look for it in Ghostty.", world);
            let footer = rig.footer(world);
            assert!(footer.contains("Look for it in Ghostty."), "{footer}");
        }
    });
}

#[test]
fn news_behind_how_a_stop_ended_is_kept_for_the_next_look() {
    with_world(|world| {
        let mut rig = Rig::new(80, 24);
        let plan = confirm_stop(&mut rig, world);
        ended(&mut rig, &plan, Stage::Done, "Stopped node.");
        let news = News {
            about: About::Jump(world.snapshot.sessions[0].agent),
            stage: Stage::Failed,
            said: "Couldn't find it.".into(),
        };
        rig.shell.told(news, Some(world));
        rig.shell.settled_at = Instant::now();
        rig.keys("1", world);
        let both = rig.footer(world);
        assert!(both.contains("Stopped node. "), "{both}");
        assert!(both.contains("Couldn't find it."), "{both}");
        read(&mut rig, world);
        rig.keys("4", world);
        let footer = rig.footer(world);
        assert!(!footer.contains("Stopped node."), "{footer}");
        assert!(footer.contains("Couldn't find it."), "{footer}");
    });
}

#[test]
fn keys_and_clicks_meant_for_the_stopping_dialog_do_not_act_on_its_result() {
    with_world(|world| {
        let mut rig = Rig::new(132, 40);
        let plan = confirm_stop(&mut rig, world);
        let (keys, said) = (plan.keys(), "An earlier try.".into());
        rig.shell.ended.push(Ended {
            keys,
            said,
            seen: Seen::default(),
        });
        rig.draw(world);
        rig.shell.pointer.pressed = Some(Action::Back);
        ended(&mut rig, &plan, Stage::Failed, "node is still running.");
        assert_eq!(
            rig.shell.pointer.pressed, None,
            "half a click is for nothing"
        );
        assert_eq!(rig.shell.unread().count(), 1, "Ctrl+C now would hide it");
        rig.key(KeyCode::Esc, world);
        rig.click(" Close ", world);
        assert_eq!(rig.shell.top(), Screen::Stop);
        let shown = rig.draw(world).join("\n");
        assert!(shown.contains("node is still running."), "{shown}");
        rig.shell.settled_at = Instant::now();
        rig.click(" Close ", world);
        assert_eq!(rig.shell.top(), Screen::Session);
    });
}

#[test]
fn ticks_that_come_to_match_a_stop_do_not_turn_the_dialog_into_it() {
    with_world(|world| {
        let mut rig = Rig::new(132, 40);
        open_stop_for_a_live_session(&mut rig, world);
        let whole = rig.shell.screens.stop.plan.clone().unwrap();
        let agent = whole.keys()[0];
        let plan = whole.without(&[agent].into()).unwrap();
        rig.shell.screens.stop.busy = Some(plan.clone());
        let toggle = crate::tui::screens::stop::Msg::Toggle(agent);
        rig.shell.apply(Action::StopDialog(toggle), world);
        let other = rig.draw(world).join("\n");
        assert!(other.contains("Still stopping"), "{other}");
        let (stage, said) = (Stage::Done, "Stopped 2 processes.".to_string());
        rig.shell.stopped(Stopped { plan, stage, said });
        assert_eq!(rig.shell.top(), Screen::Stop, "the user is still choosing");
        assert!(Instant::now() < rig.shell.armed_at);
    });
}

#[test]
fn a_stop_goes_on_without_its_dialog_and_no_second_one_is_sent() {
    with_world(|world| {
        let mut rig = Rig::new(132, 40);
        let plan = confirm_stop(&mut rig, world);
        rig.key(KeyCode::Esc, world);
        assert!(rig.footer(world).contains("Stopping "));
        rig.click(" Stop  ", world);
        let same = rig.draw(world).join("\n");
        assert!(same.contains("You can close this"), "the same stop: {same}");
        let again = Action::Stop(plan.clone());
        rig.shell.armed_at = Instant::now();
        assert_eq!(rig.shell.apply(again, world), Flow::Continue);
        rig.key(KeyCode::Esc, world);

        open_stop_for_a_live_session(&mut rig, world);
        rig.click("Yes, stop this agent", world);
        let other = rig.draw(world).join("\n");
        assert!(other.contains("Still stopping"), "{other}");
        let said = "Stopped node.".to_string();
        let stage = Stage::Done;
        rig.shell.stopped(Stopped { plan, stage, said });
        let other = rig.draw(world).join("\n");
        assert!(!other.contains("Still stopping"), "{other}");
        rig.key(KeyCode::Esc, world);
        assert!(rig.footer(world).contains("Stopped node."));
    });
}

#[test]
fn a_click_where_the_red_button_was_does_nothing_once_the_dialog_is_gone() {
    with_world(|world| {
        let esc = Event::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        let mut rig = Rig::new(132, 40);
        let stop = open_stop_for_a_helper(&mut rig, world);
        rig.shell.armed_at = Instant::now();
        rig.shell.on_event(esc, Some(world));
        let sent = click_at(&mut rig, stop, world);
        assert_eq!(sent, Flow::Continue, "closed with Esc, no frame in between");

        let stop = open_stop_for_a_helper(&mut rig, world);
        rig.shell.armed_at = Instant::now();
        rig.shell.on_event(Event::Resize(80, 24), Some(world));
        let sent = click_at(&mut rig, stop, world);
        assert_eq!(sent, Flow::Continue, "resized, no frame in between");
    });
}

fn press(code: KeyCode) -> Event {
    Event::Key(KeyEvent::new(code, KeyModifiers::NONE))
}

fn click_on(column: u16, row: u16) -> [Event; 2] {
    [MouseEventKind::Down, MouseEventKind::Up].map(|kind| {
        Event::Mouse(MouseEvent {
            kind: kind(MouseButton::Left),
            column,
            row,
            modifiers: KeyModifiers::NONE,
        })
    })
}

fn ends_on(open: char, events: &[Event], each: bool, world: &World) -> String {
    let mut rig = Rig::new(132, 40);
    rig.draw(world);
    rig.key(KeyCode::Char(open), world);
    if open != '/' {
        rig.click("Find an app", world);
        rig.draw(world);
    }
    for event in events {
        rig.shell.on_event(event.clone(), Some(world));
        if each {
            rig.draw(world);
        }
    }
    rig.draw(world).join("\n")
}

#[test]
fn what_follows_letters_in_a_batch_acts_on_what_they_left() {
    with_world(|world| {
        let mut ends = vec![vec![], vec![press(KeyCode::Backspace)]];
        ends.extend([KeyCode::Enter, KeyCode::Esc, KeyCode::Tab].map(|code| vec![press(code)]));
        ends.push(
            [KeyCode::Tab, KeyCode::Tab, KeyCode::Enter]
                .map(press)
                .into(),
        );
        ends.extend((4..36).map(|row| click_on(30, row).into()));
        for open in ['3', '/'] {
            for end in &ends {
                let mut events: Vec<Event> =
                    "node".chars().map(|c| press(KeyCode::Char(c))).collect();
                events.extend(end.iter().cloned());
                assert_eq!(
                    ends_on(open, &events, false, world),
                    ends_on(open, &events, true, world),
                    "{open:?} then {end:?}"
                );
            }
        }
    });
}

fn fields_after(keys: &[KeyEvent], world: &World) -> [String; 2] {
    ['3', '/'].map(|open| {
        let events: Vec<Event> = keys.iter().copied().map(Event::Key).collect();
        let shown = ends_on(open, &events, true, world);
        let (before, _) = shown.split_once('▏').expect("the cursor");
        let (_, text) = before.rsplit_once("/ ").expect("a field");
        text.to_owned()
    })
}

fn typed(text: &str) -> Vec<KeyEvent> {
    let key = |c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE);
    text.chars().map(key).collect()
}

#[test]
fn ctrl_u_clears_a_field_and_ctrl_w_takes_the_last_word() {
    let ctrl = |c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL);
    with_world(|world| {
        let after = |text: &str, key| {
            let mut keys = typed(text);
            keys.push(key);
            keys.extend(typed("x"));
            fields_after(&keys, world)
        };
        assert_eq!(after("two words", ctrl('u')), ["x"; 2]);
        assert_eq!(after("two words", ctrl('w')), ["two x"; 2]);
        assert_eq!(after("two words  ", ctrl('w')), ["two x"; 2]);
        assert_eq!(after("één ñandú", ctrl('w')), ["één x"; 2]);
        assert_eq!(after("", ctrl('w')), ["x"; 2]);
    });
}

#[test]
fn other_shortcuts_do_nothing_in_a_field() {
    let held = [
        KeyModifiers::CONTROL,
        KeyModifiers::ALT,
        KeyModifiers::CONTROL | KeyModifiers::ALT,
    ];
    with_world(|world| {
        for modifiers in held {
            let mut keys = typed("node");
            let known = |c: &char| modifiers == KeyModifiers::CONTROL && "cuw".contains(*c);
            let others = ('a'..='z').chain('0'..='9').filter(|c| !known(c));
            keys.extend(others.map(|c| KeyEvent::new(KeyCode::Char(c), modifiers)));
            assert_eq!(fields_after(&keys, world), ["node"; 2], "{modifiers:?}");
        }
    });
}

#[test]
fn characters_made_with_option_or_altgr_go_in() {
    let made = "@€[]{}|\\~#ñéßøł";
    let held = [
        KeyModifiers::NONE,
        KeyModifiers::ALT,
        KeyModifiers::CONTROL | KeyModifiers::ALT,
    ];
    with_world(|world| {
        for modifiers in held {
            let key = |c| KeyEvent::new(KeyCode::Char(c), modifiers);
            let keys: Vec<KeyEvent> = made.chars().map(key).collect();
            assert_eq!(fields_after(&keys, world), [made; 2], "{modifiers:?}");
        }
    });
}

#[test]
fn enter_on_a_fresh_stop_dialog_stops_nothing_and_the_focus_goes_back() {
    with_world(|world| {
        let mut rig = Rig::new(132, 40);
        open_stop_for_a_helper(&mut rig, world);
        let row = rig.shell.resume.clone();
        assert!(matches!(row, Some(Action::AskStop(_))));
        assert_eq!(rig.key(KeyCode::Enter, world), Flow::Continue);
        assert_eq!(rig.shell.top(), Screen::Session);
        assert_eq!(rig.shell.pointer.focus, row);
    });
}

#[test]
fn the_stop_session_button_keeps_the_focus_when_the_agent_starts_something() {
    with_world(|world| {
        let mut rig = Rig::new(132, 40);
        let agent = world.snapshot.sessions[0].agent;
        rig.shell.apply(Action::Session(agent), world);
        rig.click("Stop session", world);
        rig.key(KeyCode::Esc, world);
        let focus = rig.shell.pointer.focus.clone();
        let mut later = world.snapshot.clone();
        std::sync::Arc::make_mut(&mut later.sessions)[0]
            .descendants
            .pop();
        let world = &World {
            snapshot: &later,
            ..*world
        };
        rig.draw(world);
        assert!(focus.is_some_and(|focus| rig.shell.hits.find(&focus).is_some()));
    });
}

#[test]
fn a_screen_that_shows_nothing_to_press_takes_no_keys_but_quit() {
    with_world(|world| {
        let mut rig = Rig::new(132, 40);
        rig.keys("3", world);
        rig.click("Find an app", world);
        rig.resize(132, 11, world);
        rig.keys("5/", world);
        assert_eq!(rig.shell.top(), Screen::Tab(View::Processes));
        assert_eq!(rig.key(KeyCode::Char('q'), world), Flow::Quit);
    });
    let mut rig = Rig::new(80, 24);
    rig.shell.draw(&mut rig.buf, None);
    let slash = Event::Key(KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE));
    rig.shell.on_event(slash, None);
    assert_eq!(rig.shell.top(), Screen::Tab(View::Machine));
}

#[test]
fn an_absurdly_wide_terminal_does_not_panic() {
    with_world(|world| {
        let mut rig = Rig::new(u16::MAX, 12);
        rig.keys("12345", world);
    });
}

#[test]
fn the_stop_dialog_opens_at_its_top_after_an_earlier_one_was_scrolled() {
    with_world(|world| {
        let mut snapshot = world.snapshot.clone();
        let first = snapshot.orphans()[0].clone();
        let mut rows = snapshot.processes.rows.to_vec();
        let mut keys = Vec::new();
        for n in 0..30 {
            let mut row = first.clone();
            row.key.pid.0 = 60_000 + n;
            (row.exe, row.args) = (format!("tool-{n:02}"), None);
            keys.push(row.key);
            rows.push(row);
        }
        rows.sort_by_key(|row| row.key);
        snapshot.processes.rows = rows;
        let snapshot = &snapshot;
        let world = &World { snapshot, ..*world };
        let mut rig = Rig::new(80, 24);
        rig.shell.apply(Action::AskStop(keys.clone()), world);
        let top = rig.draw(world);
        assert!(top.join("\n").contains("tool-00"), "{top:#?}");
        rig.key(KeyCode::End, world);
        let end = rig.draw(world);
        assert!(end.join("\n").contains("tool-29") && end != top, "{end:#?}");
        rig.key(KeyCode::Esc, world);
        rig.shell.apply(Action::AskStop(keys), world);
        assert_eq!(rig.draw(world), top);
    });
}

#[test]
fn a_stop_plan_does_not_change_while_its_dialog_is_open() {
    with_world(|world| {
        let mut rig = Rig::new(132, 40);
        open_stop_for_a_live_session(&mut rig, world);
        let plan = rig.shell.screens.stop.plan.clone();
        let mut later = world.snapshot.clone();
        later.processes.rows.reverse();
        later.processes.rows.truncate(2);
        let world = World {
            snapshot: &later,
            ..*world
        };
        rig.draw(&world);
        assert_eq!(rig.shell.screens.stop.plan, plan);
    });
}

#[test]
fn a_resize_keeps_the_view_the_typed_text_and_the_ticks() {
    with_world(|world| {
        let mut rig = Rig::new(132, 40);
        open_stop_for_a_live_session(&mut rig, world);
        rig.click("Yes, stop this agent", world);
        let small = rig.resize(60, 20, world).join("\n");
        assert_eq!(rig.shell.top(), Screen::Stop);
        let confirm = Action::StopDialog(crate::tui::screens::stop::Msg::Confirm);
        assert!(
            rig.shell.hits.find(&confirm).is_some(),
            "the tick survives:\n{small}"
        );
        rig.key(KeyCode::Esc, world);
        rig.keys("3", world);
        rig.click("Find an app", world);
        rig.keys("node", world);
        let wide = rig.resize(208, 72, world).join("\n");
        assert_eq!(rig.shell.page(), Screen::Tab(View::Processes));
        assert!(wide.contains("/ node▏"), "{wide}");
    });
}

#[test]
fn a_terminal_that_is_too_small_says_so_and_recovers() {
    with_world(|world| {
        let mut rig = Rig::new(132, 40);
        rig.keys("4", world);
        let lines = rig.resize(39, 12, world);
        assert!(lines[0].starts_with("pitwall needs more room"));
        assert!(rig.shell.hits.order().is_empty());
        rig.resize(40, 12, world);
        assert_eq!(rig.shell.page(), Screen::Tab(View::Limits));
        assert!(!rig.shell.hits.order().is_empty());
    });
}

#[test]
fn the_wheel_scrolls_the_list_under_the_pointer() {
    with_world(|world| {
        let mut busy = world.snapshot.clone();
        let template = busy.processes.rows[0].clone();
        busy.processes.rows.extend((0..40).map(|i| {
            let mut row = template.clone();
            row.key.pid.0 = 90_000 + i;
            row.exe = format!("worker-{i}");
            row
        }));
        let world = &World {
            snapshot: &busy,
            ..*world
        };
        let mut rig = Rig::new(80, 24);
        rig.keys("3", world);
        let before = rig.draw(world);
        let at = rig.find("worker-1", world);
        assert!(rig.mouse(MouseEventKind::ScrollDown, at, world).1);
        let after = rig.draw(world);
        assert_ne!(after, before);
        assert_eq!(after[..7], before[..7], "the page itself stays put");
        assert!(
            !rig.mouse(MouseEventKind::ScrollDown, (0, 0), world).1,
            "over the header"
        );
    });
}

#[test]
fn a_short_terminal_scrolls_the_page_so_no_button_is_out_of_reach() {
    with_world(|world| {
        let mut rig = Rig::new(80, 16);
        let agent = world.snapshot.sessions[0].agent;
        rig.shell.apply(Action::Session(agent), world);
        let top = rig.draw(world);
        let body = (20, 8);
        assert!(rig.mouse(MouseEventKind::ScrollDown, body, world).1);
        assert_ne!(rig.draw(world), top);
        for _ in 0..40 {
            rig.key(KeyCode::Tab, world);
            let focus = rig.shell.pointer.focus.clone().unwrap();
            let target = rig.shell.hits.find(&focus).unwrap();
            let hidden_row = target.rect.is_empty() && target.home.is_none();
            assert!(
                hidden_row || target.rect.height > 0,
                "{focus:?} is off screen"
            );
        }
    });
}

fn with_ports(world: &World, agent: ProcKey, count: u64) -> Snapshot {
    let mut snapshot = world.snapshot.clone();
    let mut event = snapshot.events[0].clone();
    let events = (1..=count).map(|seq| {
        event.seq = seq;
        let port = 3000 + u16::try_from(seq).unwrap();
        event.kind = EventKind::PortExposed { agent, port };
        event.clone()
    });
    snapshot.events = events.collect::<Vec<_>>().into();
    snapshot
}

#[test]
fn the_focus_stays_in_sight_on_every_tab_of_a_short_terminal() {
    with_world(|world| {
        let agent = world.snapshot.sessions[0].agent;
        let snapshot = with_ports(world, agent, 20);
        let world = &World {
            snapshot: &snapshot,
            ..*world
        };
        for (tab, height) in ["1", "2", "3", "4", "5"]
            .into_iter()
            .flat_map(|tab| [12, 14, 17].map(|height| (tab, height)))
        {
            let mut rig = Rig::new(100, height);
            rig.keys(tab, world);
            for step in 0..50 {
                let key = if step < 25 {
                    KeyCode::Up
                } else {
                    KeyCode::Down
                };
                rig.key(key, world);
                rig.draw(world);
                let focus = rig.shell.pointer.focus.clone().unwrap();
                let at = rig.shell.hits.find(&focus).unwrap().rect;
                assert!(
                    !at.is_empty(),
                    "tab {tab}, {height} rows, {step}: {focus:?}"
                );
            }
        }
    });
}

#[test]
fn choosing_a_limit_further_down_brings_its_chart_into_sight() {
    with_world(|world| {
        let mut rig = Rig::new(80, 24);
        rig.shell.apply(Action::Go(View::Limits), world);
        let top = rig.draw(world);
        for _ in 0..12 {
            rig.key(KeyCode::Tab, world);
            rig.draw(world);
            if rig.shell.scroll > 0 {
                break;
            }
        }
        assert!(rig.shell.scroll > 0, "every limit fits: {top:#?}");
        rig.key(KeyCode::Enter, world);
        rig.draw(world);
        assert_eq!(rig.shell.scroll, 0);
    });
}

#[test]
fn every_size_paints_every_cell_and_keeps_the_footer_on_the_last_row() {
    with_world(|world| {
        for (width, height) in [(40, 12), (56, 40), (80, 24), (208, 72)] {
            let mut rig = Rig::new(width, height);
            for key in "12345?,/".chars() {
                rig.keys(&key.to_string(), world);
                rig.draw(world);
                if key == ',' {
                    continue;
                }
                let unpainted = rig
                    .buf
                    .content
                    .iter()
                    .filter(|cell| cell.bg == ratatui::style::Color::Reset);
                assert_eq!(unpainted.count(), 0, "{width}x{height} after {key}");
            }
            rig.key(KeyCode::Esc, world);
            let last = rig.draw(world).pop().unwrap();
            let footer = if width < 80 {
                "Activity"
            } else {
                "pitwall itself"
            };
            assert!(last.contains(footer), "{width}x{height}: {last:?}");
        }
    });
}

#[test]
fn before_the_first_snapshot_it_says_it_is_waiting_and_still_quits() {
    let mut rig = Rig::new(80, 24);
    rig.shell.draw(&mut rig.buf, None);
    let row: String = (0..80).map(|x| rig.buf[(x, 2)].symbol()).collect();
    assert!(row.contains(WAITING));
    let q = Event::Key(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE));
    assert_eq!(rig.shell.on_event(q, None).0, Flow::Quit);
}

#[test]
fn a_lost_daemon_shows_a_quiet_line_and_keeps_the_last_snapshot_on_screen() {
    with_world(|world| {
        let small = [(40, 12), (40, 30), (54, 29), (56, 40)];
        for (width, height) in small.into_iter().chain([(132, 40)]) {
            let mut rig = Rig::new(width, height);
            let before = rig.draw(world);
            rig.shell.online = false;
            let down = rig.draw(world);
            let says = down.iter().filter(|line| line.contains(RECONNECTING));
            assert_eq!(says.count(), 1, "{width}x{height}");
            rig.click("Limits", world);
            assert_eq!(rig.shell.page(), Screen::Tab(View::Limits));
            rig.click("Machine", world);
            assert_eq!(down[4], before[4], "the headline is still there");
            rig.shell.online = true;
            assert_eq!(rig.draw(world), before);
        }
    });
}

#[test]
fn what_came_of_a_save_shows_wherever_settings_is_scrolled_to() {
    with_world(|world| {
        let mut rig = Rig::new(80, 24);
        rig.keys(",", world);
        rig.shell.scroll = 20;
        rig.draw(world);
        assert_eq!(rig.shell.scroll, 20);
        let change = Change::Mouse(false);
        let flow = rig.shell.apply(Action::Save(change.clone()), world);
        assert_eq!(flow, Flow::Save(change));
        rig.shell.saved(Saving::Busy, Some(world));
        assert!(rig.draw(world).join("\n").contains(SAVING));
        rig.shell.saved(Saving::Done, Some(world));
        assert!(rig.draw(world).join("\n").contains("✓ Saved"));
        assert_eq!(rig.shell.scroll, 20, "the choice stays under the pointer");
        rig.shell
            .saved(Saving::Failed("the disk is full".into()), Some(world));
        assert!(rig.draw(world).join("\n").contains("the disk is full"));
    });
}

#[test]
fn a_save_that_fails_after_settings_was_left_is_still_told() {
    with_world(|world| {
        let mut rig = Rig::new(132, 40);
        let shown = |rig: &mut Rig| rig.draw(world).join("\n");
        rig.draw(world);
        rig.shell.apply(Action::Open(Overlay::Settings), world);
        rig.shell.saved(Saving::Busy, Some(world));
        rig.shell.apply(Action::Go(View::Machine), world);
        rig.shell.apply(Action::Open(Overlay::Settings), world);
        assert!(shown(&mut rig).contains("Saving…"), "it still goes on");

        rig.shell.apply(Action::Go(View::Machine), world);
        rig.shell
            .saved(Saving::Failed("the disk is full".into()), Some(world));
        assert!(shown(&mut rig).contains("the disk is full"));
        rig.shell.saved(Saving::Done, Some(world));
        assert!(shown(&mut rig).contains("the disk is full"), "unread");
        rig.shell
            .saved(Saving::Failed("the disk is full".into()), Some(world));
        rig.shell.apply(Action::Open(Overlay::Settings), world);
        assert!(shown(&mut rig).contains("the disk is full"));
    });
}

#[test]
fn events_count_as_seen_only_when_the_user_could_see_them() {
    with_world(|world| {
        let mut snapshot = world.snapshot.clone();
        let mut arrive = |rig: &mut Rig| {
            let mut events = snapshot.events.to_vec();
            let mut event = events.last().unwrap().clone();
            event.seq += 1;
            let newest = event.seq;
            events.push(event);
            snapshot.events = events.into();
            rig.shell.fed();
            let world = World {
                snapshot: &snapshot,
                ..*world
            };
            rig.draw(&world);
            rig.shell.presented(Some(&world));
            newest
        };
        let seen = |rig: &Rig| rig.shell.screens.activity.saved();
        let mut rig = Rig::new(132, 40);
        arrive(&mut rig);
        assert_eq!(seen(&rig), None, "on another tab");
        rig.keys("5", world);
        let first = arrive(&mut rig);
        assert_eq!(seen(&rig), Some(first), "on the open tab");

        rig.keys("/", world);
        arrive(&mut rig);
        assert_eq!(seen(&rig), Some(first), "a dialog covers the tab");
        rig.key(KeyCode::Esc, world);
        let second = arrive(&mut rig);
        assert_eq!(seen(&rig), Some(second));

        rig.shell.on_event(Event::FocusLost, Some(world));
        arrive(&mut rig);
        assert_eq!(seen(&rig), Some(second), "another window is in front");
        rig.shell.on_event(Event::FocusGained, Some(world));
        let third = arrive(&mut rig);
        assert_eq!(seen(&rig), Some(third), "the user came back");
    });
}

#[test]
fn end_and_home_go_to_the_bottom_and_the_top_of_a_long_list() {
    with_world(|world| {
        let agent = world.snapshot.sessions[0].agent;
        let snapshot = with_ports(world, agent, 60);
        let snapshot = &snapshot;
        let world = &World { snapshot, ..*world };
        for (width, height) in [(100, 30), (40, 12)] {
            let mut rig = Rig::new(width, height);
            rig.keys("5", world);
            let top = rig.draw(world);
            rig.key(KeyCode::End, world);
            let bottom = rig.draw(world);
            assert_ne!(bottom, top, "{width}x{height}");
            rig.key(KeyCode::PageDown, world);
            assert_eq!(rig.draw(world), bottom, "{width}x{height}: End is the end");
            rig.key(KeyCode::Home, world);
            assert_eq!(rig.draw(world), top, "{width}x{height}");
        }
    });
}

#[test]
fn the_header_stays_where_it_is_when_agents_start_and_stop_waiting() {
    with_world(|world| {
        let asked = world.snapshot.waiting()[0].clone();
        let places = |width: u16, waiting: u64| {
            let mut snapshot = world.snapshot.clone();
            let again = |n| {
                let mut session = asked.clone();
                session.agent.start += n;
                session
            };
            snapshot.sessions = (0..waiting).map(again).collect::<Vec<_>>().into();
            let snapshot = &snapshot;
            let mut rig = Rig::new(width, 24);
            let lines = rig.draw(&World { snapshot, ..*world });
            let seen = lines.join("\n");
            let at = |word: &str| seen.find(word).map(|byte| seen[..byte].chars().count());
            assert!(!lines[0].contains('…'), "{width}: {:?}", lines[0]);
            let name = lines[0].contains("pitwall").then_some(0);
            [
                name,
                at("Machine"),
                at("Agents"),
                at("Processes"),
                at("Limits"),
                at("Activity"),
                at("Settings"),
            ]
        };
        for width in (40..=60).chain(78..=90).chain([100, 119, 120, 132, 208]) {
            let calm = places(width, 0);
            assert!(calm[1..].iter().all(Option::is_some), "{width}: {calm:?}");
            assert_eq!(calm[0].is_some(), !(80..86).contains(&width), "{width}");
            for waiting in [1, 7, 12, 99, 150] {
                assert_eq!(places(width, waiting), calm, "{width} with {waiting}");
            }
        }
    });
}

#[test]
fn the_hint_and_what_pitwall_uses_are_whole_wherever_the_footer_shows_them() {
    with_world(|world| {
        for width in [80, 90, 100, 119, 120, 132, 208] {
            let mut rig = Rig::new(width, 24);
            let last = rig.draw(world).pop().unwrap();
            assert!(HINTS.iter().any(|hint| last.contains(hint)), "{last:?}");
            assert!(!last.contains('…'), "{last:?}");
            let cost = rig.shell.cost.unwrap();
            let share = format!("{} of {}", world.processor(cost.cpu), world.place());
            assert!(last.contains(&share), "{last:?}");
            assert!(last.contains(&words::memory(cost.mem)), "{last:?}");
        }
    });
}

#[test]
fn page_down_reads_a_long_list_and_what_it_hides_is_not_seen() {
    with_world(|world| {
        let mut agent = world.snapshot.sessions[0].agent;
        agent.start += 1;
        let snapshot = with_ports(world, agent, 60);
        let world = &World {
            snapshot: &snapshot,
            ..*world
        };
        let mut rig = Rig::new(100, 30);
        rig.keys("5", world);
        let top = rig.draw(world);
        rig.key(KeyCode::PageDown, world);
        assert_ne!(rig.draw(world), top);
        rig.shell.presented(Some(world));
        assert_eq!(rig.shell.screens.activity.saved(), None);
        rig.key(KeyCode::PageUp, world);
        assert_eq!(rig.draw(world), top);
        rig.key(KeyCode::PageDown, world);
        rig.keys("5", world);
        assert_eq!(rig.draw(world), top, "the open tab goes back to its top");
        rig.shell.presented(Some(world));
        assert_eq!(rig.shell.screens.activity.saved(), Some(60));
    });
}

#[test]
fn losing_focus_asks_the_daemon_to_slow_down() {
    let mut rig = Rig::new(80, 24);
    rig.shell.on_event(Event::FocusLost, None);
    assert!(!rig.shell.demand().focused);
    rig.shell.on_event(Event::FocusGained, None);
    assert!(rig.shell.demand().focused);
}

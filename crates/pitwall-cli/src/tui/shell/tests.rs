use pitwall_core::Snapshot;
use pitwall_core::snapshot::{EventKind, ProcKey, ProcScope};
use pitwall_core::units::{Bytes, Cores};

use super::*;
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

    fn key(&mut self, code: KeyCode, world: &World) -> Flow {
        let event = Event::Key(KeyEvent::new(code, KeyModifiers::NONE));
        let (flow, _) = self.shell.on_event(event, Some(world));
        self.draw(world);
        flow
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
        for key in ["1", "2", "3", "4", "5"] {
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
        assert_eq!(rig.shell.top(), Screen::Tab(View::Processes));
        rig.keys("2", world);
        let demand = rig.shell.demand();
        assert_eq!(
            (demand.processes, demand.usage_visible),
            (ProcScope::SessionsOnly, false)
        );
        rig.keys("5", world);
        assert_eq!(rig.shell.top(), Screen::Tab(View::Activity));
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
            rig.shell.top(),
            Screen::Tab(View::Machine),
            "released elsewhere"
        );
        rig.mouse(MouseEventKind::Up(MouseButton::Left), limits, world);
        assert_eq!(rig.shell.top(), Screen::Tab(View::Machine), "never pressed");
        rig.click("Limits", world);
        assert_eq!(rig.shell.top(), Screen::Tab(View::Limits));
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
        assert_eq!(rig.shell.top(), Screen::Tab(View::Agents));
        for _ in 0..7 {
            rig.key(KeyCode::Tab, world);
        }
        rig.key(KeyCode::BackTab, world);
        rig.key(KeyCode::Enter, world);
        assert_eq!(
            rig.shell.top(),
            Screen::Settings,
            "Settings follows the tabs"
        );
        rig.key(KeyCode::Esc, world);
        assert_eq!(rig.shell.top(), Screen::Tab(View::Agents));
    });
}

#[test]
fn a_screen_that_shows_nothing_to_press_takes_no_keys_but_quit() {
    with_world(|world| {
        let mut rig = Rig::new(132, 40);
        rig.keys("3", world);
        rig.resize(132, 11, world);
        rig.keys("5", world);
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
fn a_terminal_that_is_too_small_says_so_and_recovers() {
    with_world(|world| {
        let mut rig = Rig::new(132, 40);
        rig.keys("4", world);
        let lines = rig.resize(39, 12, world);
        assert!(lines[0].starts_with("pitwall needs more room"));
        assert!(rig.shell.hits.order().is_empty());
        rig.resize(40, 12, world);
        assert_eq!(rig.shell.top(), Screen::Tab(View::Limits));
        assert!(!rig.shell.hits.order().is_empty());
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
fn every_size_paints_every_cell_and_keeps_the_footer_on_the_last_row() {
    with_world(|world| {
        for (width, height) in [(40, 12), (56, 40), (80, 24), (208, 72)] {
            let mut rig = Rig::new(width, height);
            for key in "12345,".chars() {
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
            assert_eq!(rig.shell.top(), Screen::Tab(View::Limits));
            rig.click("Machine", world);
            assert_eq!(down[4], before[4], "the headline is still there");
            rig.shell.online = true;
            assert_eq!(rig.draw(world), before);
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
            assert!(calm.iter().all(Option::is_some), "{width}: {calm:?}");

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
fn losing_focus_asks_the_daemon_to_slow_down() {
    let mut rig = Rig::new(80, 24);
    rig.shell.on_event(Event::FocusLost, None);
    assert!(!rig.shell.demand().focused);
    rig.shell.on_event(Event::FocusGained, None);
    assert!(rig.shell.demand().focused);
}

#[test]
fn a_short_terminal_scrolls_the_page_so_no_button_is_out_of_reach() {
    with_world(|world| {
        let mut rig = Rig::new(80, 16);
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

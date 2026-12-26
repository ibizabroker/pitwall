use std::sync::Arc;

use pitwall_core::Snapshot;
use pitwall_core::snapshot::{ProcKey, ProcScope, Process};
use pitwall_core::units::{Bytes, Cores, Pid, UnixMillis, Watts};

use super::{Msg, State, draw, update};
use crate::config::Config;
use crate::tui::History;
use crate::tui::actions::Action;
use crate::tui::screens::World;
use crate::tui::screens::testing::{config, fixture, sweep};
use crate::tui::ui::testing::Bench;
use crate::tui::ui::{Size, TextEdit};

const ME: u32 = 501;

fn process(pid: u32, exe: &str, uid: u32, cpu: f32, mem_mb: u64) -> Process {
    let mut process = fixture().processes.rows.remove(0);
    process.key = ProcKey {
        pid: Pid(pid),
        start: 1_797_990_000_000_000 + u64::from(pid),
    };
    process.started_at = UnixMillis(1_797_990_000_000 + u64::from(pid));
    (process.ppid, process.uid) = (Pid(1), uid);
    (process.exe, process.args) = (exe.into(), Some(String::new()));
    (process.cpu, process.mem) = (Cores(cpu), Bytes(mem_mb << 20));
    process
}

struct Rig {
    bench: Bench,
    state: State,
    snapshot: Snapshot,
    config: Config,
}

impl Rig {
    fn new(width: u16, height: u16) -> Self {
        let mut rig = Self {
            bench: Bench::new(width, height),
            state: State::default(),
            snapshot: fixture(),
            config: config(),
        };
        Arc::make_mut(&mut rig.snapshot.host).logical_cores = 10;
        rig.snapshot.processes.scope = ProcScope::All;
        rig.add([
            process(900, "pitwall", ME, 0.004, 7),
            process(7000, "Google Chrome", ME, 0.10, 500),
            process(7001, "Google Chrome Helper (Renderer)", ME, 0.20, 300),
            process(7002, "Google Chrome Helper (GPU)", ME, 0.10, 200),
            process(7100, "WindowServer", 88, 0.24, 310),
            process(7200, "Blender", ME, 4.0, 1600),
        ]);
        rig
    }

    fn add<const N: usize>(&mut self, more: [Process; N]) {
        self.snapshot.processes.rows.extend(more);
        self.snapshot.processes.rows.sort_by_key(|row| row.key);
    }

    fn with<T>(&mut self, run: impl FnOnce(&mut Bench, &mut State, &World) -> T) -> T {
        let history = History::default();
        let world = World {
            snapshot: &self.snapshot,
            history: &history,
            config: &self.config,
            me: ME,
        };
        run(&mut self.bench, &mut self.state, &world)
    }

    fn lines(&mut self) -> Vec<String> {
        self.with(|bench, state, world| {
            let area = bench.buf.area;
            let size = Size::of(area.width + 4, area.height + 5);
            bench.draw(size, |ui| draw(ui, area, state, world));
            bench.lines()
        })
    }

    fn text(&mut self) -> String {
        self.lines().join("\n")
    }

    fn action(&mut self, label: &str) -> Action {
        let lines = self.lines();
        let places = lines.iter().zip(0u16..).flat_map(|(line, y)| {
            let columns = line.match_indices(label);
            columns.map(move |(byte, _)| (line[..byte].chars().count(), y))
        });
        let hits = &self.bench.hits;
        let target = places
            .filter_map(|(x, y)| hits.at(u16::try_from(x).ok()?, y))
            .next();
        let target = target.unwrap_or_else(|| panic!("no {label:?} in:\n{}", lines.join("\n")));
        target.action.clone()
    }

    fn click(&mut self, label: &str) {
        match self.action(label) {
            Action::Processes(msg) => self.send(msg),
            other => panic!("{label:?} does {other:?}"),
        }
    }

    fn send(&mut self, msg: Msg) {
        let next = self.with(|_, state, world| update(state, msg, world));
        assert_eq!(next, None);
    }

    fn find(&mut self, words: &str) {
        self.send(Msg::ClearFind);
        for c in words.chars() {
            self.send(Msg::Find(TextEdit::Insert(c)));
        }
    }

    fn names(&mut self) -> Vec<String> {
        let lines = self.lines();
        let head = lines.iter().position(|line| line.contains("Belongs to"));
        let list = lines.iter().skip(head.expect("the headings") + 2);
        let names = list.map(|line| {
            let row: String = line.chars().skip(3).take(26).collect();
            let row = row.trim_start_matches([' ', '▸', '▾', '▀']);
            row.split("  ").next().unwrap_or_default().to_string()
        });
        names.filter(|name| !name.is_empty()).collect()
    }

    fn heading(&mut self) -> String {
        let lines = self.lines();
        let heading = lines.iter().find(|line| line.contains("Belongs to"));
        heading.expect("the headings").clone()
    }

    fn power(&mut self, watts: Option<Watts>) {
        let rows = &mut self.snapshot.processes.rows;
        rows.iter_mut().for_each(|row| row.power = watts);
    }

    fn row(&mut self, pid: u32) -> &mut Process {
        let rows = &mut self.snapshot.processes.rows;
        rows.iter_mut().find(|row| row.key.pid == Pid(pid)).unwrap()
    }
}

#[test]
fn fits_every_size() {
    sweep(|ui, area, world| draw(ui, area, &State::default(), world));
}

#[test]
fn an_app_and_its_helpers_are_one_row_that_unfolds() {
    let mut rig = Rig::new(128, 35);
    let lines = rig.lines();
    let row = lines.iter().find(|line| line.contains("▸ Chrome")).unwrap();
    assert!(row.contains("3 processes"), "{row}");
    assert!(row.contains("4%") && row.contains("1.0 GB"), "{row}");
    assert!(!rig.text().contains("Chrome web page"));
    rig.click("Chrome 3 processes");
    let text = rig.text();
    assert!(text.contains("Chrome web page"), "{text}");
    rig.click("Chrome 3 processes");
    assert!(!rig.text().contains("Chrome web page"), "folded again");
}

#[test]
fn an_agents_own_browser_is_not_mixed_with_yours() {
    let mut rig = Rig::new(128, 35);
    let key = rig.row(7002).key;
    Arc::make_mut(&mut rig.snapshot.sessions)[0]
        .descendants
        .push(key);
    let names = rig.names();
    for name in ["Chrome 2 processes", "Chrome graphics"] {
        assert!(names.contains(&name.to_string()), "{names:?}");
    }
}

#[test]
fn a_desktop_app_named_like_an_agent_does_not_swallow_it() {
    let mut rig = Rig::new(128, 35);
    rig.add([
        process(8000, "Claude", ME, 0.0, 50),
        process(8001, "Claude Helper", ME, 0.0, 50),
    ]);
    let names = rig.names();
    assert!(names.contains(&"Claude 2 processes".into()), "{names:?}");
    assert_eq!(names.iter().filter(|name| *name == "Claude").count(), 2);
}

#[test]
fn typing_finds_by_name_real_name_project_process_id_and_port() {
    let mut rig = Rig::new(128, 35);
    for (words, found) in [
        ("DEV SERVER", "Dev server"),
        ("windowserver", "Window drawing"),
        ("blend", "Blender"),
        ("7200", "Blender"),
        (":8811", "Agent tool server"),
    ] {
        rig.find(words);
        let names = rig.names();
        let all = names.iter().all(|name| name.starts_with(found));
        assert!(all && !names.is_empty(), "{words}: {names:?}");
    }
    rig.find("shop");
    assert_eq!(rig.names().len(), 3, "the agent and what it started");
    rig.find("zzz");
    assert!(rig.text().contains("Nothing matches “zzz”"));
    rig.click("Clear");
    assert!(rig.text().contains("Blender is using the most"));
}

#[test]
fn a_search_from_another_screen_shows_in_the_field() {
    let mut rig = Rig::new(128, 35);
    rig.send(Msg::Only("Chrome".into()));
    assert!(rig.text().contains("/ Chrome"));
    assert_eq!(rig.names(), ["Chrome 3 processes"]);
}

#[test]
fn the_filters_say_how_many_and_show_only_those() {
    let mut rig = Rig::new(128, 35);
    rig.click("Leftovers 1");
    assert!(rig.text().contains("1 process left running"));
    assert!(rig.text().contains("Left by blog"));
    assert_eq!(rig.names().len(), 1);
    rig.click("Using a port 3");
    assert_eq!(rig.names().len(), 3);
    rig.click("From agents 6");
    assert_eq!(rig.names().len(), 6);
}

#[test]
fn a_heading_sorts_and_a_second_click_reverses_it() {
    let mut rig = Rig::new(128, 35);
    assert!(rig.text().contains("Processor ▼"));
    rig.click("Memory");
    assert_eq!(rig.names()[0], "Blender");
    rig.click("Memory ▼");
    assert!(rig.text().contains("Memory ▲"));
    assert_eq!(rig.names()[0], "pitwall");
    rig.click("Port");
    let names = rig.names();
    assert!(names[0].starts_with("Dev server"), "{names:?}");
    rig.click("Port ▲");
    let names = rig.names();
    assert!(
        names[0].starts_with("Agent tool server"),
        ":8811, {names:?}"
    );
}

#[test]
fn a_sort_by_power_falls_back_to_the_processor_while_no_process_has_a_value() {
    let mut rig = Rig::new(204, 67);
    rig.power(None);
    rig.row(7100).power = Some(Watts(1.5));
    rig.click("Power");
    assert!(rig.names()[0].starts_with("Window drawing"));
    rig.power(None);
    assert!(!rig.heading().contains("Power"), "{}", rig.heading());
    assert!(rig.heading().contains("Processor ▼"), "{}", rig.heading());
    assert_eq!(rig.names()[0], "Blender");
    rig.click("Processor ▼");
    assert!(rig.heading().contains("Processor ▲"), "{}", rig.heading());
    assert_ne!(rig.names()[0], "Blender");
}

#[test]
fn another_accounts_copy_of_an_app_is_a_row_of_its_own() {
    let mut rig = Rig::new(128, 35);
    rig.add([process(6900, "Google Chrome", 1002, 0.0, 900)]);
    let names = rig.names();
    assert!(names.contains(&"Chrome 3 processes".into()), "{names:?}");
    assert!(names.contains(&"Chrome".into()), "{names:?}");
}

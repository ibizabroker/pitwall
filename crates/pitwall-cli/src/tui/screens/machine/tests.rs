use std::sync::Arc;

use pitwall_core::Snapshot;
use pitwall_core::snapshot::{
    BatteryState, CoreClass, CoreClassUsage, MemoryPressure, PressureLevel, ProcKey, ProcScope,
    Process, SessionState, System,
};
use pitwall_core::units::{Bytes, Celsius, Cores, Percent, Pid, UnixMillis};
use ratatui::layout::Rect;

use super::*;
use crate::tui::History;
use crate::tui::graphics::Mark;
use crate::tui::history::Series;
use crate::tui::screens::View;
use crate::tui::screens::testing::{config, fixture};
use crate::tui::ui::testing::{Bench, Kind, sweep};
use crate::tui::ui::{Size, Tier, Underlay};

fn process(pid: u32, exe: &str, cores: f32, megabytes: u64) -> Process {
    let mut process = fixture().processes.rows.remove(0);
    process.key = ProcKey {
        pid: Pid(pid),
        start: 1,
    };
    (process.exe, process.args) = (exe.into(), None);
    (process.cpu, process.mem) = (Cores(cores), Bytes(megabytes << 20));
    process
}

fn calm() -> Snapshot {
    let mut snapshot = fixture();
    snapshot.processes.scope = ProcScope::All;
    snapshot.processes.rows.extend([
        process(9001, "Google Chrome", 0.2, 500),
        process(9002, "Google Chrome Helper (Renderer)", 0.3, 700),
        process(9003, "Google Chrome Helper (GPU)", 0.1, 300),
    ]);
    snapshot.processes.rows.sort_by_key(|row| row.key);
    level(&mut snapshot, PressureLevel::Normal);
    snapshot
}

fn level(snapshot: &mut Snapshot, level: PressureLevel) {
    let memory = snapshot.system.memory.as_mut().unwrap();
    memory.pressure = MemoryPressure::Level { level };
}

fn heat(snapshot: &mut Snapshot, degrees: f32) {
    snapshot.system.thermal.as_mut().unwrap().cpu = Some(Celsius(degrees));
}

fn busy(snapshot: &mut Snapshot, percent: f32) {
    snapshot.system.cpu.as_mut().unwrap().usage = Percent::new(percent);
}

fn charge(snapshot: &mut Snapshot, percent: f32, state: BatteryState) {
    let battery = snapshot.system.battery.as_mut().unwrap();
    (battery.charge, battery.state) = (Percent::new(percent), state);
}

fn without_leftovers(snapshot: &mut Snapshot) {
    Arc::make_mut(&mut snapshot.sessions)
        .retain(|session| !matches!(session.state, SessionState::Ended { .. }));
}

fn view(snapshot: &Snapshot, width: u16, height: u16) -> Bench {
    let (mut history, config) = (History::default(), config());
    history.push(snapshot);
    let world = World {
        snapshot,
        history: &history,
        config: &config,
        me: 501,
    };
    let mut bench = Bench::new(width - 4, 64.max(height));
    let area = Rect::new(0, 0, width - 4, height - 5);
    bench.draw(Size::of(width, height), |ui| {
        draw(ui, area, &State::default(), &world)
    });
    bench
}

fn title(snapshot: &Snapshot) -> String {
    let line = view(snapshot, 132, 40).lines()[0].clone();
    line.split("   ").next().unwrap_or_default().to_string()
}

fn click(bench: &Bench, label: &str) -> Option<Action> {
    let lines = bench.lines();
    let (x, y) = (0u16..).zip(&lines).find_map(|(y, line)| {
        let at = line.find(label)?;
        Some((u16::try_from(line[..at].chars().count()).ok()?, y))
    })?;
    bench.hits.at(x, y).map(|target| target.action.clone())
}

fn sweep_snapshot(snapshot: &Snapshot) {
    let (mut history, config) = (History::default(), config());
    history.push(snapshot);
    let world = World {
        snapshot,
        history: &history,
        config: &config,
        me: 501,
    };
    sweep(Kind::Page, |ui, area| {
        draw(ui, area, &State::default(), &world)
    });
}

#[test]
fn fits_every_size() {
    crate::tui::screens::testing::sweep(|ui, area, world| draw(ui, area, &State::default(), world));
    let mut low = calm();
    charge(&mut low, 9.0, on_battery(40));
    let mut hot = calm();
    heat(&mut hot, 97.0);
    let mut nothing = calm();
    nothing.system = System::default();
    nothing.processes.rows.clear();
    nothing.sessions = Arc::default();
    for snapshot in [low, hot, nothing, crowd()] {
        sweep_snapshot(&snapshot);
    }
}

fn crowd() -> Snapshot {
    let mut crowd = many_cores(64);
    crowd.system.gpus = vec![crowd.system.gpus[0].clone(); 8];
    let sessions = Arc::make_mut(&mut crowd.sessions);
    let first = sessions[0].clone();
    for pid in 20_000..20_030 {
        let mut session = first.clone();
        session.agent = ProcKey {
            pid: Pid(pid),
            start: 1,
        };
        session.descendants.clear();
        let folder = format!("決済サービス-international-storefront-localisation-{pid}");
        session.repo.as_mut().unwrap().root = folder.into();
        sessions.push(session);
        crowd.processes.rows.push(process(pid, "claude", 0.5, 900));
    }
    crowd
}

fn many_cores(count: u16) -> Snapshot {
    let mut snapshot = calm();
    let cpu = snapshot.system.cpu.as_mut().unwrap();
    cpu.cores = (0..count).map(|_| Percent::new(100.0)).collect();
    cpu.classes = vec![CoreClassUsage {
        class: CoreClass::Uniform,
        core_ids: (0..count).collect(),
        usage: Percent::new(100.0),
    }];
    snapshot
}

#[test]
fn the_headline_names_the_most_important_true_problem() {
    let mut mac = calm();
    assert_eq!(title(&mac), "Your Mac is running well");
    charge(&mut mac, 18.0, on_battery(40));
    assert_eq!(title(&mac), "The battery is running low");
    busy(&mut mac, 97.0);
    assert_eq!(title(&mac), "The processor is flat out");
    heat(&mut mac, 92.0);
    assert_eq!(title(&mac), "The processor is hot");
    level(&mut mac, PressureLevel::Warning);
    assert_eq!(title(&mac), "Memory is getting tight");
    level(&mut mac, PressureLevel::Critical);
    assert_eq!(title(&mac), "Memory is almost full");
}

#[test]
fn the_panel_of_the_problem_comes_first() {
    let row = |snapshot: &Snapshot, label: &str| {
        let lines = view(snapshot, 132, 40).lines();
        lines
            .iter()
            .position(|line| line.starts_with(&format!("  {label}")))
    };
    let mut mac = calm();
    assert!(row(&mac, "Memory") < row(&mac, "Processor"));
    heat(&mut mac, 92.0);
    assert!(row(&mac, "Processor") < row(&mac, "Memory"));
}

#[test]
fn a_row_opens_its_session_or_the_processes() {
    let mac = calm();
    let screen = view(&mac, 132, 40);
    assert_eq!(
        click(&screen, "shop "),
        Some(Action::Session(mac.sessions[0].agent))
    );
    let processes = Action::Go(View::Processes);
    assert_eq!(click(&screen, "Chrome "), Some(processes));
    let line = screen
        .lines()
        .into_iter()
        .find(|line| line.contains("Chrome "));
    assert!(
        line.unwrap().contains("1.5 GB"),
        "the app and its helpers together"
    );
}

#[test]
fn freeing_memory_is_offered_only_when_something_was_left_behind() {
    let mut mac = calm();
    let leftover = mac.orphans()[0].key;
    for (width, height) in [(208, 72), (132, 40), (100, 30), (80, 24)] {
        let screen = view(&mac, width, height);
        let ask = Some(Action::AskStop(vec![leftover]));
        assert_eq!(click(&screen, "Free up 200 MB"), ask, "at {width}x{height}");
        let seen = screen
            .lines()
            .iter()
            .position(|line| line.contains("Free up"));
        assert!(
            seen.unwrap() < usize::from(height) - 3,
            "in sight at {width}x{height}"
        );
    }
    without_leftovers(&mut mac);
    assert!(!view(&mac, 132, 40).text().contains("Free up"));
}

#[test]
fn what_is_unknown_is_left_out() {
    let mut mac = calm();
    let whole = view(&mac, 132, 40).text();
    for part in [
        "Battery",
        "Graphics",
        "Power",
        "Network",
        "Heat",
        "turns a minute",
    ] {
        assert!(whole.contains(part), "{part}");
    }
    let system = &mut mac.system;
    (system.battery, system.power, system.fans) = (None, None, None);
    system.gpus.clear();
    system.thermal = None;
    let bare = view(&mac, 132, 40).text();
    for part in ["Battery", "Graphics", "Power", "Heat", "fan"] {
        assert!(!bare.contains(part), "{part}");
    }
    assert!(bare.contains("Memory and the processor are fine."));
}

#[test]
fn every_core_is_shown_however_many_there_are() {
    let screen = view(&many_cores(8), 132, 40).text();
    assert!(!screen.contains("Fast cores") && screen.contains("100%"));
    let screen = view(&many_cores(64), 132, 40).text();
    assert_eq!(screen.matches('▇').count(), 64);
}

#[test]
fn nobody_is_blamed_before_all_processes_are_known() {
    let mut mac = calm();
    assert!(view(&mac, 132, 40).text().contains("is using the most"));
    mac.processes.scope = ProcScope::SessionsOnly;
    assert!(!view(&mac, 132, 40).text().contains("is using the most"));
}

#[test]
fn two_sessions_in_one_project_are_told_apart_by_branch() {
    let mut mac = calm();
    let sessions = Arc::make_mut(&mut mac.sessions);
    let (first, second) = (sessions[0].repo.clone(), &mut sessions[1]);
    second.repo = first;
    second.repo.as_mut().unwrap().branch = Some("main".into());
    let screen = view(&mac, 132, 40);
    assert!(screen.text().contains("Claude, main"));
    let open = Some(Action::Session(mac.sessions[1].agent));
    assert_eq!(click(&screen, "Claude, main"), open);
}

#[test]
fn every_chart_says_what_its_top_and_bottom_are_and_what_it_shows_now() {
    let mut mac = calm();
    let mut history = History::default();
    for (seconds, degrees) in [(0, 50.0), (60, 71.0), (120, 85.0)] {
        mac.system.thermal.as_mut().unwrap().at.0 = seconds * 1000;
        heat(&mut mac, degrees);
        history.push(&mac);
    }
    let mut bench = Bench::new(34, 12);
    let trend = trend::Trend {
        series: &history.heat,
        floor: 30.0,
        ceiling: 110.0,
        tone: crate::tui::ui::Tone::Mint,
        unit: "°",
    };
    let area = Rect::new(0, 0, 34, 12);
    bench.draw(Size::of(34, 12), |ui| trend.draw(ui, area));
    let lines = bench.lines();
    assert!(lines[0].starts_with("110°") && lines[10].starts_with(" 30°"));
    assert_eq!(lines[11].trim(), "50° 2 minutes ago     85° now");
}

fn drawn(seconds: impl IntoIterator<Item = u64>) -> [String; 2] {
    let mut series = Series::default();
    for second in seconds {
        series.push(UnixMillis(second * 1000), 50.0);
    }
    let trend = trend::Trend {
        series: &series,
        floor: 0.0,
        ceiling: 100.0,
        tone: crate::tui::ui::Tone::Mint,
        unit: "%",
    };
    let mut bench = Bench::new(66, 8);
    let area = Rect::new(0, 0, 66, 8);
    let mut draw = |tier| {
        bench.tier = tier;
        bench.draw(Size::of(66, 8), |ui| trend.draw(ui, area));
        (bench.lines(), std::mem::take(&mut bench.under))
    };
    let lines = draw(Tier::Standard).0;
    let cells = lines[5].chars().skip(5);
    let cells = cells.map(|c| if c == ' ' { ' ' } else { '#' }).collect();
    let under = draw(Tier::Rich).1;
    let [Underlay::Plot { marks, .. }] = &under[..] else {
        panic!("one plot");
    };
    let lined = |column: u8| {
        let x = f32::from(column) / 60.0;
        marks.iter().any(|mark| match mark {
            Mark::Line { points, .. } | Mark::Area { points, .. } => {
                let (from, to) = (points[0].0, points[points.len() - 1].0);
                (from - 0.001..=to + 0.001).contains(&x)
            }
            Mark::Dot { .. } => false,
        })
    };
    let image = (0..=60).map(|column| if lined(column) { '#' } else { ' ' });
    [cells, image.collect()]
}

#[test]
fn a_chart_is_blank_where_nothing_was_read() {
    let seconds = (0..=60).chain(120..=180);
    let gap = format!("{}{}{}", "#".repeat(21), " ".repeat(19), "#".repeat(21));
    assert_eq!(drawn(seconds), [gap.clone(), gap]);
    let seconds = (0..=60).chain([120]).chain(180..=240);
    let [line, blank] = ["#".repeat(16), " ".repeat(14)];
    let alone = format!("{line}{blank}#{blank}{line}");
    assert_eq!(drawn(seconds), [alone.clone(), alone]);
}

#[test]
fn a_slow_or_changing_pace_leaves_no_gap_in_a_chart() {
    let whole = || ["#".repeat(61), "#".repeat(61)];
    assert_eq!(drawn((0..=300).step_by(60)), whole(), "one a minute");
    let slower = (0..=60).chain((70..=180).step_by(10));
    assert_eq!(drawn(slower), whole(), "another interval in the settings");
    for pace in [1, 2] {
        let front = |from: u64| (from..=from + 60).step_by(pace);
        let behind = (60..=180).step_by(5 * pace);
        let seconds = front(0).chain(behind).chain(front(180));
        assert_eq!(drawn(seconds), whole(), "in the background and back");
        let glance = front(0).chain(front(60 + 5 * pace as u64));
        assert_eq!(drawn(glance), whole(), "in the background for a moment");
    }
}

#[test]
fn a_process_that_becomes_another_program_gets_its_new_name() {
    let mut names = users::Names::default();
    let mut names_in = |snapshot: &Snapshot| -> Vec<String> {
        let (history, config) = (History::default(), config());
        let world = World {
            snapshot,
            history: &history,
            config: &config,
            me: 501,
        };
        let users = users::users(&world, None, &mut names);
        users.into_iter().map(|user| user.name).collect()
    };
    let mut mac = calm();
    let shown = |names: &[String], name: &str| names.iter().any(|n| n == name);
    mac.processes.rows.push(process(9100, "Spotify", 0.1, 90));
    mac.processes.rows.sort_by_key(|row| row.key);
    assert!(shown(&names_in(&mac), "Spotify"));
    let row = mac
        .processes
        .rows
        .iter_mut()
        .find(|row| row.exe == "Spotify");
    row.unwrap().exe = "Slack".into();
    let after = names_in(&mac);
    assert!(shown(&after, "Slack") && !shown(&after, "Spotify"));
}

fn on_battery(minutes: u32) -> BatteryState {
    BatteryState::Discharging {
        empty_in_s: Some(minutes * 60),
    }
}

#[test]
fn an_almost_empty_battery_goes_before_every_other_problem() {
    let mut mac = calm();
    heat(&mut mac, 95.0);
    let memory = [
        (PressureLevel::Warning, "Memory is getting tight"),
        (PressureLevel::Critical, "Memory is almost full"),
    ];
    for (pressure, words) in memory {
        level(&mut mac, pressure);
        charge(&mut mac, 18.0, on_battery(40));
        assert_eq!(title(&mac), words, "a low battery can wait");
        charge(&mut mac, 3.0, BatteryState::Charging { full_in_s: None });
        assert_eq!(title(&mac), words, "a charging battery is no problem");
        charge(&mut mac, 3.0, on_battery(4));
        assert_eq!(title(&mac), "The battery is almost empty");
        for (width, height) in [(208, 72), (132, 40), (80, 24)] {
            let screen = view(&mac, width, height).text();
            assert!(screen.contains("3% left, about 4 min. Plug it in now."));
            let second = format!("{words} too. The processor is hot, but only 38% busy.");
            assert!(screen.contains(&second), "at {width}x{height}");
        }
    }
}

#[test]
fn one_hot_reading_changes_neither_the_headline_nor_the_heat() {
    let mut mac = calm();
    let mut history = History::default();
    for (seconds, degrees) in [(0, 60.0), (2, 62.0), (4, 80.0), (6, 92.0)] {
        mac.system.thermal.as_mut().unwrap().at.0 = seconds * 1000;
        heat(&mut mac, degrees);
        history.push(&mac);
    }
    let config = config();
    let world = World {
        snapshot: &mac,
        history: &history,
        config: &config,
        me: 501,
    };
    let mut bench = Bench::new(128, 64);
    let area = Rect::new(0, 0, 128, 35);
    let state = State::default();
    bench.draw(Size::of(132, 40), |ui| draw(ui, area, &state, &world));
    let screen = bench.text();
    assert!(screen.contains("is running well") && screen.contains("92° Warm"));
}

#[test]
fn full_memory_is_a_problem_even_when_the_system_does_not_judge_it() {
    let mut linux = calm();
    let memory = linux.system.memory.as_mut().unwrap();
    memory.pressure = MemoryPressure::Unknown;
    memory.used = Bytes(memory.total.0 / 100 * 99);
    assert_eq!(title(&linux), "Memory is almost full");
}

#[test]
fn freeing_memory_counts_all_that_stops_with_a_leftover() {
    let mut mac = calm();
    let leftover = mac.orphans()[0].key;
    let mut child = process(9200, "node", 0.0, 100);
    (child.ppid, child.key.start) = (leftover.pid, leftover.start + 1);
    mac.processes.rows.push(child);
    mac.processes.rows.sort_by_key(|row| row.key);
    let screen = view(&mac, 208, 72);
    assert!(screen.text().contains("Stop 2 leftovers"));
    let ask = Some(Action::AskStop(vec![leftover]));
    assert_eq!(click(&screen, "Free up 300 MB"), ask);
    assert_eq!(click(&screen, "Leftovers "), ask, "the row asks the same");
}

#[test]
fn freeing_memory_is_not_offered_when_it_would_stop_an_agent_or_nothing() {
    let mut mac = calm();
    let leftover = mac.orphans()[0].key;
    let agent = mac.sessions[0].agent;
    let rows = &mut mac.processes.rows;
    let running = rows.iter_mut().find(|row| row.key == agent).unwrap();
    let before = running.ppid;
    running.ppid = leftover.pid;
    assert!(agent.start >= leftover.start, "a child starts later");
    assert!(!view(&mac, 132, 40).text().contains("Free up"));
    let rows = &mut mac.processes.rows;
    rows.iter_mut().find(|row| row.key == agent).unwrap().ppid = before;
    let theirs = rows.iter_mut().find(|row| row.key == leftover).unwrap();
    theirs.uid = 0;
    assert!(!view(&mac, 132, 40).text().contains("Free up"));
}

#[test]
fn a_leftover_that_keeps_the_processor_busy_is_not_behind_see_it() {
    let mut mac = calm();
    let leftover = mac.orphans()[0].key;
    let rows = &mut mac.processes.rows;
    rows.iter_mut().find(|row| row.key == leftover).unwrap().cpu = Cores(9.0);
    let screen = view(&mac, 132, 40);
    assert!(screen.text().contains("Leftovers are using the most"));
    assert!(!screen.text().contains("See it"));
    let ask = Some(Action::AskStop(vec![leftover]));
    assert_eq!(click(&screen, "Stop them"), ask);
}

#[test]
fn every_list_is_ranked_by_what_its_panel_is_about() {
    let mut mac = calm();
    let mut add = |pid, name, cores, megabytes, watts| {
        let mut row = process(pid, name, cores, megabytes);
        row.power = Some(pitwall_core::units::Watts(watts));
        mac.processes.rows.push(row);
    };
    add(9300, "Slack", 0.1, 30_000, 0.1);
    add(9301, "Spotify", 9.0, 10, 0.2);
    add(9302, "Blender", 0.2, 20, 30.0);
    mac.processes.rows.sort_by_key(|row| row.key);
    let first = |snapshot: &Snapshot, nth: usize| {
        let lines = view(snapshot, 208, 72).lines();
        let mut lists = (0..lines.len()).filter(|y| lines[*y].contains("Who is using it"));
        let row = &lines[lists.nth(nth).unwrap() + 2];
        row.split_whitespace().next().unwrap().to_string()
    };
    assert_eq!(
        (first(&mac, 0), first(&mac, 1)),
        ("Slack".into(), "Spotify".into())
    );
    charge(&mut mac, 15.0, on_battery(40));
    assert_eq!(first(&mac, 0), "Blender");
}

#[test]
fn power_adds_up_to_the_same_number_in_the_text_and_the_chart() {
    let mut mac = calm();
    let power = mac.system.power.as_mut().unwrap();
    (power.system, power.package, power.gpu, power.ane) = (None, None, None, None);
    power.cpu = Some(pitwall_core::units::Watts(9.0));
    power.ram = Some(pitwall_core::units::Watts(6.0));
    let mut history = History::default();
    history.push(&mac);
    assert_eq!(history.power.values().collect::<Vec<_>>(), [15.0]);
    assert!(view(&mac, 132, 40).text().contains("15 W"));
}

use std::sync::Arc;

use pitwall_core::Snapshot;
use pitwall_core::snapshot::{Forecast, ForecastOutcome, LiveCheckState, WindowState};
use pitwall_core::units::{Percent, UnixMillis};

use super::page::{Msg, Pressed, State, draw, update};
use crate::config::Config;
use crate::tui::actions::Action;
use crate::tui::screens::testing::{fixture, sweep, with_world};
use crate::tui::screens::{Overlay, World};
use crate::tui::ui::Size;
use crate::tui::ui::testing::Bench;

fn page(size: (u16, u16), state: &State, snapshot: &Snapshot, config: &Config) -> Bench {
    let mut bench = Bench::new(size.0 - 4, 200);
    with_world(|world| {
        let world = World {
            snapshot,
            config,
            ..*world
        };
        let area = ratatui::layout::Rect {
            height: size.1 - 5,
            ..bench.buf.area
        };
        bench.draw(Size::of(size.0, size.1), |ui| draw(ui, area, state, &world));
    });
    bench
}

fn text(snapshot: &Snapshot) -> String {
    page((132, 40), &State::default(), snapshot, &Config::default()).text()
}

fn action_at(bench: &Bench, label: &str) -> Action {
    let lines = bench.lines();
    let (x, y) = lines
        .iter()
        .zip(0u16..)
        .find_map(|(line, y)| {
            let byte = line.find(label)?;
            Some((u16::try_from(line[..byte].chars().count()).unwrap(), y))
        })
        .unwrap_or_else(|| panic!("no {label:?} in:\n{}", lines.join("\n")));
    bench.hits.at(x, y).expect("a target").action.clone()
}

fn now() -> UnixMillis {
    let mut now = UnixMillis(0);
    with_world(|world| now = world.now());
    now
}

fn quiet(mut snapshot: Snapshot) -> Snapshot {
    Arc::make_mut(&mut snapshot.sessions).clear();
    Arc::make_mut(&mut snapshot.usage).clear();
    snapshot
}

#[test]
fn fits_every_size() {
    for pressed in [None, Some(Pressed::ByMouse), Some(Pressed::ByKey)] {
        sweep(|ui, area, world| draw(ui, area, &State { pressed }, world));
    }
    let empty = quiet(fixture());
    sweep(|ui, area, world| {
        let world = World {
            snapshot: &empty,
            ..*world
        };
        draw(ui, area, &State::default(), &world);
    });
}

#[test]
fn start_shows_without_scrolling_and_every_link_is_drawn() {
    let sizes = (24..=72)
        .step_by(4)
        .flat_map(|rows| [80, 100, 119, 120, 132, 170, 208].map(|cols| (cols, rows)));
    for size in sizes {
        let bench = page(size, &State::default(), &fixture(), &Config::default());
        let start = bench.hits.find(&Action::Back).expect("Start");
        assert!(start.rect.bottom() <= size.1 - 5, "{size:?}: {start:?}");
        let settings = bench.hits.find(&Action::Open(Overlay::Settings));
        assert!(!settings.expect("Change this").rect.is_empty(), "{size:?}");
    }
}

#[test]
fn what_is_not_real_is_called_an_example() {
    let empty = text(&quiet(fixture()));
    assert!(empty.contains("No agents are open"), "{empty}");
    assert_eq!(empty.matches("An example").count(), 3, "{empty}");
    assert!(!text(&fixture()).contains("An example"));
    let bench = page(
        (132, 40),
        &State::default(),
        &quiet(fixture()),
        &Config::default(),
    );
    let acts = |action: &&Action| matches!(action, Action::Jump(_) | Action::AskStop(_));
    assert!(
        !bench.hits.order().iter().any(acts),
        "an example does nothing"
    );
}

#[test]
fn only_a_click_says_that_the_mouse_works() {
    let mut state = State::default();
    let bench = page((132, 40), &state, &fixture(), &Config::default());
    let click = action_at(&bench, "Click here");
    let by_key = Action::Welcome(Msg::Test(Pressed::ByKey));
    assert!(bench.hits.order().contains(&&by_key), "Tab reaches it");
    assert!(!bench.hits.order().contains(&&click), "but not as a click");
    for (action, says) in [(by_key, "Your keys work"), (click, "Your mouse works")] {
        let Action::Welcome(msg) = action else {
            panic!("{action:?}")
        };
        with_world(|world| assert_eq!(update(&mut state, msg, world), None));
        let shown = page((132, 40), &state, &fixture(), &Config::default()).text();
        assert!(shown.contains(says), "{shown}");
    }
}

#[test]
fn with_the_mouse_off_it_says_how_to_turn_it_on() {
    let mut config = Config::default();
    config.mouse = false;
    let bench = page((132, 40), &State::default(), &fixture(), &config);
    assert!(bench.text().contains("The mouse is off"));
    assert!(!bench.text().contains("Click here"));
    let settings = Action::Open(Overlay::Settings);
    assert!(bench.hits.order().contains(&&settings));
}

#[test]
fn what_pitwall_reads_follows_the_settings() {
    let mut config = Config::default();
    let reads = |snapshot: &Snapshot, config: &Config| {
        page((132, 40), &State::default(), snapshot, config).text()
    };
    let (on, off) = ("For fresh limits it runs", "Fresh limits are off");
    config.daemon.settings.live_checks = true;
    assert!(reads(&quiet(fixture()), &config).contains(on));
    config.daemon.settings.live_checks = false;
    assert!(reads(&quiet(fixture()), &config).contains(off));
    let mut running = fixture();
    let usage = Arc::make_mut(&mut running.usage);
    let next_at = now();
    usage[0].live_check = LiveCheckState::Scheduled { next_at };
    assert!(reads(&running, &config).contains(on), "the daemon decides");
    let usage = Arc::make_mut(&mut running.usage);
    usage
        .iter_mut()
        .for_each(|a| a.live_check = LiveCheckState::Off);
    config.daemon.settings.live_checks = true;
    assert!(reads(&running, &config).contains(off), "the daemon decides");
}

#[test]
fn before_the_first_reading_it_does_not_say_that_nothing_is_open() {
    let mut snapshot = quiet(fixture());
    snapshot.processes.at = None;
    let shown = text(&snapshot);
    assert!(shown.contains("Looking for agents on this Mac"), "{shown}");
    assert!(!shown.contains("None open") && !shown.contains("No agents"));
}

fn limits(windows: &[(f32, Option<ForecastOutcome>)]) -> String {
    let mut snapshot = fixture();
    let usage = Arc::make_mut(&mut snapshot.usage);
    usage.truncate(1);
    let like = usage[0].windows[0].clone();
    usage[0].windows = windows
        .iter()
        .map(|(share, outcome)| {
            let mut window = like.clone();
            if let WindowState::Known {
                reading, forecast, ..
            } = &mut window.state
            {
                reading.used = Percent::new(*share);
                *forecast = outcome.clone().map(|outcome| Forecast {
                    burn_per_hour: 1.0,
                    outcome,
                });
            }
            window
        })
        .collect();
    text(&snapshot)
}

fn in_hours(hours: i64) -> Option<ForecastOutcome> {
    let now = i64::try_from(now().0).unwrap();
    let at = UnixMillis(u64::try_from(now + hours * 3_600_000).unwrap());
    Some(ForecastOutcome::RunsOutAt { at })
}

#[test]
fn a_limit_is_only_described_as_far_as_it_is_known() {
    let lasts = Some(ForecastOutcome::LastsUntilReset);
    for (share, outcome, says) in [
        (99.0, None, "Too early to say"),
        (100.0, None, "Used up"),
        (100.0, in_hours(-1), "Used up"),
        (97.0, in_hours(-1), "About to run out"),
        (40.0, lasts, "Not about to run out"),
    ] {
        let shown = limits(&[(share, outcome)]);
        assert!(shown.contains(says), "{says} in {shown}");
    }
}

#[test]
fn the_limit_that_stops_the_user_first_is_shown() {
    let shown = limits(&[(80.0, in_hours(48)), (60.0, in_hours(1))]);
    assert!(shown.contains("60% used"), "{shown}");
    let shown = limits(&[(45.0, in_hours(1)), (100.0, None), (99.0, None)]);
    assert!(shown.contains("100% used"), "{shown}");
}

use std::time::Duration;

use pitwall_core::snapshot::Threshold;
use ratatui::layout::Rect;

use super::{Msg, State, draw, update};
use crate::config::{Change, Config, GraphicsChoice, ThemeChoice};
use crate::tui::actions::Action;
use crate::tui::saving::Saving;
use crate::tui::screens::World;
use crate::tui::screens::testing::{sweep, with_world};
use crate::tui::ui::Size;
use crate::tui::ui::testing::Bench;

fn page(size: (u16, u16), state: &State, config: &Config) -> Bench {
    let mut bench = Bench::new(size.0 - 4, 200);
    with_world(|world| {
        let world = World { config, ..*world };
        let area = Rect {
            height: size.1 - 5,
            ..bench.buf.area
        };
        bench.draw(Size::of(size.0, size.1), |ui| draw(ui, area, state, &world));
    });
    bench
}

fn shown(config: &Config) -> String {
    page((132, 40), &State::default(), config).text()
}

#[test]
fn fits_every_size() {
    let failed = State {
        said: Some(Saving::Failed(
            "Not saved: /home/me/.config/pitwall/config.toml: permission denied".into(),
        )),
        ..State::default()
    };
    for (state, config) in [
        (State::default(), Config::default()),
        (failed, Config::default()),
        (State::default(), held()),
    ] {
        sweep(|ui, area, world| {
            let world = World {
                config: &config,
                ..*world
            };
            draw(ui, area, &state, &world);
        });
    }
}

#[test]
fn a_tick_marks_every_current_choice() {
    let text = shown(&Config::default());
    for ticked in [
        "✓ Racing green",
        "✓ Automatic",
        "✓ 2 minutes",
        "✓ On",
        "✓ Off",
    ] {
        assert!(text.contains(ticked), "{ticked} in {text}");
    }
    let mut config = Config::default();
    config.theme = ThemeChoice::Paper;
    let text = shown(&config);
    assert!(text.contains("✓ Paper") && !text.contains("✓ Racing green"));
}

#[test]
fn every_choice_saves_what_it_says() {
    let bench = page((132, 40), &State::default(), &Config::default());
    let changes = [
        Change::Theme(ThemeChoice::Terminal),
        Change::Graphics(GraphicsChoice::Off),
        Change::Interval(Duration::from_secs(5)),
        Change::IdleExit(Duration::from_secs(3600)),
        Change::LiveChecks(false),
        Change::ShowAccountEmail(true),
        Change::FullCmd(true),
        Change::Mouse(false),
    ];
    let order = bench.hits.order();
    for change in changes {
        let action = Action::Save(change);
        assert!(
            order.contains(&&action),
            "{action:?} is in reach of the keys"
        );
    }
}

#[test]
fn a_level_is_added_and_taken_away() {
    let mut config = Config::default();
    let all = config.daemon.saved.settings.thresholds.clone();
    let press = |config: &Config| {
        let mut next = None;
        with_world(|world| {
            let world = World { config, ..*world };
            next = update(&mut State::default(), Msg::Alert(all[0]), &world);
        });
        match next {
            Some(Action::Save(Change::Thresholds(next))) => next,
            other => panic!("{other:?}"),
        }
    };
    config.daemon.saved.settings.thresholds = press(&config);
    assert_eq!(config.daemon.saved.settings.thresholds, all[1..]);
    assert_eq!(press(&config), all, "in order again");
    config.daemon.saved.settings.thresholds = vec![];
    assert!(shown(&config).contains("pitwall marks no limit"));
}

#[test]
fn a_value_from_the_file_that_is_no_usual_choice_gets_its_own() {
    let mut config = Config::default();
    config.daemon.saved.settings.interval = Duration::from_secs(3);
    let text = shown(&config);
    assert!(text.contains("✓ 3 seconds"), "{text}");
    assert!(text.find("2 seconds") < text.find("3 seconds"), "in order");
}

#[test]
fn a_save_that_failed_says_why_until_one_works() {
    let mut state = State::default();
    with_world(|world| {
        let why = "config.toml: permission denied".to_string();
        update(&mut state, Msg::Saved(Saving::Failed(why)), world);
    });
    let text = page((132, 40), &state, &Config::default()).text();
    assert!(text.contains("That did not go through") && text.contains("permission denied"));
    with_world(|world| {
        update(&mut state, Msg::Saved(Saving::Done), world);
    });
    let text = page((132, 40), &state, &Config::default()).text();
    assert!(!text.contains("That did not go through"));
}

#[test]
fn with_the_mouse_off_the_way_back_is_a_key_away() {
    let mut config = Config::default();
    config.mouse = false;
    let bench = page((132, 40), &State::default(), &config);
    assert!(bench.text().contains("arrow keys and press Enter"));
    let off = Action::Save(Change::Mouse(false));
    let on = Action::Save(Change::Mouse(true));
    assert_eq!(bench.hits.step(Some(&off), false), Some(on));
}

#[test]
fn a_click_on_a_picture_of_a_look_chooses_it() {
    let bench = page((132, 40), &State::default(), &Config::default());
    let paper = Action::Save(Change::Theme(ThemeChoice::Paper));
    let targets = bench.hits.targets().iter();
    let mut areas = targets.filter(|t| t.action == paper).map(|t| t.rect);
    let picture = areas.find(|rect| rect.height > 3).expect("a picture");
    let hit = bench.hits.at(picture.x + 3, picture.y + 3);
    assert_eq!(hit.map(|target| &target.action), Some(&paper));
}

fn held() -> Config {
    #[derive(clap::Parser)]
    struct Args {
        #[command(flatten)]
        config: crate::config::ConfigArgs,
    }
    let args = "pitwall --config /dev/null --theme paper --no-mouse --thresholds 75 --interval 1500ms \
                --idle-exit 90s --no-live-checks --show-account-email --full-cmd";
    let args: Args = clap::Parser::parse_from(args.split_whitespace());
    crate::config::load(&args.config).unwrap()
}

#[test]
fn with_an_option_in_use_the_ticks_and_the_levels_follow_the_file() {
    let config = held();
    assert_eq!(config.daemon.thresholds, [Threshold::P75]);
    let text = shown(&config);
    assert!(text.contains("✓ 1 second") && !text.contains("1.5 seconds"));
    with_world(|world| {
        let world = World {
            config: &config,
            ..*world
        };
        let next = update(&mut State::default(), Msg::Alert(Threshold::P75), &world);
        let kept = Threshold::ALL.into_iter().filter(|t| *t != Threshold::P75);
        let kept = Change::Thresholds(kept.collect());
        assert_eq!(next, Some(Action::Save(kept)));
    });
}

#[test]
fn the_pressed_button_waits_until_its_choice_is_saved() {
    let mut state = State::default();
    let config = Config::default();
    with_world(|world| {
        state.asked_for(&Change::Interval(Duration::from_secs(5)));
        update(&mut state, Msg::Saved(Saving::Busy), world);
    });
    let text = page((132, 40), &state, &config).text();
    assert!(text.contains("Saving…") && text.contains("… 5 seconds"));
    with_world(|world| {
        let saves = update(&mut state, Msg::Alert(Threshold::P75), world);
        let Some(Action::Save(change)) = saves else {
            panic!("{saves:?}");
        };
        state.asked_for(&change);
    });
    let text = page((132, 40), &state, &config).text();
    assert!(text.contains("… 75%") && !text.contains("… 5 seconds"));
    with_world(|world| {
        update(&mut state, Msg::Saved(Saving::Done), world);
    });
    let text = page((132, 40), &state, &config).text();
    assert!(text.contains("✓ Saved") && !text.contains('…'));
}

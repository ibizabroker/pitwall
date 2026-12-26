use std::sync::Arc;

use pitwall_core::snapshot::{
    Cost, Forecast, ForecastOutcome, LiveCheckError, LiveCheckState, Pace, Reading, ReadingSource,
    ResetTime, Session, UsagePoint, UsageWindow, WindowKind, WindowState,
};
use pitwall_core::units::{Percent, Pid, UnixMillis, Usd};
use pitwall_core::{DaemonConfig, DaemonSettings, Snapshot};

use super::*;
use crate::config::Config;
use crate::tui::History;
use crate::tui::graphics::Mark;
use crate::tui::screens::testing::{fixture, sweep};
use crate::tui::ui::testing::Bench;
use crate::tui::ui::{Size, Tier, Underlay};

const HOUR: u64 = 3_600_000;
const DAY: u64 = 24 * HOUR;
const NOW: u64 = 1_797_259_320_000;

fn state() -> State {
    State {
        picked: None,
        clock: Clock(|_| 0),
    }
}

fn window(kind: WindowKind, length: u64, gone: u64, used: f32, out: u64) -> UsageWindow {
    let start = NOW - gone;
    let outcome = match out {
        0 => ForecastOutcome::LastsUntilReset,
        at => ForecastOutcome::RunsOutAt { at: UnixMillis(at) },
    };
    let point = |i: u64| UsagePoint {
        at: UnixMillis(start + gone * i / 40),
        used: Percent::new(used * i as f32 / 40.0),
    };
    UsageWindow {
        kind,
        length_s: Some(u32::try_from(length / 1000).unwrap()),
        state: WindowState::Known {
            reading: Reading {
                used: Percent::new(used),
                resets_at: Some(ResetTime::Reported {
                    at: UnixMillis(start + length),
                }),
                source: ReadingSource::ClaudeLiveCheck,
                observed_at: UnixMillis(NOW),
            },
            pace: Some(Pace {
                elapsed: Percent::from_ratio(gone, length),
            }),
            forecast: Some(Forecast {
                burn_per_hour: used / (gone as f32 / HOUR as f32),
                outcome,
            }),
        },
        history: (0..=40).map(point).collect(),
    }
}

fn week() -> UsageWindow {
    let gone = 18 * HOUR + HOUR / 2;
    window(
        WindowKind::ClaudeSevenDay,
        7 * DAY,
        gone,
        43.0,
        NOW + 24 * HOUR,
    )
}

fn five_hours() -> UsageWindow {
    window(WindowKind::ClaudeFiveHour, 5 * HOUR, 111 * 60_000, 18.0, 0)
}

fn with(windows: Vec<UsageWindow>) -> Snapshot {
    let mut snapshot = fixture();
    snapshot.taken_at = UnixMillis(NOW);
    let mut usage = snapshot.usage.to_vec();
    for account in &mut usage {
        account.windows.clear();
        account.extra = None;
        account.live_check = LiveCheckState::Off;
    }
    usage[0].windows = windows;
    usage[0].live_check = LiveCheckState::Scheduled {
        next_at: UnixMillis(NOW + 45_000),
    };
    snapshot.usage = usage.into();
    snapshot
}

fn on<T>(snapshot: &Snapshot, config: &Config, run: impl FnOnce(&World) -> T) -> T {
    run(&World {
        snapshot,
        history: &History::default(),
        config,
        me: 501,
    })
}

fn screen(snapshot: &Snapshot, state: &State, width: u16) -> Bench {
    let mut bench = Bench::new(width, 64);
    let area = Rect::new(0, 0, width, 60);
    on(snapshot, &Config::default(), |world| {
        bench.draw(Size::of(width + 4, 64), |ui| draw(ui, area, state, world));
    });
    bench
}

fn words_of(bench: &Bench) -> String {
    bench
        .text()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn reads(snapshot: &Snapshot) -> String {
    words_of(&screen(snapshot, &state(), 72))
}

fn known(window: &mut UsageWindow) -> (&mut Reading, &mut Option<Pace>, &mut Option<Forecast>) {
    match &mut window.state {
        WindowState::Known {
            reading,
            pace,
            forecast,
        } => (reading, pace, forecast),
        _ => panic!("the window is known"),
    }
}

#[track_caller]
fn assert_says(text: &str, wanted: &[&str]) {
    for wanted in wanted {
        assert!(text.contains(wanted), "no {wanted:?} in:\n{text}");
    }
}

#[test]
fn fits_every_size() {
    sweep(|ui, area, world| draw(ui, area, &State::default(), world));
}

#[test]
fn a_week_that_runs_out_is_the_headline_and_says_what_to_do() {
    let text = reads(&with(vec![five_hours(), week()]));
    assert_says(
        &text,
        &[
            "Claude's week runs out tomorrow",
            "Around 2:45 PM, if you keep going at this pace.",
            "It renews on Sunday at 8:12 PM, 5 days later.",
            "Claude week 43% used",
            "Now, 43%",
            "No Claude until it renews",
            "To make it last, use Claude about one sixth as much as you have so far.",
            "You used 43% in the first 18 hours. What is left comes to about 9% a day.",
            "Fine. It lasts until it renews at 5:51 PM, in 3 h 9 min.",
        ],
    );
}

#[test]
fn the_limit_that_runs_out_first_leads_and_a_used_up_one_leads_them_all() {
    let mut soon = five_hours();
    known(&mut soon).2.as_mut().unwrap().outcome = ForecastOutcome::RunsOutAt {
        at: UnixMillis(NOW + HOUR),
    };
    let text = reads(&with(vec![week(), soon.clone()]));
    assert_says(&text, &["Claude's 5 hours run out around 3:45 PM"]);
    let mut empty = week();
    known(&mut empty).0.used = Percent::new(100.0);
    let text = reads(&with(vec![soon, empty]));
    assert_says(
        &text,
        &[
            "Claude's week is used up",
            "It renews on Sunday at 8:12 PM.",
            "That is in 6 days.",
            "Claude 5 hours 18%",
            "Runs out around 3:45 PM, before it renews.",
        ],
    );
    assert!(!text.contains("To make it last"), "{text}");
}

#[test]
fn a_click_on_another_limit_puts_it_in_the_big_chart() {
    let snapshot = with(vec![five_hours(), week()]);
    let mut state = state();
    let bench = screen(&snapshot, &state, 100);
    let shown = bench
        .hits
        .order()
        .into_iter()
        .find_map(|action| match action {
            Action::Limits(msg @ Msg::Show(_)) => Some(msg.clone()),
            _ => None,
        });
    on(&snapshot, &Config::default(), |world| {
        assert_eq!(update(&mut state, shown.unwrap(), world), None);
    });
    let text = words_of(&screen(&snapshot, &state, 100));
    assert_says(
        &text,
        &[
            "Claude's week runs out tomorrow",
            "Claude 5 hours 18% used",
            "You can keep using Claude as you do now.",
        ],
    );
    on(&snapshot, &Config::default(), |world| {
        update(&mut state, Msg::Shown, world);
    });
    let text = words_of(&screen(&snapshot, &state, 100));
    assert_says(&text, &["Claude week 43% used"]);
}

#[test]
fn advice_is_left_out_when_the_readings_cannot_support_it() {
    let mut no_forecast = week();
    *known(&mut no_forecast).2 = None;
    let early = window(
        WindowKind::ClaudeSevenDay,
        7 * DAY,
        2 * HOUR,
        9.0,
        NOW + DAY,
    );
    let mut no_renewal = week();
    let (reading, pace, _) = known(&mut no_renewal);
    (reading.resets_at, *pace) = (None, None);
    let renewed = UsageWindow {
        state: WindowState::Renewed {
            renewed_at: UnixMillis(NOW - DAY),
            last: known(&mut week()).0.clone(),
        },
        history: Vec::new(),
        ..week()
    };
    for window in [no_forecast, early, no_renewal, renewed] {
        let text = reads(&with(vec![window]));
        for advice in ["To make it last", "You used", "You can keep"] {
            assert!(!text.contains(advice), "{text}");
        }
    }
}

#[test]
fn a_fast_half_hour_is_compared_with_itself_when_the_average_is_fine() {
    let mut late = window(
        WindowKind::ClaudeSevenDay,
        7 * DAY,
        5 * DAY,
        60.0,
        NOW + 10 * HOUR,
    );
    known(&mut late).2.as_mut().unwrap().burn_per_hour = 4.0;
    let text = reads(&with(vec![late]));
    let advice = "use Claude about one fifth as much as in the last half hour.";
    assert_says(&text, &[advice]);
}

#[test]
fn renewed_and_old_readings_never_pass_for_the_present() {
    let mut old = five_hours();
    old.history.clear();
    let (reading, _, forecast) = known(&mut old);
    reading.observed_at = UnixMillis(NOW - 80 * 60_000);
    *forecast = None;
    let renewed = UsageWindow {
        state: WindowState::Renewed {
            renewed_at: UnixMillis(NOW - DAY),
            last: known(&mut week()).0.clone(),
        },
        history: Vec::new(),
        ..week()
    };
    let text = reads(&with(vec![old, renewed.clone()]));
    assert_says(
        &text,
        &[
            "No limit is about to run out",
            "18%. Read 1 h 20 min ago",
            "Dotted: not recorded",
            "Renewed yesterday at 2:42 PM. Nothing read since.",
        ],
    );
    assert!(!text.contains("Now,") && !text.contains("43%"), "{text}");
    let text = reads(&with(vec![renewed]));
    assert_says(&text, &["Your limits have renewed"]);
}

#[test]
fn an_old_reading_is_not_held_against_the_time_that_passed_since() {
    let mut old = window(WindowKind::ClaudeFiveHour, 5 * HOUR, HOUR, 40.0, 0);
    let (reading, pace, forecast) = known(&mut old);
    reading.observed_at = UnixMillis(NOW - 2 * HOUR);
    *pace = Some(Pace {
        elapsed: Percent::new(60.0),
    });
    *forecast = None;
    let text = reads(&with(vec![week(), old]));
    assert_says(&text, &["Claude 5 hours 40%", "Read 2 h ago."]);
    assert!(!text.contains("even pace:"), "{text}");
}

#[test]
fn a_renewal_worked_out_from_the_first_reading_is_only_the_latest_it_can_be() {
    let mut guess = five_hours();
    let (reading, _, _) = known(&mut guess);
    let Some(ResetTime::Reported { at }) = reading.resets_at else {
        panic!("the agent reported it");
    };
    reading.resets_at = Some(ResetTime::Inferred { at });
    let text = reads(&with(vec![week(), guess.clone()]));
    assert_says(&text, &["It lasts until it renews by 5:51 PM, in"]);
    let text = reads(&with(vec![guess]));
    assert_says(&text, &["Renews by today, 5:51 PM"]);
    assert!(!text.contains("in the first") && !text.contains("Even pace"));
}

#[test]
fn a_time_rounded_past_midnight_belongs_to_the_next_day() {
    let mut late = week();
    let five_to_midnight = UnixMillis(NOW + DAY + 9 * HOUR + 13 * 60_000);
    known(&mut late).2.as_mut().unwrap().outcome = ForecastOutcome::RunsOutAt {
        at: five_to_midnight,
    };
    let text = reads(&with(vec![late]));
    assert_says(&text, &["runs out on Wednesday Around 12 AM"]);
    assert_says(&text, &["Runs out Wednesday, 12 AM"]);
}

#[test]
fn not_every_limit_lasts_while_one_is_unread() {
    let unread = UsageWindow {
        state: WindowState::Unknown,
        ..week()
    };
    let text = reads(&with(vec![five_hours(), unread.clone()]));
    assert_says(&text, &["No limit is about to run out"]);
    let text = reads(&with(vec![unread]));
    assert_says(&text, &["Your limits can't be read"]);
    let text = reads(&with(Vec::new()));
    assert_says(&text, &["No limits have been read yet"]);
}

#[test]
fn a_window_of_unknown_length_shows_only_what_was_read() {
    let mut window = window(WindowKind::CodexPrimary, DAY, 3 * HOUR, 20.0, 0);
    window.length_s = None;
    let (reading, pace, forecast) = known(&mut window);
    (reading.resets_at, *pace, *forecast) = (None, None, None);
    let text = reads(&with(vec![window]));
    assert_says(&text, &["Claude limit 20% used", "Now, 20%"]);
    for unknown in ["Even pace", "Renews", "Dashed"] {
        assert!(!text.contains(unknown), "{text}");
    }
}

#[test]
fn the_day_labels_follow_the_users_clock_when_it_changes() {
    const BACK: u64 = 1_793_523_600_000;
    let clock = Clock(|at| {
        if at < 1_793_523_600 {
            -7 * 3600
        } else {
            -8 * 3600
        }
    });
    let mut window = week();
    window.history.clear();
    let (reading, _, forecast) = known(&mut window);
    *forecast = None;
    reading.observed_at = UnixMillis(BACK + 6 * HOUR);
    reading.resets_at = Some(ResetTime::Reported {
        at: UnixMillis(BACK + 3 * DAY),
    });
    let mut snapshot = with(vec![window]);
    snapshot.taken_at = UnixMillis(BACK + 6 * HOUR);
    let state = State {
        picked: None,
        clock,
    };
    let text = words_of(&screen(&snapshot, &state, 160));
    assert_says(
        &text,
        &["Thu Fri Sat Sun Mon Tue", "Renews Wednesday, 1 AM"],
    );
}

#[test]
fn accounts_of_one_agent_are_told_apart() {
    let mut snapshot = with(vec![week()]);
    let mut usage = snapshot.usage.to_vec();
    usage[1].windows = vec![five_hours()];
    snapshot.usage = usage.into();
    let text = reads(&snapshot);
    assert_says(
        &text,
        &[
            "Claude's week (claude) runs out",
            "Claude 5 hours (claude-work)",
        ],
    );
}

#[test]
fn the_freshness_card_says_when_the_next_check_comes_and_what_went_wrong() {
    let mut snapshot = with(vec![week()]);
    let text = reads(&snapshot);
    let os = "this Mac.";
    assert_says(
        &text,
        &[
            "Read under a minute ago. Next check in under a minute.",
            "A check runs Claude's own command on",
            os,
        ],
    );
    let mut usage = snapshot.usage.to_vec();
    usage[0].live_check = LiveCheckState::Failed {
        next_at: UnixMillis(NOW + 30 * 60_000),
        failures: 1,
        error: LiveCheckError::NotLoggedIn,
    };
    snapshot.usage = usage.into();
    let text = reads(&snapshot);
    assert_says(&text, &["Claude is not signed in. Next try in 30 min."]);
}

#[test]
fn with_checks_off_the_card_leads_to_settings() {
    let off = DaemonSettings {
        live_checks: false,
        ..DaemonSettings::default()
    };
    let mut config = Config::default();
    config.daemon = DaemonConfig::new(off, None, UnixMillis(0));
    let snapshot = with(vec![week()]);
    let mut bench = Bench::new(132, 64);
    on(&snapshot, &config, |world| {
        let area = Rect::new(0, 0, 132, 60);
        bench.draw(Size::of(136, 64), |ui| draw(ui, area, &state(), world));
    });
    assert_says(&words_of(&bench), &["Checks are off"]);
    let settings = Action::Open(crate::tui::screens::Overlay::Settings);
    assert!(bench.hits.order().contains(&&settings));
}

#[test]
fn a_page_with_too_many_cards_lists_every_limit() {
    let mut snapshot = with(vec![week(), five_hours()]);
    let mut usage = snapshot.usage.to_vec();
    for n in 0..15 {
        let mut account = usage[0].clone();
        account.id.dir.push(n.to_string());
        account.label = format!("account-{n}");
        usage.push(account);
    }
    snapshot.usage = usage.into();
    let bench = screen(&snapshot, &state(), 76);
    let limit = |action: &&&Action| matches!(action, Action::Limits(Msg::Show(_)));
    assert_eq!(bench.hits.order().iter().filter(limit).count(), 31);
}

#[test]
fn an_image_shows_the_same_moments_as_the_cells_and_leaves_the_labels_out() {
    let snapshot = with(vec![week(), five_hours()]);
    let mut bench = Bench::new(200, 64);
    bench.tier = Tier::Rich;
    on(&snapshot, &Config::default(), |world| {
        bench.draw(Size::of(204, 64), |ui| {
            draw(ui, Rect::new(0, 0, 200, 60), &state(), world);
        });
    });
    let plot = bench.under.iter().find_map(|under| match under {
        Underlay::Plot { area, marks } => Some((*area, marks)),
        _ => None,
    });
    let (area, marks) = plot.expect("the big chart is an image");
    let red = bench.theme.pen(Tone::Red).fg.unwrap();
    let out = marks.iter().find_map(|mark| match mark {
        Mark::Dot { at, color } if *color == red => Some(*at),
        _ => None,
    });
    let gone = (18.5 + 24.0) / (7.0 * 24.0);
    let (x, y) = out.expect("the moment it runs out is marked");
    assert!((x - gone).abs() < 0.001 && y == 1.0, "{x} {y}");

    let covered = |x: u16, y: u16| {
        let covers = |under: &Underlay| matches!(under, Underlay::Cover { area } if area.contains((x, y).into()));
        bench.under.iter().any(covers)
    };
    let mut words = String::new();
    for (x, y) in area.positions().map(|at| (at.x, at.y)) {
        let symbol = bench.buf[(x, y)].symbol();
        assert!(symbol == " " || covered(x, y), "{symbol:?} at {x},{y}");
        words.push_str(symbol);
    }
    for label in ["Runs out tomorrow, 2:45 PM", "Now, 43%", "Even pace"] {
        assert!(words.contains(label), "{label}");
    }
}

#[test]
fn an_image_stays_the_same_while_only_the_clock_moves() {
    let mut window = five_hours();
    let WindowState::Known { reading, .. } = &mut window.state else {
        unreachable!()
    };
    reading.resets_at = None;
    let mut snapshot = with(vec![window]);
    let mut seen: Vec<Vec<Mark>> = Vec::new();
    for second in 0..60 {
        snapshot.taken_at = UnixMillis(NOW + second * 1000);
        let mut bench = Bench::new(200, 64);
        bench.tier = Tier::Rich;
        on(&snapshot, &Config::default(), |world| {
            bench.draw(Size::of(204, 64), |ui| {
                draw(ui, Rect::new(0, 0, 200, 60), &state(), world);
            });
        });
        let marks = bench.under.into_iter().find_map(|under| match under {
            Underlay::Plot { marks, .. } => Some(marks),
            _ => None,
        });
        seen.extend(marks);
    }
    assert_eq!(seen.len(), 60);
    seen.dedup();
    assert!(seen.len() <= 6, "{} images in a minute", seen.len());
}

fn spending(costs: &[(&str, &str, u64)]) -> Snapshot {
    let mut snapshot = with(vec![week()]);
    let sample = snapshot.sessions[0].clone();
    let harness = sample.harness;
    let mut usage = snapshot.usage.to_vec();
    usage.retain(|a| a.id.harness != harness || Some(&a.id) == sample.account.as_ref());
    snapshot.usage = usage.into();
    let session = |(pid, (name, branch, cents)): (u32, &(&str, &str, u64))| {
        let mut session = sample.clone();
        session.agent.pid = Pid(pid);
        let repo = session.repo.as_mut().unwrap();
        repo.root = format!("/work/{name}").into();
        repo.branch = Some((*branch).into());
        let transcript = session.transcript.as_mut().unwrap();
        let day = transcript.today.as_mut().unwrap();
        day.cost.as_mut().unwrap().usd = Usd(cents * 10_000);
        transcript.cost.as_mut().unwrap().usd = Usd(cents * 20_000);
        session
    };
    snapshot.sessions = Arc::new((9000..).zip(costs).map(session).collect());
    snapshot
}

fn open(snapshot: &mut Snapshot) -> &mut Vec<Session> {
    Arc::make_mut(&mut snapshot.sessions)
}

const COSTS: [(&str, &str, u64); 3] = [
    ("docs-site", "redesign", 144),
    ("ml-pipeline", "eval-v2", 607),
    ("storefront", "checkout-fix", 318),
];

fn wide(snapshot: &Snapshot) -> String {
    words_of(&screen(snapshot, &state(), 128))
}

#[test]
fn the_cost_card_ranks_the_sessions_and_a_click_opens_one() {
    let snapshot = spending(&COSTS);
    let bench = screen(&snapshot, &state(), 128);
    let text = words_of(&bench);
    let head = "Where Claude went today ml-pipeline is over half of it. $10.69, an estimate";
    assert_says(&text, &[head, "Only agents that are open now are counted."]);
    let at = |name: &str| text.find(name).unwrap();
    assert!(at("ml-pipeline eval-v2") < at("storefront checkout-fix"));
    assert!(at("storefront checkout-fix") < at("docs-site redesign"));
    assert!(
        bench
            .hits
            .shown(&Action::Session(snapshot.sessions[1].agent))
    );
}

#[test]
fn a_cost_that_is_not_complete_says_so_in_its_row_and_in_the_sum() {
    let mut snapshot = spending(&COSTS);
    let day = |snapshot: &mut Snapshot, i: usize, usd: Option<u64>| {
        let transcript = open(snapshot)[i].transcript.as_mut().unwrap();
        let day = transcript.today.as_mut().unwrap();
        let cost = day.cost.take();
        day.cost = usd.and_then(|usd| {
            cost.map(|cost| Cost {
                usd: Usd(usd),
                ..cost
            })
        });
        if usd.is_none() {
            (transcript.cost, transcript.unpriced) = (None, vec!["new-model".into()]);
        }
    };
    day(&mut snapshot, 0, None);
    assert_says(
        &wide(&snapshot),
        &["at least $9.25, an estimate", "No price"],
    );

    open(&mut snapshot)[2].reading_transcript = true;
    day(&mut snapshot, 2, Some(0));
    let text = wide(&snapshot);
    let sum = "Where Claude went today at least $6.07, still adding up";
    assert_says(&text, &[sum, "checkout-fix Still adding up"]);
    assert!(!text.contains("over half"), "the sum still grows: {text}");
}

#[test]
fn the_cost_card_is_left_out_only_when_every_cost_is_known_to_be_nothing() {
    let mut snapshot = spending(&COSTS.map(|(name, branch, _)| (name, branch, 0)));
    assert!(!wide(&snapshot).contains("Where Claude"));

    open(&mut snapshot)[2].reading_transcript = true;
    let mix = "Where Claude went today Still adding up";
    assert_says(
        &wide(&snapshot),
        &[mix, "$0.00", "checkout-fix Still adding up"],
    );
}

#[test]
fn costs_are_all_whole_when_one_has_no_day_of_its_own() {
    let mut snapshot = spending(&COSTS);
    open(&mut snapshot)[0].transcript.as_mut().unwrap().today = None;
    let sum = "Where Claude went so far ml-pipeline is over half of it. $21.38, an estimate";
    assert_says(&wide(&snapshot), &[sum, "$12.14", "$6.36", "$2.88"]);
}

#[test]
fn only_sessions_of_the_big_limits_account_are_in_the_cost_card() {
    let mut snapshot = spending(&COSTS);
    open(&mut snapshot)[0].account = None;
    assert_says(&wide(&snapshot), &["$10.69, an estimate", "docs-site"]);

    let usage = with(vec![week()]).usage;
    let (label, other) = (usage[0].label.clone(), usage[1].id.clone());
    snapshot.usage = usage;
    open(&mut snapshot)[1].account = Some(other);
    let text = wide(&snapshot);
    let sum = format!("Where Claude ({label}) went today at least $3.18, an estimate");
    assert_says(&text, &[&sum]);
    assert!(!text.contains("ml-pipeline"), "{text}");
    assert!(!text.contains("docs-site"), "{text}");

    open(&mut snapshot).clear();
    assert!(!wide(&snapshot).contains("Where Claude"));
}

#[test]
fn many_sessions_fit_every_size_and_the_list_scrolls_to_the_last() {
    let names: Vec<String> = (0..25)
        .map(|i| format!("{}-{i}", "long-name".repeat(1 + i % 9)))
        .collect();
    let costs = (100..)
        .zip(&names)
        .map(|(cents, name)| (name.as_str(), "main", cents));
    let many = spending(&costs.collect::<Vec<_>>());
    sweep(|ui, area, world| {
        let snapshot = &many;
        draw(ui, area, &State::default(), &World { snapshot, ..*world });
    });
    let text = wide(&many);
    assert_says(&text, &["$1.24", "$1.20", "Only agents that are open"]);
    assert!(!text.contains("$1.00"), "the card is too tall: {text}");
}

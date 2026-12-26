use std::path::PathBuf;

use pitwall_core::collector::{AccountInfo, ReadingUpdate};
use pitwall_core::limits::{ReadingHistory, build_accounts};
use pitwall_core::snapshot::{
    AccountId, ExtraUsage, ForecastOutcome, Harness, LiveCheckState, Reading, ReadingSource,
    ResetTime, WindowKind, WindowState,
};
use pitwall_core::units::{Percent, UnixMillis, Usd};

const T0: u64 = 1_800_000_000_000;
const FIVE_HOURS: u32 = 5 * 3600;

fn at(minutes: i64) -> UnixMillis {
    UnixMillis(T0.checked_add_signed(minutes * 60_000).unwrap())
}

fn claude(dir: &str) -> AccountId {
    AccountId {
        harness: Harness::ClaudeCode,
        dir: PathBuf::from(dir),
    }
}

fn reading(used: f32, minute: i64, reset: Option<ResetTime>, source: ReadingSource) -> Reading {
    Reading {
        used: Percent::new(used),
        resets_at: reset,
        source,
        observed_at: at(minute),
    }
}

fn cache(used: f32, minute: i64) -> Reading {
    reading(used, minute, None, ReadingSource::ClaudeConfigCache)
}

fn reported(minute: i64) -> Option<ResetTime> {
    Some(ResetTime::Reported { at: at(minute) })
}

fn history(readings: &[Reading]) -> ReadingHistory {
    let mut history = ReadingHistory::default();
    for reading in readings {
        history.push(ReadingUpdate {
            account: claude("/home/u/.claude"),
            window: WindowKind::ClaudeFiveHour,
            length_s: Some(FIVE_HOURS),
            reading: reading.clone(),
            extra: None,
        });
    }
    history
}

fn state(readings: &[Reading], wall: i64) -> Option<WindowState> {
    let accounts = build_accounts(&[], &history(readings), &[], at(wall));
    let window = accounts.first()?.windows.first()?;
    Some(window.state.clone())
}

fn known(state: Option<WindowState>) -> (Reading, Option<f32>, Option<(f32, ForecastOutcome)>) {
    match state {
        Some(WindowState::Known {
            reading,
            pace,
            forecast,
        }) => (
            reading,
            pace.map(|pace| pace.elapsed.get()),
            forecast.map(|forecast| (forecast.burn_per_hour, forecast.outcome)),
        ),
        other => panic!("expected a known window, got {other:?}"),
    }
}

#[test]
fn a_passed_reset_renews_the_window_instead_of_showing_zero() {
    let cases = [
        (
            "reported reset passed",
            vec![reading(
                80.0,
                0,
                reported(60),
                ReadingSource::ClaudeConfigCache,
            )],
            61,
            60,
        ),
        (
            "reset exactly now",
            vec![reading(
                80.0,
                0,
                reported(60),
                ReadingSource::ClaudeConfigCache,
            )],
            60,
            60,
        ),
        (
            "no reset, a full window since the reading",
            vec![cache(30.0, 0)],
            300,
            300,
        ),
    ];
    for (name, readings, wall, renewed) in cases {
        match state(&readings, wall) {
            Some(WindowState::Renewed { renewed_at, last }) => {
                assert_eq!(renewed_at, at(renewed), "{name}");
                assert_eq!(last.used, readings[0].used, "{name}");
            }
            other => panic!("{name}: expected renewed, got {other:?}"),
        }
    }
    let (reading, _, _) = known(state(&[cache(30.0, 0)], 299));
    assert_eq!(reading.used.get(), 30.0);
}

#[test]
fn the_newest_reading_wins_and_a_live_check_wins_a_tie() {
    let live = |used, minute| reading(used, minute, None, ReadingSource::ClaudeLiveCheck);
    let cases = [
        (
            "newer cache beats older live check",
            vec![live(10.0, 0), cache(20.0, 5)],
            20.0,
        ),
        (
            "newer live check beats older cache",
            vec![cache(20.0, 0), live(25.0, 5)],
            25.0,
        ),
        (
            "tie goes to the live check",
            vec![live(31.0, 5), cache(30.0, 5)],
            31.0,
        ),
        (
            "pushed out of order",
            vec![cache(40.0, 10), cache(35.0, 5)],
            40.0,
        ),
    ];
    for (name, readings, used) in cases {
        let (reading, _, _) = known(state(&readings, 10));
        assert_eq!(reading.used.get(), used, "{name}");
    }
}

#[test]
fn pace_is_the_elapsed_share_of_the_window() {
    let readings = [reading(
        10.0,
        -120,
        reported(180),
        ReadingSource::ClaudeConfigCache,
    )];
    for (wall, elapsed) in [(-120, 0.0), (0, 40.0), (30, 50.0), (179, 99.666_67)] {
        let (_, pace, _) = known(state(&readings, wall));
        let pace = pace.expect("a reset time and a length give a pace");
        assert!(
            (pace - elapsed).abs() < 0.01,
            "at {wall}: {pace} != {elapsed}"
        );
    }
    let (_, pace, _) = known(state(&[cache(10.0, 0)], 1));
    assert_eq!(pace, None, "no reset time, no pace");
}

#[test]
fn a_reset_time_is_carried_or_inferred_when_the_newest_reading_lacks_one() {
    let cases = [
        (
            "carried from an older reading of the same period",
            vec![
                reading(20.0, 0, reported(200), ReadingSource::ClaudeConfigCache),
                cache(30.0, 10),
            ],
            Some(ResetTime::Reported { at: at(200) }),
        ),
        (
            "inferred one window after the first reading past a fall",
            vec![cache(60.0, 0), cache(2.0, 10), cache(5.0, 20)],
            Some(ResetTime::Inferred { at: at(10 + 300) }),
        ),
        (
            "not carried across a fall",
            vec![
                reading(70.0, 0, reported(100), ReadingSource::ClaudeConfigCache),
                cache(3.0, 10),
            ],
            Some(ResetTime::Inferred { at: at(10 + 300) }),
        ),
        (
            "a fall within rounding is not a renewal",
            vec![cache(60.0, 0), cache(59.5, 10)],
            None,
        ),
        (
            "nothing to go on",
            vec![cache(60.0, 0), cache(61.0, 10)],
            None,
        ),
    ];
    for (name, readings, reset) in cases {
        let (reading, _, _) = known(state(&readings, 20));
        assert_eq!(reading.resets_at, reset, "{name}");
    }
}

#[test]
fn the_forecast_uses_the_burn_of_the_last_thirty_minutes() {
    let runs_out = |minute| ForecastOutcome::RunsOutAt { at: at(minute) };
    let lasts = ForecastOutcome::LastsUntilReset;
    let with_reset = |used, minute, reset| {
        reading(
            used,
            minute,
            reported(reset),
            ReadingSource::ClaudeConfigCache,
        )
    };
    let cases = [
        (
            "runs out before the reset",
            vec![with_reset(40.0, 0, 200), cache(50.0, 30)],
            Some((20.0, runs_out(180))),
        ),
        (
            "lasts until the reset",
            vec![with_reset(40.0, 0, 170), cache(50.0, 30)],
            Some((20.0, lasts.clone())),
        ),
        (
            "no reset known",
            vec![cache(40.0, 0), cache(50.0, 30)],
            Some((20.0, runs_out(180))),
        ),
        (
            "older readings are ignored",
            vec![cache(0.0, -60), cache(40.0, 0), cache(50.0, 30)],
            Some((20.0, runs_out(180))),
        ),
        (
            "only readings after a renewal count",
            vec![cache(90.0, 0), cache(0.0, 10), cache(10.0, 30)],
            Some((30.0, runs_out(210))),
        ),
        (
            "flat use lasts",
            vec![cache(40.0, 0), cache(40.0, 30)],
            Some((0.0, lasts.clone())),
        ),
        (
            "a fall within rounding is no negative burn",
            vec![cache(40.0, 0), cache(39.5, 30)],
            Some((0.0, lasts)),
        ),
        (
            "already at the limit",
            vec![cache(90.0, 0), cache(100.0, 30)],
            Some((20.0, runs_out(30))),
        ),
        (
            "too short a span",
            vec![cache(40.0, 27), cache(50.0, 30)],
            None,
        ),
        ("a single reading", vec![cache(40.0, 30)], None),
    ];
    for (name, readings, expected) in cases {
        let (_, _, forecast) = known(state(&readings, 30));
        match (forecast, expected) {
            (Some((burn, outcome)), Some((want_burn, want_outcome))) => {
                assert!((burn - want_burn).abs() < 0.001, "{name}: burn {burn}");
                assert_eq!(outcome, want_outcome, "{name}");
            }
            (forecast, expected) => assert_eq!(forecast, expected, "{name}"),
        }
    }
}

#[test]
fn accounts_get_unique_labels_their_live_check_and_ordered_windows() {
    let codex = AccountId {
        harness: Harness::Codex,
        dir: PathBuf::from("/home/u/.codex"),
    };
    let infos: Vec<AccountInfo> = ["/home/u/.claude", "/srv/claude", "/home/u/.claude-work"]
        .into_iter()
        .map(|dir| AccountInfo {
            id: claude(dir),
            email: None,
            plan: Some("max".to_owned()),
            extra: None,
        })
        .collect();
    let mut history = history(&[cache(10.0, 0)]);
    history.push(ReadingUpdate {
        account: claude("/home/u/.claude"),
        window: WindowKind::ClaudeSevenDay,
        length_s: None,
        reading: cache(3.0, 0),
        extra: None,
    });
    history.push(ReadingUpdate {
        account: claude("/home/u/.claude"),
        window: WindowKind::ClaudeSevenDayOpus,
        length_s: None,
        reading: cache(50.0, 60),
        extra: None,
    });
    let running = LiveCheckState::Running { since: at(0) };
    let accounts = build_accounts(&infos, &history, &[(codex.clone(), running.clone())], at(1));

    let labels: Vec<(&str, Harness)> = accounts
        .iter()
        .map(|a| (a.label.as_str(), a.id.harness))
        .collect();
    assert_eq!(
        labels,
        [
            ("claude", Harness::ClaudeCode),
            ("claude-work", Harness::ClaudeCode),
            ("claude-2", Harness::ClaudeCode),
            ("codex", Harness::Codex),
        ]
    );
    let kinds: Vec<WindowKind> = accounts[0].windows.iter().map(|w| w.kind).collect();
    assert_eq!(
        kinds,
        [WindowKind::ClaudeFiveHour, WindowKind::ClaudeSevenDay],
        "a future reading is not shown yet"
    );
    assert_eq!(accounts[0].windows[1].length_s, Some(7 * 24 * 3600));
    assert_eq!(
        accounts[0].binding().map(|w| w.kind),
        Some(WindowKind::ClaudeFiveHour)
    );
    assert_eq!(accounts[1].plan.as_deref(), Some("max"));
    assert!(
        accounts[1].windows.is_empty(),
        "an unobserved window is absent, never 0%"
    );
    assert_eq!(accounts[1].live_check, LiveCheckState::Off);
    assert_eq!(accounts[3].live_check, running);
}

#[test]
fn extra_usage_from_the_live_check_shows_until_it_stops_reporting_it() {
    let live = |minute, extra| ReadingUpdate {
        account: claude("/home/u/.claude"),
        window: WindowKind::ClaudeFiveHour,
        length_s: None,
        reading: reading(10.0, minute, None, ReadingSource::ClaudeLiveCheck),
        extra,
    };
    let extra = ExtraUsage {
        used: Usd(3_500_000),
        limit: None,
        resets_at: None,
    };
    let mut history = ReadingHistory::default();
    history.push(live(0, Some(extra.clone())));
    let accounts = build_accounts(&[], &history, &[], at(1));
    assert_eq!(accounts[0].extra, Some(extra));

    history.push(live(1, None));
    history.push(ReadingUpdate {
        reading: cache(10.0, 2),
        ..live(2, None)
    });
    let accounts = build_accounts(&[], &history, &[], at(3));
    assert_eq!(accounts[0].extra, None);
}

fn points(readings: &[Reading], wall: i64) -> Vec<(UnixMillis, f32)> {
    let accounts = build_accounts(&[], &history(readings), &[], at(wall));
    let history = &accounts[0].windows[0].history;
    history
        .iter()
        .map(|point| (point.at, point.used.get()))
        .collect()
}

#[test]
fn the_history_holds_the_readings_of_the_current_period_only() {
    let at_reset = |used, minute, reset| {
        let source = ReadingSource::ClaudeConfigCache;
        reading(used, minute, reported(reset), source)
    };
    let before = [at_reset(20.0, 10, 200), at_reset(70.0, 100, 200)];
    assert_eq!(points(&before, 150), [(at(10), 20.0), (at(100), 70.0)]);
    assert_eq!(points(&before, 201), [], "the window has renewed");

    let after = [&before[..], &[at_reset(5.0, 260, 500)]].concat();
    assert_eq!(points(&after, 270), [(at(260), 5.0)]);

    let no_reset = [cache(30.0, 0), cache(40.0, 301)];
    assert_eq!(
        points(&no_reset, 302),
        [(at(301), 40.0)],
        "older than one window"
    );
}

#[test]
fn the_history_is_thinned_without_moving_or_inventing_points() {
    let minutes = |until: i64| -> Vec<Reading> {
        (0..until)
            .flat_map(|minute| {
                let live = ReadingSource::ClaudeLiveCheck;
                let used = minute as f32 / 4.0;
                let mut second = reading(used, minute, reported(299), live);
                second.observed_at.0 += 30_000;
                [reading(used, minute, reported(299), live), second]
            })
            .collect()
    };
    let all = minutes(299);
    let drawn = points(&all, 298);
    assert!((150..=200).contains(&drawn.len()), "{}", drawn.len());
    assert!(drawn.iter().all(|(at, used)| {
        all.iter()
            .any(|reading| reading.observed_at == *at && reading.used.get() == *used)
    }));
    assert_eq!(drawn.last().unwrap().0, UnixMillis(at(298).0));

    let earlier = points(&minutes(100), 100);
    let settled = earlier.len() - 1;
    assert_eq!(earlier[..settled], drawn[..settled]);
}

#[test]
fn a_busy_week_keeps_the_start_of_its_history() {
    let codex = |minute: i64| {
        let used = minute as f32 / 200.0;
        reading(
            used,
            minute,
            reported(7 * 1440),
            ReadingSource::CodexSessionLog,
        )
    };
    let mut history = ReadingHistory::default();
    for minute in 0..7000 {
        history.push(ReadingUpdate {
            account: claude("/home/u/.codex"),
            window: WindowKind::CodexSecondary,
            length_s: Some(7 * 24 * 3600),
            reading: codex(minute),
            extra: None,
        });
    }
    let accounts = build_accounts(&[], &history, &[], at(7000));
    let points = &accounts[0].windows[0].history;
    assert!(points[0].at <= at(60), "starts at {:?}", points[0].at);
    assert!((130..=150).contains(&points.len()), "{}", points.len());
}

#[test]
fn the_history_ends_with_the_reading_shown() {
    let live = reading(42.6, 10, None, ReadingSource::ClaudeLiveCheck);
    assert_eq!(points(&[live, cache(42.0, 10)], 11), [(at(10), 42.6)]);

    let ahead = reading(1.0, 0, reported(301), ReadingSource::ClaudeLiveCheck);
    assert_eq!(points(&[ahead], 1), [(at(0), 1.0)]);
}

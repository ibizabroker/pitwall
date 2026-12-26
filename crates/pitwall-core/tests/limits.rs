use std::path::PathBuf;

use pitwall_core::collector::{AccountInfo, ReadingUpdate};
use pitwall_core::limits::{ReadingHistory, build_accounts};
use pitwall_core::snapshot::{
    AccountId, ExtraUsage, Harness, LiveCheckState, Reading, ReadingSource, ResetTime, WindowKind,
    WindowState,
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

fn known(state: Option<WindowState>) -> Reading {
    match state {
        Some(WindowState::Known { reading, .. }) => reading,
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
    let reading = known(state(&[cache(30.0, 0)], 299));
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
        let reading = known(state(&readings, 10));
        assert_eq!(reading.used.get(), used, "{name}");
    }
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
        let reading = known(state(&readings, 20));
        assert_eq!(reading.resets_at, reset, "{name}");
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

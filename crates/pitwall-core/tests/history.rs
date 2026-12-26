use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

use pitwall_core::DaemonSettings;
use pitwall_core::assemble::Assembler;
use pitwall_core::collector::{Attention, Demand, Partial, ReadingUpdate};
use pitwall_core::history::{self, LastSeen, Past, Store};
use pitwall_core::limits::{ReadingHistory, build_accounts};
use pitwall_core::scheduler::{Engine, Msg};
use pitwall_core::snapshot::{
    AccountId, Arch, Event, EventKind, ExtraUsage, Harness, Host, Os, PressureLevel, ProcScope,
    Reading, ReadingSource, ResetTime, SelfCost, Snapshot, Threshold, WindowKind, WindowState,
};
use pitwall_core::units::{Bytes, Cores, Percent, Pid, UnixMillis, Usd};
use tempfile::TempDir;

const T0: u64 = 1_800_000_000_000;
const DAY: u64 = 24 * 60;

fn at(minutes: u64) -> UnixMillis {
    UnixMillis(T0 + minutes * 60_000)
}

fn event(seq: u64, minutes: u64) -> Event {
    Event {
        seq,
        at: at(minutes),
        kind: EventKind::MemoryPressure {
            level: PressureLevel::Warning,
        },
    }
}

fn update(used: f32, minutes: u64) -> ReadingUpdate {
    ReadingUpdate {
        account: AccountId {
            harness: Harness::ClaudeCode,
            dir: PathBuf::from("/home/u/.claude"),
        },
        window: WindowKind::ClaudeFiveHour,
        length_s: Some(5 * 3600),
        reading: Reading {
            used: Percent::new(used),
            resets_at: None,
            source: ReadingSource::ClaudeConfigCache,
            observed_at: at(minutes),
        },
        extra: Some(ExtraUsage {
            used: Usd(1),
            limit: None,
            resets_at: None,
        }),
    }
}

fn readings(updates: impl IntoIterator<Item = ReadingUpdate>) -> ReadingHistory {
    let mut history = ReadingHistory::default();
    updates.into_iter().for_each(|update| history.push(update));
    history
}

fn state() -> (TempDir, PathBuf) {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("state/pitwall");
    (root, dir)
}

fn open(dir: &Path, minutes: u64) -> (Store, Past) {
    Store::open(dir, at(minutes)).unwrap()
}

fn seqs(past: &Past) -> Vec<u64> {
    past.events.iter().map(|event| event.seq).collect()
}

fn drawn(mut past: Past, next: ReadingUpdate) -> Vec<f32> {
    let wall = next.reading.observed_at;
    past.readings.push(next);
    build_accounts(&[], &past.readings, &[], wall)[0].windows[0]
        .history
        .iter()
        .map(|point| point.used.get())
        .collect()
}

#[test]
fn events_and_readings_come_back_after_a_restart() {
    let (_root, dir) = state();
    let (mut store, past) = open(&dir, 0);
    assert!(past.events.is_empty());
    let events = [event(5, 1), event(9, 2)];
    store.record(&events, &readings([update(10.0, 1)]), at(2), false);
    store.record(
        &events,
        &readings([update(10.0, 1), update(20.0, 60)]),
        at(60),
        true,
    );

    let (_, past) = open(&dir, 61);
    assert_eq!(past.events, events);
    assert_eq!(drawn(past, update(30.0, 62)), [10.0, 20.0, 30.0]);
}

#[test]
fn an_account_no_source_reports_any_more_is_not_shown() {
    let (_root, dir) = state();
    open(&dir, 0)
        .0
        .record(&[], &readings([update(10.0, 1)]), at(2), true);
    let (_, past) = open(&dir, 3);
    assert!(build_accounts(&[], &past.readings, &[], at(3)).is_empty());
}

#[test]
fn old_events_and_readings_expire() {
    let (_root, dir) = state();
    let history = readings([update(10.0, 1), update(20.0, 400)]);
    let events = [event(1, 1), event(2, 3 * DAY)];
    open(&dir, 0).0.record(&events, &history, at(400), true);

    let (_, past) = open(&dir, 7 * DAY + 2);
    assert_eq!(seqs(&past), [2]);
    let (_, past) = open(&dir, 11 * 60);
    assert_eq!(drawn(past, update(30.0, 11 * 60)), [20.0, 30.0]);
}

#[test]
fn damaged_lines_are_skipped_and_do_not_swallow_the_next_write() {
    let (_root, dir) = state();
    open(&dir, 0)
        .0
        .record(&[event(1, 1)], &readings([]), at(1), false);
    let file = dir.join("history.jsonl");
    let mut damage = OpenOptions::new().append(true).open(&file).unwrap();
    damage.write_all(b"\xff\x00junk\n{}\n{\"event\":{\"seq\":18446744073709551615,\"at\":18446744073709551615,\"kind\":{\"kind\":\"memory_pressure\",\"level\":\"normal\"}}}\n{\"event\":{\"seq\":2,\"at").unwrap();

    let (mut store, past) = open(&dir, 2);
    assert_eq!(seqs(&past), [1]);
    store.record(&[event(1, 1), event(3, 2)], &readings([]), at(2), false);
    assert_eq!(seqs(&open(&dir, 3).1), [1, 3]);
}

#[test]
fn two_daemons_writing_at_once_lose_nothing() {
    let (_root, dir) = state();
    let stores = [open(&dir, 0).0, open(&dir, 0).0];
    let writers: Vec<_> = (0..)
        .zip(stores)
        .map(|(writer, mut store)| {
            thread::spawn(move || {
                let mut events = Vec::new();
                for n in 0..1000 {
                    events.push(event(n * 2 + writer + 1, 1));
                    store.record(&events, &readings([]), at(1), true);
                }
                for _ in 0..50 {
                    store.record(&events, &readings([]), at(1), true);
                }
            })
        })
        .collect();
    writers.into_iter().for_each(|w| w.join().unwrap());

    let expected: Vec<u64> = (977..=2000).collect();
    assert_eq!(seqs(&open(&dir, 2).1), expected);
}

#[test]
fn the_file_stays_small_however_long_a_daemon_runs() {
    let (_root, dir) = state();
    let (mut store, _) = open(&dir, 0);
    let mut history = ReadingHistory::default();
    let lines = || {
        let text = fs::read_to_string(dir.join("history.jsonl")).unwrap();
        text.lines().filter(|line| !line.is_empty()).count()
    };
    let mut most = 0;
    for minute in 0..5000 {
        history.push(update((minute % 300) as f32 / 3.0, minute));
        store.record(&[], &history, at(minute), true);
        most = most.max(lines());
    }
    assert!(most < 1500, "{most} lines");
    assert!(lines() > 200, "both windows are kept");
}

#[test]
fn the_save_before_an_exit_waits_for_a_busy_file() {
    let (_root, dir) = state();
    let (mut store, _) = open(&dir, 0);
    let events = [event(1, 1)];
    let busy = fs::File::create(dir.join("history.lock")).unwrap();
    busy.lock().unwrap();
    store.record(&events, &readings([]), at(1), true);
    assert_eq!(seqs(&open(&dir, 1).1), [0; 0], "an ordinary save gives up");

    let other = thread::spawn(move || {
        thread::sleep(Duration::from_millis(400));
        drop(busy);
    });
    store.finish(&events, &readings([]), at(1));
    assert_eq!(seqs(&open(&dir, 1).1), [1]);
    other.join().unwrap();
}

#[test]
fn everything_is_private_and_nothing_else_is_written() {
    let (_root, dir) = state();
    open(&dir, 0)
        .0
        .record(&[event(1, 1)], &readings([update(10.0, 1)]), at(1), true);
    history::mark_seen_in(&dir, 1, at(1)).unwrap();

    let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&dir), 0o700);
    let mut names = Vec::new();
    for entry in fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        assert_eq!(mode(&path), 0o600, "{}", path.display());
        names.push(path.file_name().unwrap().to_string_lossy().into_owned());
    }
    names.sort();
    assert_eq!(names, ["history.jsonl", "history.lock", "seen.json"]);
}

#[test]
fn a_directory_open_to_others_is_refused() {
    let root = tempfile::tempdir().unwrap();
    fs::set_permissions(root.path(), fs::Permissions::from_mode(0o755)).unwrap();
    assert!(Store::open(root.path(), at(0)).is_err());
    assert!(history::mark_seen_in(root.path(), 1, at(0)).is_err());
}

#[test]
fn the_last_seen_mark_only_moves_forward() {
    let (_root, dir) = state();
    let seen = |minutes| history::last_seen_in(&dir, at(minutes));
    assert_eq!(seen(0), None);

    history::mark_seen_in(&dir, 7, at(1)).unwrap();
    history::mark_seen_in(&dir, 3, at(2)).unwrap();
    assert_eq!(seen(2), Some(LastSeen { seq: 7, at: at(2) }));

    fs::write(dir.join("seen.json"), "{\"seq\":").unwrap();
    assert_eq!(seen(3), None);
    history::mark_seen_in(&dir, 8, at(3)).unwrap();
    assert_eq!(seen(3), Some(LastSeen { seq: 8, at: at(3) }));
}

#[test]
fn a_file_that_cannot_be_tidied_is_still_read() {
    let (_root, dir) = state();
    let first = event(1, 1);
    open(&dir, 0)
        .0
        .record(std::slice::from_ref(&first), &readings([]), at(1), false);
    let file = dir.join("history.jsonl");
    let mut damage = OpenOptions::new().append(true).open(&file).unwrap();
    damage.write_all("junk\n".repeat(600).as_bytes()).unwrap();
    let lock = OpenOptions::new()
        .write(true)
        .open(dir.join("history.lock"))
        .unwrap();
    lock.lock().unwrap();
    assert_eq!(open(&dir, 2).1.events, [first]);
}

#[test]
fn a_huge_damaged_file_is_cut_down_and_takes_new_events() {
    let (_root, dir) = state();
    drop(open(&dir, 0));
    let file = dir.join("history.jsonl");
    fs::write(&file, vec![0; 33 << 20]).unwrap();
    open(&dir, 1)
        .0
        .record(&[event(1, 1)], &readings([]), at(1), false);
    assert_eq!(seqs(&open(&dir, 2).1), [1]);
    assert!(fs::metadata(&file).unwrap().len() < 1 << 20);
}

#[test]
fn events_told_after_the_clock_was_set_back_are_kept() {
    let (_root, dir) = state();
    let ahead = Event {
        seq: at(60).0,
        ..event(0, 2)
    };
    open(&dir, 1)
        .0
        .record(std::slice::from_ref(&ahead), &readings([]), at(2), false);
    history::mark_seen_in(&dir, ahead.seq, at(3)).unwrap();
    assert_eq!(seqs(&open(&dir, 30).1), [ahead.seq]);
    let seen = history::last_seen_in(&dir, at(30));
    assert_eq!(seen.map(|seen| seen.seq), Some(ahead.seq));
}

#[test]
fn a_reset_time_outlives_the_reading_that_named_it() {
    let (_root, dir) = state();
    let mut named = update(40.0, 20);
    named.reading.resets_at = Some(ResetTime::Reported { at: at(300) });
    let unnamed = update(45.0, 290);
    open(&dir, 0)
        .0
        .record(&[], &readings([named, unnamed.clone()]), at(290), true);

    let mut past = open(&dir, 1000).1;
    past.readings.push(unnamed);
    let accounts = build_accounts(&[], &past.readings, &[], at(1000));
    assert!(matches!(
        accounts[0].windows[0].state,
        WindowState::Renewed { renewed_at, .. } if renewed_at == at(300)
    ));
}

#[test]
fn the_welcome_is_remembered_in_a_private_file() {
    let (_root, dir) = state();
    assert!(!history::welcomed_in(&dir));
    history::mark_welcomed_in(&dir).unwrap();
    history::mark_welcomed_in(&dir).unwrap();
    assert!(history::welcomed_in(&dir));

    let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!((mode(&dir), mode(&dir.join("welcomed"))), (0o700, 0o600));
}

fn host() -> Host {
    Host {
        os: Os::Macos,
        os_version: "15.4".into(),
        arch: Arch::Aarch64,
        cpu_model: "Test CPU".into(),
        logical_cores: 8,
    }
}

fn cost() -> SelfCost {
    SelfCost {
        version: "0.0.0".into(),
        config_hash: 0,
        pid: Pid(1),
        cpu: Cores(0.0),
        rss: Bytes(0),
        uptime_ms: 0,
        clients: 0,
    }
}

fn used(used: f32, observed_at: UnixMillis, reset: UnixMillis) -> Partial {
    Partial::Readings(vec![ReadingUpdate {
        account: AccountId {
            harness: Harness::ClaudeCode,
            dir: PathBuf::from("/home/u/.claude"),
        },
        window: WindowKind::ClaudeFiveHour,
        length_s: None,
        reading: Reading {
            used: Percent::new(used),
            resets_at: Some(ResetTime::Reported { at: reset }),
            source: ReadingSource::ClaudeConfigCache,
            observed_at,
        },
        extra: None,
    }])
}

struct Runs(TempDir);

impl Runs {
    fn new() -> Self {
        Self(tempfile::tempdir().unwrap())
    }

    fn run(&self, wall: u64, readings: &[(f32, u64, u64)]) -> Snapshot {
        self.run_window(WindowKind::ClaudeFiveHour, wall, readings)
    }

    fn run_window(&self, window: WindowKind, wall: u64, readings: &[(f32, u64, u64)]) -> Snapshot {
        let dir = self.0.path().join("pitwall");
        let (mut store, past) = Store::open(&dir, at(wall)).unwrap();
        let mut assembler = Assembler::new(host(), &DaemonSettings::default());
        assembler.restore(past);
        let mut last = None;
        for (share, observed, reset) in readings {
            let mut partial = used(*share, at(*observed), at(*reset));
            if let Partial::Readings(updates) = &mut partial {
                updates[0].window = window;
            }
            assembler.apply(partial);
            let wall = at(wall.max(*observed));
            last = Some(assembler.publish(wall, ProcScope::SessionsOnly, cost()));
        }
        store.record(assembler.events(), assembler.readings(), at(wall), true);
        (*last.unwrap()).clone()
    }
}

fn news(snapshot: &Snapshot) -> Vec<(UnixMillis, &'static str)> {
    let name = |event: &Event| match event.kind {
        EventKind::UsageRenewed { .. } => "renewed",
        EventKind::UsageThreshold { threshold, .. } => match threshold {
            Threshold::P50 => "50",
            Threshold::P75 => "75",
            _ => "other",
        },
        _ => "other",
    };
    let events = snapshot.events.iter();
    events.map(|event| (event.at, name(event))).collect()
}

#[test]
fn a_threshold_is_announced_once_however_often_the_daemon_restarts() {
    let runs = Runs::new();
    runs.run(10, &[(40.0, 10, 300), (55.0, 20, 300)]);
    runs.run(30, &[(55.0, 20, 300), (60.0, 30, 300)]);
    let last = runs.run(40, &[(61.0, 40, 300)]);
    assert_eq!(news(&last), [(at(20), "50")]);
    let shares: Vec<f32> = last.usage[0].windows[0]
        .history
        .iter()
        .map(|point| point.used.get())
        .collect();
    assert_eq!(shares, [40.0, 55.0, 60.0, 61.0]);
}

#[test]
fn a_threshold_crossed_while_nothing_ran_is_news_on_the_next_start() {
    let runs = Runs::new();
    assert_eq!(news(&runs.run(10, &[(40.0, 10, 300)])), []);
    assert_eq!(news(&runs.run(100, &[(80.0, 100, 300)])), [(at(100), "75")]);
}

#[test]
fn what_was_already_high_on_the_very_first_start_is_not_news() {
    assert_eq!(news(&Runs::new().run(10, &[(80.0, 10, 300)])), []);
}

#[test]
fn a_renewal_while_nothing_ran_is_dated_by_the_reset_and_told_once() {
    let runs = Runs::new();
    runs.run(10, &[(40.0, 10, 300), (55.0, 20, 300)]);
    let stale = (55.0, 20, 300);
    let expected = [(at(20), "50"), (at(300), "renewed")];
    assert_eq!(news(&runs.run(400, &[stale])), expected);
    assert_eq!(news(&runs.run(410, &[stale])), expected);

    let fresh = runs.run(420, &[stale, (52.0, 420, 700)]);
    assert_eq!(news(&fresh), [&expected[..], &[(at(420), "50")]].concat());
    assert_eq!(fresh.usage[0].windows[0].history.len(), 1);
    assert!(fresh.events.is_sorted_by(|a, b| a.seq < b.seq));
}

#[test]
fn new_thresholds_do_not_repeat_or_invent_an_alert() {
    let at_levels = |thresholds: &[Threshold]| DaemonSettings {
        thresholds: thresholds.to_vec(),
        ..DaemonSettings::default()
    };
    let mut assembler = Assembler::new(host(), &at_levels(&[Threshold::P50]));
    let see = |assembler: &mut Assembler, share, minute| {
        assembler.apply(used(share, at(minute), at(300)));
        news(&assembler.publish(at(minute), ProcScope::SessionsOnly, cost()))
    };
    see(&mut assembler, 40.0, 10);
    let told = see(&mut assembler, 80.0, 20);
    assert_eq!(told, [(at(20), "50")]);

    assembler.configure(&at_levels(&[Threshold::P50, Threshold::P75]));
    assert_eq!(see(&mut assembler, 81.0, 30), told);
    assembler.configure(&at_levels(&[]));
    assert_eq!(see(&mut assembler, 95.0, 40), told);
}

#[test]
fn a_running_engine_saves_on_exit_and_the_next_one_continues() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("pitwall");
    let now = UnixMillis::now();
    let reset = UnixMillis(now.0 + 3_600_000);
    let run = |shares: &[(f32, u64)]| {
        let saved = Store::open(&dir, UnixMillis::now()).unwrap();
        let engine =
            Engine::start_with(&DaemonSettings::default(), host(), Vec::new(), Some(saved));
        engine.set_demand(Demand {
            attention: Attention::Unfocused,
            ..Demand::default()
        });
        let mut seq = 0;
        let wait = std::time::Duration::from_secs(5);
        for (share, ago) in shares {
            let reading = used(*share, UnixMillis(now.0 - ago * 60_000), reset);
            seq = engine
                .wait_newer(seq, ProcScope::SessionsOnly, wait)
                .map_or(seq, |snapshot| snapshot.seq);
            engine.inbox().send(Msg::Partial(reading)).unwrap();
        }
        let last = engine
            .wait_newer(seq, ProcScope::SessionsOnly, wait)
            .unwrap();
        engine.shutdown();
        last
    };

    let first = run(&[(40.0, 30), (55.0, 20)]);
    assert_eq!(first.events.len(), 1);
    let second = run(&[(56.0, 1)]);
    assert_eq!(second.events, first.events);
    assert_eq!(second.usage[0].windows[0].history.len(), 3);
}

#[test]
fn a_night_with_nothing_running_still_tells_the_renewal_and_the_crossing() {
    let runs = Runs::new();
    runs.run(10, &[(40.0, 10, 300), (55.0, 20, 300)]);
    let morning = runs.run(700, &[(80.0, 700, 900)]);
    let expected = [(at(20), "50"), (at(300), "renewed"), (at(700), "75")];
    assert_eq!(news(&morning), expected);
    assert_eq!(morning.usage[0].windows[0].history.len(), 1);
}

#[test]
fn a_reading_from_a_wrong_clock_does_not_hide_the_ones_after_it() {
    let runs = Runs::new();
    runs.run(780, &[(40.0, 780, 900)]);
    let share = |snapshot: &Snapshot| snapshot.usage[0].windows[0].used();
    let corrected = runs.run(5, &[(20.0, 5, 200)]);
    assert_eq!(share(&corrected), Some(Percent::new(20.0)));
    let caught_up = runs.run(790, &[(25.0, 760, 1000)]);
    assert_eq!(share(&caught_up), Some(Percent::new(25.0)));
}

#[test]
fn a_renewal_too_old_for_the_event_list_is_not_told_at_every_start() {
    let day = 24 * 60;
    let runs = Runs::new();
    let weekly = |wall: u64, seen: &[(f32, u64, u64)]| {
        let past = runs.run_window(WindowKind::ClaudeSevenDay, wall, seen);
        news(&past)
            .into_iter()
            .map(|(_, what)| what)
            .collect::<Vec<_>>()
    };
    let idle = (40.0, 0, day);
    weekly(0, &[(40.0, 0, day)]);
    assert_eq!(weekly(2 * day, &[idle]), ["renewed"]);
    assert_eq!(weekly(9 * day, &[idle]), [""; 0]);
    assert_eq!(weekly(9 * day + 60, &[idle]), [""; 0]);
}

#[test]
fn an_unused_window_has_nothing_to_renew() {
    let runs = Runs::new();
    for day in 0..3 {
        let minute = day * 24 * 60;
        let last = runs.run(minute, &[(0.0, minute, minute + 300)]);
        assert_eq!(news(&last), []);
    }
}

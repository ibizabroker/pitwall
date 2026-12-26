use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

use pitwall_core::collector::ReadingUpdate;
use pitwall_core::history::{Past, Store};
use pitwall_core::limits::{ReadingHistory, build_accounts};
use pitwall_core::snapshot::{
    AccountId, Event, EventKind, ExtraUsage, Harness, PressureLevel, Reading, ReadingSource,
    ResetTime, WindowKind, WindowState,
};
use pitwall_core::units::{Percent, UnixMillis, Usd};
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

    let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&dir), 0o700);
    let mut names = Vec::new();
    for entry in fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        assert_eq!(mode(&path), 0o600, "{}", path.display());
        names.push(path.file_name().unwrap().to_string_lossy().into_owned());
    }
    names.sort();
    assert_eq!(names, ["history.jsonl", "history.lock"]);
}

#[test]
fn a_directory_open_to_others_is_refused() {
    let root = tempfile::tempdir().unwrap();
    fs::set_permissions(root.path(), fs::Permissions::from_mode(0o755)).unwrap();
    assert!(Store::open(root.path(), at(0)).is_err());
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
    assert_eq!(seqs(&open(&dir, 30).1), [ahead.seq]);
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

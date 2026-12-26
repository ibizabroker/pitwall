use std::collections::HashMap;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, BufRead, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::daemon::{self, DaemonError};
use crate::limits::ReadingHistory;
use crate::snapshot::{AccountId, Event, EventKind, Reading, WindowKind};
use crate::units::UnixMillis;

const DAY_MS: u64 = 24 * 3_600_000;
const EVENT_DAYS: u64 = 7;
const CLOCK_SLACK_MS: u64 = 5 * 60_000;
const REORDER_MS: u64 = 3_600_000;
const MAX_EVENTS: usize = 1024;
const FLUSH_EVERY: Duration = Duration::from_secs(5 * 60);
const RETRY_AFTER: Duration = Duration::from_secs(30);
const LOCK_WAIT: Duration = Duration::from_millis(200);
const EXIT_WAIT: Duration = Duration::from_secs(2);
const SPARE_LINES: usize = 512;
const MAX_READ_BYTES: u64 = 32 * 1024 * 1024;

pub fn state_dir() -> Option<PathBuf> {
    let absolute = |key: &str| {
        std::env::var_os(key)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
    };
    if let Some(set) = std::env::var_os("PITWALL_STATE_DIR").filter(|dir| !dir.is_empty()) {
        return std::path::absolute(set).ok();
    }
    if cfg!(target_os = "macos") {
        return Some(absolute("HOME")?.join("Library/Application Support/pitwall"));
    }
    absolute("XDG_STATE_HOME")
        .or_else(|| Some(absolute("HOME")?.join(".local/state")))
        .map(|dir| dir.join("pitwall"))
}

#[derive(Default)]
pub struct Past {
    pub events: Vec<Event>,
    pub readings: ReadingHistory,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Record {
    Event(Event),
    Reading {
        account: AccountId,
        window: WindowKind,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        length_s: Option<u32>,
        reading: Reading,
    },
}

pub struct Store {
    dir: PathBuf,
    saved_seq: u64,
    saved_readings: HashMap<(AccountId, WindowKind), UnixMillis>,
    lines: usize,
    rewrite_at: usize,
    flush_at: Instant,
    retry_at: Option<Instant>,
}

impl Store {
    pub fn open(dir: &Path, now: UnixMillis) -> io::Result<(Store, Past)> {
        private_dir(dir)?;
        let mut store = Store {
            dir: dir.to_path_buf(),
            saved_seq: 0,
            saved_readings: HashMap::new(),
            lines: 0,
            rewrite_at: usize::MAX,
            flush_at: Instant::now() + FLUSH_EVERY,
            retry_at: None,
        };
        let past = store.read(now)?;
        store.saved_seq = past.events.last().map_or(0, |event| event.seq);
        for (account, window, _, reading) in past.readings.thinned() {
            store
                .saved_readings
                .insert((account.clone(), window), reading.observed_at);
        }
        if store.lines > store.rewrite_at
            && let Err(err) = store.rewrite(now)
        {
            eprintln!("pitwall: history: {err}");
        }
        Ok((store, past))
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn record(
        &mut self,
        events: &[Event],
        readings: &ReadingHistory,
        now: UnixMillis,
        flush: bool,
    ) {
        let clock = Instant::now();
        let new_events = self.unsaved(events);
        if new_events.is_empty() && clock < self.flush_at && !flush {
            return;
        }
        if !flush && self.retry_at.is_some_and(|at| clock < at) {
            return;
        }
        match self.save(new_events, readings, now) {
            Ok(()) => {
                self.retry_at = None;
                self.flush_at = clock + FLUSH_EVERY;
            }
            Err(err) => {
                if self.retry_at.is_none() {
                    eprintln!("pitwall: history: {err}");
                }
                self.retry_at = Some(clock + RETRY_AFTER);
            }
        }
    }

    pub fn finish(&mut self, events: &[Event], readings: &ReadingHistory, now: UnixMillis) {
        let deadline = Instant::now() + EXIT_WAIT;
        while let Err(err) = self.save(self.unsaved(events), readings, now) {
            if err.kind() != io::ErrorKind::WouldBlock || Instant::now() >= deadline {
                eprintln!("pitwall: history: the last save before the exit failed: {err}");
                return;
            }
        }
    }

    fn unsaved<'a>(&self, events: &'a [Event]) -> &'a [Event] {
        &events[events.partition_point(|event| event.seq <= self.saved_seq)..]
    }

    fn save(
        &mut self,
        events: &[Event],
        readings: &ReadingHistory,
        now: UnixMillis,
    ) -> io::Result<()> {
        let mut records: Vec<Record> = events.iter().cloned().map(Record::Event).collect();
        let mut newest = HashMap::new();
        for (account, window, length_s, reading) in readings.thinned() {
            let key = (account.clone(), window);
            if self
                .saved_readings
                .get(&key)
                .is_some_and(|saved| reading.observed_at <= *saved)
            {
                continue;
            }
            newest.insert(key, reading.observed_at);
            records.push(Record::Reading {
                account: account.clone(),
                window,
                length_s,
                reading: reading.clone(),
            });
        }
        if records.is_empty() {
            return Ok(());
        }
        let mut batch = b"\n".to_vec();
        batch.extend(encode(&records)?);
        let lock = lock(&self.dir)?;
        private_file()
            .append(true)
            .open(self.file())?
            .write_all(&batch)?;
        drop(lock);
        self.lines = self.lines.saturating_add(records.len());
        self.saved_seq = events.last().map_or(self.saved_seq, |event| event.seq);
        self.saved_readings.extend(newest);
        if self.lines > self.rewrite_at {
            self.rewrite(now)?;
        }
        Ok(())
    }

    fn file(&self) -> PathBuf {
        self.dir.join("history.jsonl")
    }

    fn read(&mut self, now: UnixMillis) -> io::Result<Past> {
        let mut past = Past::default();
        let mut lines = 0;
        match File::open(self.file()) {
            Ok(mut file) => {
                let excess = file.metadata()?.len().saturating_sub(MAX_READ_BYTES);
                if excess > 0 {
                    file.seek(SeekFrom::Start(excess))?;
                    lines = usize::MAX;
                }
                let mut reader = BufReader::new(file.take(MAX_READ_BYTES));
                let mut line = Vec::new();
                while reader.read_until(b'\n', &mut line)? > 0 {
                    if !line.trim_ascii().is_empty() {
                        lines = lines.saturating_add(1);
                        past.add(&line, now);
                    }
                    line.clear();
                }
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => return Err(err),
        }
        past.settle(now);
        self.lines = lines;
        self.rewrite_at = 2 * past.records().count() + SPARE_LINES;
        Ok(past)
    }

    fn rewrite(&mut self, now: UnixMillis) -> io::Result<()> {
        let _lock = lock(&self.dir)?;
        let records: Vec<Record> = self.read(now)?.records().collect();
        replace(&self.file(), &encode(&records)?)?;
        self.lines = records.len();
        Ok(())
    }
}

impl Past {
    fn add(&mut self, line: &[u8], now: UnixMillis) {
        match serde_json::from_slice(line) {
            Ok(Record::Event(event))
                if event.kind != EventKind::Unknown
                    && plausible(event.at, now)
                    && plausible_seq(event.seq, now) =>
            {
                let ahead = event.seq.saturating_add(REORDER_MS);
                while self.events.pop_if(|last| last.seq > ahead).is_some() {}
                self.events.push(event);
            }
            Ok(Record::Reading {
                account,
                window,
                length_s,
                reading,
            }) if window != WindowKind::Unknown && plausible(reading.observed_at, now) => {
                let ahead = UnixMillis(reading.observed_at.0.saturating_add(REORDER_MS));
                self.readings.forget_after(&account, window, ahead);
                self.readings.insert(account, window, length_s, reading);
            }
            _ => {}
        }
    }

    fn settle(&mut self, now: UnixMillis) {
        self.events.sort_by_key(|event| event.seq);
        self.events.dedup();
        let mut last = 0;
        for event in &mut self.events {
            event.seq = event.seq.max(last + 1);
            last = event.seq;
        }
        expire_events(&mut self.events, now);
        self.readings.expire(now, EVENT_DAYS * DAY_MS);
    }

    fn records(&self) -> impl Iterator<Item = Record> + '_ {
        let events = self.events.iter().cloned().map(Record::Event);
        let readings = self
            .readings
            .thinned()
            .map(|(account, window, length_s, reading)| Record::Reading {
                account: account.clone(),
                window,
                length_s,
                reading: reading.clone(),
            });
        events.chain(readings)
    }
}

pub(crate) fn has_expired(events: &[Event], now: UnixMillis) -> bool {
    events.len() > MAX_EVENTS || !events.iter().all(|event| is_recent(event, now))
}

fn is_recent(event: &Event, now: UnixMillis) -> bool {
    event.at.0.saturating_add(EVENT_DAYS * DAY_MS) >= now.0
}

pub(crate) fn expire_events(events: &mut Vec<Event>, now: UnixMillis) {
    let excess = events.len().saturating_sub(MAX_EVENTS);
    events.drain(..excess);
    events.retain(|event| is_recent(event, now));
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub struct LastSeen {
    pub seq: u64,
    pub at: UnixMillis,
}

pub fn last_seen_in(dir: &Path, now: UnixMillis) -> Option<LastSeen> {
    let seen: LastSeen = serde_json::from_slice(&fs::read(dir.join("seen.json")).ok()?).ok()?;
    plausible_seq(seen.seq, now).then_some(seen)
}

pub fn mark_seen_in(dir: &Path, seq: u64, now: UnixMillis) -> io::Result<()> {
    private_dir(dir)?;
    let _lock = lock(dir)?;
    let seen = LastSeen {
        seq: last_seen_in(dir, now).map_or(seq, |before| before.seq.max(seq)),
        at: now,
    };
    replace(&dir.join("seen.json"), &serde_json::to_vec(&seen)?)
}

pub fn welcomed() -> bool {
    state_dir().is_none_or(|dir| welcomed_in(&dir))
}

pub fn mark_welcomed() -> io::Result<()> {
    state_dir().map_or(Ok(()), |dir| mark_welcomed_in(&dir))
}

pub fn welcomed_in(dir: &Path) -> bool {
    dir.join("welcomed").exists()
}

pub fn mark_welcomed_in(dir: &Path) -> io::Result<()> {
    private_dir(dir)?;
    private_file()
        .append(true)
        .open(dir.join("welcomed"))
        .map(drop)
}

fn plausible(at: UnixMillis, now: UnixMillis) -> bool {
    at.0 <= now.0.saturating_add(CLOCK_SLACK_MS)
}

fn plausible_seq(seq: u64, now: UnixMillis) -> bool {
    seq <= now.0.saturating_add(DAY_MS)
}

fn encode(records: &[Record]) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    for record in records {
        serde_json::to_writer(&mut bytes, record)?;
        bytes.push(b'\n');
    }
    Ok(bytes)
}

pub(crate) fn private_dir(dir: &Path) -> io::Result<()> {
    daemon::ensure_private_dir(dir).map_err(|err| match err {
        DaemonError::Io(err) => err,
        _ => io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("{} must be your own directory, mode 0700", dir.display()),
        ),
    })
}

fn private_file() -> OpenOptions {
    let mut options = OpenOptions::new();
    options.create(true).mode(0o600);
    options
}

fn lock(dir: &Path) -> io::Result<File> {
    let file = private_file().write(true).open(dir.join("history.lock"))?;
    let deadline = Instant::now() + LOCK_WAIT;
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(TryLockError::WouldBlock) if Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(5));
            }
            Err(err) => return Err(err.into()),
        }
    }
}

pub(crate) fn replace(path: &Path, bytes: &[u8]) -> io::Result<()> {
    replace_with(path, |out| out.write_all(bytes))
}

pub(crate) fn replace_with(
    path: &Path,
    write: impl FnOnce(&mut BufWriter<File>) -> io::Result<()>,
) -> io::Result<()> {
    let part = path.with_extension(format!("{}.part", std::process::id()));
    let written = private_file()
        .write(true)
        .truncate(true)
        .open(&part)
        .and_then(|file| {
            let mut out = BufWriter::new(file);
            write(&mut out)?;
            out.into_inner()?.sync_all()
        })
        .and_then(|()| fs::rename(&part, path));
    if written.is_err() {
        let _ = fs::remove_file(&part);
    }
    written
}

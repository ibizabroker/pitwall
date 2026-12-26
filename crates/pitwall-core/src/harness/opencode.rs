use std::collections::HashMap;
use std::ffi::OsString;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{Connection, OpenFlags, Row};

use crate::collector::{
    AccountInfo, CollectError, Collector, Ctx, DayUsage, Demand, Partial, Tail, TranscriptState,
};
use crate::harness::day::local_midnight;
use crate::settings::DaemonSettings;
use crate::snapshot::{AccountId, Harness, TokenTotals};
use crate::units::{UnixMillis, Usd};

const MOST_ROOTS: i64 = 64;

const REQUIRED_COLUMNS: [&str; 15] = [
    "id",
    "parent_id",
    "directory",
    "model",
    "cost",
    "tokens_input",
    "tokens_output",
    "tokens_reasoning",
    "tokens_cache_read",
    "tokens_cache_write",
    "time_created",
    "time_updated",
    "time_busy",
    "time_idle",
    "time_archived",
];

const SESSIONS: &str = "
WITH RECURSIVE
roots AS (
    SELECT id, directory, model, time_created, time_updated, time_busy, time_idle
    FROM session_v2
    WHERE parent_id IS NULL AND time_archived IS NULL
    ORDER BY time_updated DESC
    LIMIT ?1
),
tree(root, id) AS (
    SELECT id, id FROM roots
    UNION
    SELECT tree.root, s.id FROM session_v2 s JOIN tree ON s.parent_id = tree.id
)
SELECT r.id, r.directory,
       CASE WHEN json_valid(r.model) THEN
            CASE WHEN json_type(r.model, '$.id') = 'text' THEN json_extract(r.model, '$.id') END
       END,
       r.time_created, r.time_updated,
       r.time_busy > coalesce(r.time_idle, -1), r.time_idle IS NOT NULL,
       s.id, s.time_created, s.time_updated, s.cost, s.tokens_input,
       s.tokens_output + s.tokens_reasoning, s.tokens_cache_read, s.tokens_cache_write
FROM roots r JOIN tree t ON t.root = r.id JOIN session_v2 s ON s.id = t.id
ORDER BY r.time_updated DESC, r.id, s.id
";

pub struct OpenCodeReader {
    interval: Duration,
    db: Option<PathBuf>,
    open: Option<Db>,
    seen: Option<Stamp>,
    day: DayStart,
}

impl OpenCodeReader {
    pub fn new(settings: &DaemonSettings) -> Self {
        Self::at(settings, db_path(|key| std::env::var_os(key)))
    }

    fn at(settings: &DaemonSettings, db: Option<PathBuf>) -> Self {
        Self {
            interval: settings.interval,
            db,
            open: None,
            seen: None,
            day: DayStart::default(),
        }
    }
}

impl Collector for OpenCodeReader {
    fn name(&self) -> &'static str {
        "opencode"
    }

    fn cadence(&self, demand: &Demand) -> Option<Duration> {
        self.db.as_ref()?;
        demand.interval(self.interval * 2, self.interval * 10)
    }

    fn set_interval(&mut self, interval: Duration) {
        self.interval = interval;
    }

    fn sample(&mut self, ctx: &Ctx, out: &mut Vec<Partial>) -> Result<(), CollectError> {
        let Some(path) = self.db.as_deref() else {
            return Err(CollectError::Unsupported);
        };
        let stamp = match Stamp::of(path) {
            Ok(stamp) => stamp,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                self.open = None;
                self.seen = None;
                return Ok(());
            }
            Err(e) => return Err(CollectError::Transient(format!("opencode: {e}"))),
        };
        let midnight = local_midnight(ctx.wall);
        if self.seen == Some(stamp) && self.day.midnight == midnight {
            return Ok(());
        }
        if !stamp.regular {
            return Err(CollectError::Unsupported);
        }
        let db = match self.open.take() {
            Some(db) if db.inode == stamp.inode => db,
            _ => Db::open(path, stamp.inode)?,
        };
        let rows = db.sessions(path).map_err(|e| {
            CollectError::Transient(format!("opencode: reading sessions failed: {e}"))
        })?;
        self.open = Some(db);
        self.seen = Some(stamp);
        self.day.begin(midnight);

        let account = account_id(path);
        out.push(Partial::Accounts {
            harness: Harness::OpenCode,
            rows: vec![AccountInfo {
                id: account.clone(),
                email: None,
                plan: None,
                extra: None,
            }],
        });
        out.push(Partial::Transcripts {
            harness: Harness::OpenCode,
            rows: rows
                .into_iter()
                .map(|row| row.state(&account, &mut self.day))
                .collect(),
        });
        Ok(())
    }
}

fn db_path(var: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    let set = |key: &str| var(key).filter(|value| !value.is_empty());
    let data = set("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute())
        .or_else(|| set("HOME").map(|home| Path::new(&home).join(".local/share")))
        .map(|dir| dir.join("opencode"));
    match set("OPENCODE_DB") {
        Some(name) if name == ":memory:" => None,
        Some(name) if Path::new(&name).is_absolute() => Some(PathBuf::from(name)),
        Some(name) => data.map(|dir| dir.join(name)),
        None => data.map(|dir| dir.join("opencode.db")),
    }
}

fn account_id(db: &Path) -> AccountId {
    AccountId {
        harness: Harness::OpenCode,
        dir: db.parent().unwrap_or(db).to_path_buf(),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Stamp {
    regular: bool,
    inode: u64,
    db: (i64, i64, u64),
    wal: Option<(i64, i64, u64)>,
}

impl Stamp {
    fn of(path: &Path) -> io::Result<Self> {
        let meta = std::fs::symlink_metadata(path)?;
        let mut wal = path.as_os_str().to_owned();
        wal.push("-wal");
        let wal = match std::fs::symlink_metadata(PathBuf::from(wal)) {
            Ok(meta) => Some(changed(&meta)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(e),
        };
        Ok(Self {
            regular: meta.file_type().is_file(),
            inode: meta.ino(),
            db: changed(&meta),
            wal,
        })
    }
}

fn changed(meta: &std::fs::Metadata) -> (i64, i64, u64) {
    (meta.mtime(), meta.mtime_nsec(), meta.len())
}

struct Db {
    conn: Connection,
    inode: u64,
}

impl Db {
    fn open(path: &Path, inode: u64) -> Result<Self, CollectError> {
        let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let conn = Connection::open_with_flags(path, flags)
            .map_err(|e| CollectError::Transient(format!("opencode: open failed: {e}")))?;
        let transient = |e: rusqlite::Error| CollectError::Transient(format!("opencode: {e}"));
        conn.pragma_update(None, "query_only", true)
            .map_err(transient)?;
        conn.busy_timeout(Duration::ZERO).map_err(transient)?;
        let columns = session_columns(&conn).map_err(transient)?;
        if columns.is_empty() {
            return Err(CollectError::Transient(
                "opencode: no session_v2 table yet".into(),
            ));
        }
        let known = REQUIRED_COLUMNS
            .iter()
            .all(|required| columns.iter().any(|column| column == required));
        if !known || conn.prepare(SESSIONS).is_err() {
            return Err(CollectError::Unsupported);
        }
        Ok(Self { conn, inode })
    }

    fn sessions(&self, path: &Path) -> rusqlite::Result<Vec<SessionRow>> {
        let mut stmt = self.conn.prepare_cached(SESSIONS)?;
        let mut rows = stmt.query([MOST_ROOTS])?;
        let mut sessions: Vec<SessionRow> = Vec::new();
        while let Some(row) = rows.next()? {
            let id: String = row.get(0)?;
            let member = Member::read(row)?;
            match sessions.last_mut() {
                Some(last) if last.id == id => last.members.push(member),
                _ => sessions.push(SessionRow::read(row, path, member)?),
            }
        }
        Ok(sessions)
    }
}

fn session_columns(conn: &Connection) -> rusqlite::Result<Vec<String>> {
    let mut stmt = conn.prepare("SELECT name FROM pragma_table_info('session_v2')")?;
    stmt.query_map([], |row| row.get::<_, String>(0))?.collect()
}

struct SessionRow {
    id: String,
    path: PathBuf,
    cwd: PathBuf,
    model: Option<String>,
    created: UnixMillis,
    updated: UnixMillis,
    tail: Tail,
    members: Vec<Member>,
}

struct Member {
    id: String,
    created: UnixMillis,
    updated: UnixMillis,
    spent: Spent,
}

#[derive(Clone, Copy, Default)]
struct Spent {
    dollars: f64,
    tokens: TokenTotals,
}

impl Spent {
    fn plus(self, other: Self) -> Self {
        Self {
            dollars: self.dollars + other.dollars,
            tokens: self.tokens.saturating_add(other.tokens),
        }
    }
}

impl Member {
    fn read(row: &Row) -> rusqlite::Result<Self> {
        Ok(Self {
            id: row.get(7)?,
            created: millis(row.get(8)?),
            updated: millis(row.get(9)?),
            spent: Spent {
                dollars: row.get::<_, Option<f64>>(10)?.unwrap_or(0.0),
                tokens: TokenTotals {
                    input: count(row.get(11)?),
                    output: count(row.get(12)?),
                    cache_read: count(row.get(13)?),
                    cache_write: count(row.get(14)?),
                    ..TokenTotals::default()
                },
            },
        })
    }
}

#[derive(Default)]
struct DayStart {
    midnight: UnixMillis,
    spent: HashMap<String, (UnixMillis, Spent)>,
}

impl DayStart {
    fn begin(&mut self, midnight: UnixMillis) {
        if self.midnight != midnight {
            self.midnight = midnight;
            self.spent.clear();
        }
    }

    fn spent_before(&mut self, member: &Member) -> Option<Spent> {
        if member.created >= self.midnight {
            return Some(Spent::default());
        }
        let known = self.spent.get(&member.id);
        let seen = known.is_some_and(|(updated, _)| *updated == member.updated);
        if member.updated < self.midnight && !seen {
            let start = (member.updated, member.spent);
            self.spent.insert(member.id.clone(), start);
        }
        self.spent.get(&member.id).map(|(_, spent)| *spent)
    }
}

impl SessionRow {
    fn read(row: &Row, path: &Path, member: Member) -> rusqlite::Result<Self> {
        let busy: Option<bool> = row.get(5)?;
        let idled: bool = row.get(6)?;
        let tail = match (busy, idled) {
            (Some(true), _) => Tail::InProgress,
            (_, true) => Tail::TurnEnded,
            _ => Tail::Unknown,
        };
        Ok(Self {
            id: row.get(0)?,
            path: path.to_path_buf(),
            cwd: PathBuf::from(row.get::<_, String>(1)?),
            model: row.get(2)?,
            created: millis(row.get(3)?),
            updated: millis(row.get(4)?),
            tail,
            members: vec![member],
        })
    }

    fn state(self, account: &AccountId, day: &mut DayStart) -> TranscriptState {
        let mut total = Spent::default();
        let mut before = Some(Spent::default());
        for member in &self.members {
            total = total.plus(member.spent);
            let known = day.spent_before(member);
            before = before.zip(known).map(|(sum, spent)| sum.plus(spent));
        }
        let cost = usd(total.dollars);
        TranscriptState {
            account: account.clone(),
            session_id: self.id,
            path: self.path,
            cwd: Some(self.cwd),
            first_record_at: Some(self.created),
            last_write: self.updated,
            tail: self.tail,
            tail_at: None,
            tokens: total.tokens,
            tokens_by_model: Vec::new(),
            model: self.model,
            reported_cost: Some(cost),
            own_cost: None,
            reading: false,
            today: before.map(|before| DayUsage {
                since: day.midnight,
                tokens: total.tokens.saturating_sub(before.tokens),
                tokens_by_model: Vec::new(),
                reported_cost: Some(Usd(cost.0.saturating_sub(usd(before.dollars).0))),
            }),
        }
    }
}

fn count(v: Option<i64>) -> u64 {
    v.and_then(|v| u64::try_from(v).ok()).unwrap_or(0)
}

fn millis(v: i64) -> UnixMillis {
    UnixMillis(u64::try_from(v).unwrap_or(0))
}

fn usd(dollars: f64) -> Usd {
    if dollars.is_finite() && dollars > 0.0 {
        Usd((dollars * 1_000_000.0).round() as u64)
    } else {
        Usd(0)
    }
}

#[cfg(test)]
mod tests;

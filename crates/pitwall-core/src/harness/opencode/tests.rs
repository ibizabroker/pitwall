use std::time::Instant;

use super::*;

const SCHEMA: &str = "
    PRAGMA journal_mode = WAL;
    CREATE TABLE session_v2 (
        id text PRIMARY KEY, project_id text NOT NULL, parent_id text, slug text NOT NULL,
        directory text NOT NULL, title text, version text NOT NULL, model text,
        cost real DEFAULT 0 NOT NULL,
        tokens_input integer DEFAULT 0 NOT NULL, tokens_output integer DEFAULT 0 NOT NULL,
        tokens_reasoning integer DEFAULT 0 NOT NULL,
        tokens_cache_read integer DEFAULT 0 NOT NULL,
        tokens_cache_write integer DEFAULT 0 NOT NULL,
        time_created integer NOT NULL, time_updated integer NOT NULL,
        time_busy integer, time_idle integer, time_archived integer
    );
    CREATE TABLE session_message (
        id text PRIMARY KEY, session_id text NOT NULL, data text NOT NULL
    );
";

#[derive(Default)]
struct Row {
    id: &'static str,
    parent: Option<&'static str>,
    model: Option<&'static str>,
    cost: f64,
    tokens: [i64; 5],
    created: i64,
    updated: i64,
    busy: Option<i64>,
    idle: Option<i64>,
    archived: Option<i64>,
}

struct Fixture {
    _dir: tempfile::TempDir,
    path: PathBuf,
    writer: Connection,
}

impl Fixture {
    fn new(schema: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("opencode.db");
        let writer = Connection::open(&path).unwrap();
        writer.execute_batch(schema).unwrap();
        Self {
            _dir: dir,
            path,
            writer,
        }
    }

    fn session(&self, row: Row) {
        self.writer
            .execute(
                "INSERT INTO session_v2 (id, project_id, parent_id, slug, directory, title,
                     version, model, cost, tokens_input, tokens_output, tokens_reasoning,
                     tokens_cache_read, tokens_cache_write, time_created, time_updated,
                     time_busy, time_idle, time_archived)
                 VALUES (?1, 'p', ?2, 's', '/work/app', 'secret title', '2', ?3, ?4,
                     ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
                rusqlite::params![
                    row.id,
                    row.parent,
                    row.model,
                    row.cost,
                    row.tokens[0],
                    row.tokens[1],
                    row.tokens[2],
                    row.tokens[3],
                    row.tokens[4],
                    row.created,
                    row.updated,
                    row.busy,
                    row.idle,
                    row.archived
                ],
            )
            .unwrap();
    }

    fn reader(&self) -> OpenCodeReader {
        OpenCodeReader::at(&DaemonSettings::default(), Some(self.path.clone()))
    }
}

fn sample(reader: &mut OpenCodeReader) -> Result<Vec<Partial>, CollectError> {
    sample_at(reader, UnixMillis(0))
}

fn sample_at(reader: &mut OpenCodeReader, wall: UnixMillis) -> Result<Vec<Partial>, CollectError> {
    let ctx = Ctx {
        now: Instant::now(),
        wall,
        dt: None,
        agent_dirs: &[],
    };
    let mut out = Vec::new();
    reader.sample(&ctx, &mut out).map(|()| out)
}

fn transcripts(out: &[Partial]) -> Vec<TranscriptState> {
    out.iter()
        .find_map(|p| match p {
            Partial::Transcripts {
                harness: Harness::OpenCode,
                rows,
            } => Some(rows.clone()),
            _ => None,
        })
        .expect("a Transcripts partial")
}

const MODEL: &str = r#"{"id":"big-model","providerID":"acme"}"#;

#[test]
fn reports_top_level_sessions_with_sub_agent_tokens_and_cost_added() {
    let fx = Fixture::new(SCHEMA);
    fx.session(Row {
        id: "root",
        model: Some(MODEL),
        cost: 1.25,
        tokens: [100, 40, 10, 500, 60],
        created: 1_000,
        updated: 9_000,
        busy: Some(8_000),
        idle: Some(7_000),
        ..Row::default()
    });
    fx.session(Row {
        id: "child",
        parent: Some("root"),
        cost: 0.5,
        tokens: [10, 4, 1, 50, 6],
        created: 2_000,
        updated: 3_000,
        ..Row::default()
    });
    fx.session(Row {
        id: "grandchild",
        parent: Some("child"),
        cost: 0.000_001,
        tokens: [1, 1, 0, 0, 0],
        created: 2_500,
        updated: 2_600,
        ..Row::default()
    });

    let out = sample(&mut fx.reader()).unwrap();

    let account = AccountId {
        harness: Harness::OpenCode,
        dir: fx.path.parent().unwrap().to_path_buf(),
    };
    assert!(out.contains(&Partial::Accounts {
        harness: Harness::OpenCode,
        rows: vec![AccountInfo {
            id: account.clone(),
            email: None,
            plan: None,
            extra: None
        }],
    }));
    assert_eq!(
        transcripts(&out),
        vec![TranscriptState {
            account,
            session_id: "root".into(),
            path: fx.path.clone(),
            cwd: Some(PathBuf::from("/work/app")),
            first_record_at: Some(UnixMillis(1_000)),
            last_write: UnixMillis(9_000),
            tail: Tail::InProgress,
            tail_at: None,
            tokens: TokenTotals {
                input: 111,
                output: 56,
                cache_read: 550,
                cache_write: 66,
                ..TokenTotals::default()
            },
            tokens_by_model: Vec::new(),
            model: Some("big-model".into()),
            reported_cost: Some(Usd(1_750_001)),
            own_cost: None,
            reading: false,
            today: Some(DayUsage {
                since: local_midnight(UnixMillis(0)),
                tokens: TokenTotals {
                    input: 111,
                    output: 56,
                    cache_read: 550,
                    cache_write: 66,
                    ..TokenTotals::default()
                },
                tokens_by_model: Vec::new(),
                reported_cost: Some(Usd(1_750_001)),
            }),
        }]
    );
}

#[test]
fn an_older_session_counts_today_only_from_a_total_seen_before_today() {
    const DAY: u64 = 24 * 3_600_000;
    let now = UnixMillis(1_797_880_000_000);
    let midnight = local_midnight(now);
    let yesterday = midnight.0 as i64 - 5_000;
    let fx = Fixture::new(SCHEMA);
    for (id, parent) in [("root", None), ("child", Some("root"))] {
        let tokens = [100, 0, 0, 0, 0];
        fx.session(Row {
            id,
            parent,
            cost: 1.0,
            tokens,
            created: yesterday,
            updated: yesterday + 1,
            ..Row::default()
        });
    }
    let mut reader = fx.reader();
    let today = |reader: &mut OpenCodeReader, now| {
        let rows = transcripts(&sample_at(reader, now).unwrap());
        let day = rows[0].today.clone()?;
        assert_eq!(day.since, local_midnight(now));
        Some((day.tokens.input, day.reported_cost.unwrap()))
    };
    let spend = |id: &str, at: u64| {
        let sql = "UPDATE session_v2 SET cost = cost + 0.5,
                       tokens_input = tokens_input + 10, time_updated = ?2 WHERE id = ?1";
        fx.writer
            .execute(sql, rusqlite::params![id, at as i64])
            .unwrap();
    };
    assert_eq!(today(&mut reader, now), Some((0, Usd(0))));

    spend("child", yesterday as u64 + 1);
    assert_eq!(today(&mut reader, now), Some((10, Usd(500_000))));

    spend("child", now.0);
    assert_eq!(today(&mut reader, now), Some((20, Usd(1_000_000))));
    assert_eq!(
        today(&mut fx.reader(), now),
        None,
        "a reader that came late"
    );

    let tomorrow = UnixMillis(now.0 + DAY);
    assert_eq!(today(&mut reader, tomorrow), Some((0, Usd(0))));
    spend("root", tomorrow.0);
    assert_eq!(today(&mut reader, tomorrow), Some((10, Usd(500_000))));
}

#[test]
fn busy_and_idle_times_give_the_tail_and_archived_sessions_are_skipped() {
    let fx = Fixture::new(SCHEMA);
    fx.session(Row {
        id: "idle",
        created: 1,
        updated: 50,
        busy: Some(10),
        idle: Some(20),
        ..Row::default()
    });
    fx.session(Row {
        id: "fresh",
        created: 1,
        updated: 40,
        ..Row::default()
    });
    fx.session(Row {
        id: "bad-model",
        model: Some("not json"),
        created: 1,
        updated: 30,
        idle: Some(5),
        ..Row::default()
    });
    fx.session(Row {
        id: "old",
        created: 1,
        updated: 60,
        busy: Some(1),
        archived: Some(61),
        ..Row::default()
    });

    let rows = transcripts(&sample(&mut fx.reader()).unwrap());

    let got: Vec<_> = rows
        .iter()
        .map(|r| (r.session_id.as_str(), r.tail, r.model.clone()))
        .collect();
    assert_eq!(
        got,
        vec![
            ("idle", Tail::TurnEnded, None),
            ("fresh", Tail::Unknown, None),
            ("bad-model", Tail::TurnEnded, None),
        ]
    );
}

#[test]
fn an_unknown_schema_turns_the_reader_off() {
    let fx = Fixture::new(&SCHEMA.replace("time_busy integer, ", ""));

    assert_eq!(sample(&mut fx.reader()), Err(CollectError::Unsupported));
}

#[test]
fn a_database_before_its_migrations_is_retried() {
    let fx = Fixture::new("PRAGMA journal_mode = WAL; CREATE TABLE migrations (id integer);");
    let mut reader = fx.reader();

    assert!(matches!(
        sample(&mut reader),
        Err(CollectError::Transient(_))
    ));

    fx.writer.execute_batch(SCHEMA).unwrap();
    assert!(transcripts(&sample(&mut reader).unwrap()).is_empty());
}

#[test]
fn a_missing_database_reports_nothing_until_it_appears() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("opencode.db");
    let mut reader = OpenCodeReader::at(&DaemonSettings::default(), Some(path.clone()));

    assert_eq!(sample(&mut reader), Ok(vec![]));

    Connection::open(&path)
        .unwrap()
        .execute_batch(SCHEMA)
        .unwrap();
    assert!(transcripts(&sample(&mut reader).unwrap()).is_empty());
}

#[test]
fn an_unchanged_database_is_not_queried_again() {
    let fx = Fixture::new(SCHEMA);
    fx.session(Row {
        id: "a",
        tokens: [1, 0, 0, 0, 0],
        created: 1,
        updated: 2,
        ..Row::default()
    });
    let mut reader = fx.reader();

    assert_eq!(transcripts(&sample(&mut reader).unwrap()).len(), 1);
    assert_eq!(sample(&mut reader), Ok(vec![]));

    fx.session(Row {
        id: "b",
        tokens: [1, 0, 0, 0, 0],
        created: 1,
        updated: 3,
        ..Row::default()
    });
    assert_eq!(transcripts(&sample(&mut reader).unwrap()).len(), 2);
}

#[test]
fn reading_never_writes_to_the_database() {
    let fx = Fixture::new(SCHEMA);
    fx.session(Row {
        id: "a",
        tokens: [1, 0, 0, 0, 0],
        created: 1,
        updated: 2,
        ..Row::default()
    });
    let before = Stamp::of(&fx.path).unwrap();
    let mut reader = fx.reader();

    sample(&mut reader).unwrap();

    assert_eq!(Stamp::of(&fx.path).unwrap(), before);
    let err = reader
        .open
        .as_ref()
        .unwrap()
        .conn
        .execute("DELETE FROM session_v2", [])
        .unwrap_err();
    assert!(err.to_string().contains("readonly"), "{err}");
}

#[test]
fn a_symlinked_database_is_refused() {
    let fx = Fixture::new(SCHEMA);
    let link = fx.path.with_file_name("link.db");
    std::os::unix::fs::symlink(&fx.path, &link).unwrap();
    let mut reader = OpenCodeReader::at(&DaemonSettings::default(), Some(link));

    assert_eq!(sample(&mut reader), Err(CollectError::Unsupported));
}

#[test]
fn database_path_follows_opencode_db_and_the_data_directory() {
    let resolve = |vars: &[(&str, &str)]| {
        db_path(|key| {
            vars.iter()
                .find(|(k, _)| *k == key)
                .map(|(_, v)| OsString::from(v))
        })
    };

    assert_eq!(
        resolve(&[("HOME", "/h")]),
        Some(PathBuf::from("/h/.local/share/opencode/opencode.db"))
    );
    assert_eq!(
        resolve(&[("HOME", "/h"), ("XDG_DATA_HOME", "/x")]),
        Some(PathBuf::from("/x/opencode/opencode.db"))
    );
    assert_eq!(
        resolve(&[("HOME", "/h"), ("XDG_DATA_HOME", "rel")]),
        Some(PathBuf::from("/h/.local/share/opencode/opencode.db"))
    );
    assert_eq!(
        resolve(&[("HOME", "/h"), ("OPENCODE_DB", "other.db")]),
        Some(PathBuf::from("/h/.local/share/opencode/other.db"))
    );
    assert_eq!(
        resolve(&[("HOME", "/h"), ("OPENCODE_DB", "/elsewhere/oc.db")]),
        Some(PathBuf::from("/elsewhere/oc.db"))
    );
    assert_eq!(
        resolve(&[("HOME", "/h"), ("OPENCODE_DB", ":memory:")]),
        None
    );
    assert_eq!(resolve(&[]), None);
}

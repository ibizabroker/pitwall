mod ending;
mod records;
mod rules;
mod saved;

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use self::ending::Ending;
use self::records::ProcessRecords;
pub use self::saved::SavedReads;
use crate::collector::{
    AccountInfo, CollectError, Collector, Ctx, DayUsage, Demand, ModelUse, OwnCost, Partial,
    ReadingUpdate, Tail, TranscriptState,
};
use crate::harness::day::{RecentUsage, local_midnight};
use crate::harness::own_total::{CostState, OwnTotal, Subagent};
use crate::harness::split::Split;
use crate::harness::{self, FileStamp, Homes, JsonlTail, parse_timestamp};
use crate::prices::Prompt;
use crate::settings::DaemonSettings;
use crate::snapshot::{
    AccountId, ExtraUsage, Harness, Reading, ReadingSource, ResetTime, TokenTotals, WindowKind,
};
use crate::units::{Percent, UnixMillis, Usd};

const TRANSCRIPT_HORIZON: Duration = Duration::from_secs(24 * 60 * 60);
const FULL_SCAN: Duration = Duration::from_secs(60);
const FILE_TIME_STEP: Duration = Duration::from_secs(2);
const CONFIG_CAP: u64 = 32 * 1024 * 1024;
const PRIMING_DIVISOR: u64 = 4;

#[derive(Clone, Copy)]
pub struct ReadLimits {
    pub at_least: u64,
    pub at_most: u64,
    pub time: Duration,
}

impl Default for ReadLimits {
    fn default() -> Self {
        Self {
            at_least: 64 * 1024 * 1024,
            at_most: 256 * 1024 * 1024,
            time: Duration::from_millis(500),
        }
    }
}

pub struct ClaudeReader {
    interval: Duration,
    homes: Homes,
    accounts: HashMap<PathBuf, AccountState>,
    midnight: Option<UnixMillis>,
    buf: Vec<u8>,
    limits: ReadLimits,
    priming: bool,
    saved: SavedReads,
}

struct AccountState {
    id: AccountId,
    config: Option<FileStamp>,
    info: AccountInfo,
    last_fetch: Option<UnixMillis>,
    projects: HashMap<PathBuf, Option<UnixMillis>>,
    full_scan_at: Option<UnixMillis>,
    sessions: HashMap<PathBuf, SessionFiles>,
    records: ProcessRecords,
}

struct SessionFiles {
    session_id: String,
    main: Followed,
    ending: Option<Ending>,
    subagent_scan: Option<Option<UnixMillis>>,
    subagents: HashMap<Arc<Path>, Box<Followed>>,
}

struct Followed {
    stamp: Option<FileStamp>,
    caught_up: bool,
    tail: JsonlTail,
    parse: TranscriptParse,
}

impl ClaudeReader {
    pub fn new(settings: &DaemonSettings, homes: Homes) -> Self {
        Self::resume(settings, homes, SavedReads::default())
    }

    pub fn resume(settings: &DaemonSettings, homes: Homes, saved: SavedReads) -> Self {
        Self {
            interval: settings.interval,
            homes,
            accounts: HashMap::new(),
            midnight: None,
            buf: Vec::new(),
            limits: ReadLimits::default(),
            priming: false,
            saved,
        }
    }

    pub fn with_limits(mut self, limits: ReadLimits) -> Self {
        self.limits = limits;
        self
    }

    fn read_transcripts(&mut self, cutoff: UnixMillis, budget: &mut ReadBudget) -> bool {
        let mut finished_running_newest: Vec<(bool, bool, Option<UnixMillis>, PathBuf, PathBuf)> =
            Vec::new();
        for (dir, account) in &self.accounts {
            for (path, session) in &account.sessions {
                finished_running_newest.push((
                    session.ready(),
                    account.records.claim(&session.session_id),
                    harness::stamp(path).ok().map(|s| s.mtime),
                    path.clone(),
                    dir.clone(),
                ));
            }
        }
        finished_running_newest.sort_unstable_by(|a, b| b.cmp(a));
        let mut changed = false;
        for (_, running, _, path, dir) in finished_running_newest {
            let Some(account) = self.accounts.get_mut(&dir) else {
                continue;
            };
            let Some(session) = account.sessions.get_mut(&path) else {
                continue;
            };
            let keep = match session.refresh(&path, &mut self.saved, budget, &mut self.buf) {
                Ok(fresh) => {
                    changed |= fresh;
                    let horizon = TRANSCRIPT_HORIZON.as_millis() as u64;
                    session.forget_before(UnixMillis(cutoff.0.saturating_sub(horizon)));
                    let last_write = session.main.last_write();
                    running || last_write.is_some_and(|at| at >= cutoff)
                }
                Err(_) => false,
            };
            if !keep {
                changed = true;
                account.sessions.remove(&path);
            }
        }
        changed
    }

    fn save(&mut self) {
        let sessions = self.accounts.values().flat_map(|s| &s.sessions);
        self.saved.save(sessions.flat_map(|(path, session)| {
            let subagents = session.subagents.iter();
            std::iter::once((path.as_path(), &session.main))
                .chain(subagents.map(|(path, followed)| (&**path, &**followed)))
        }));
    }
}

struct ReadBudget {
    limits: ReadLimits,
    passed: u64,
    read: u64,
    started: Option<Instant>,
}

impl ReadBudget {
    fn new(mut limits: ReadLimits, priming: bool, accounts: u64) -> Self {
        if priming {
            limits.at_least /= PRIMING_DIVISOR;
            limits.at_most = 0;
        }
        limits.at_least *= accounts;
        Self {
            limits,
            passed: 0,
            read: 0,
            started: None,
        }
    }

    fn is_left(&self) -> bool {
        let in_time = self
            .started
            .is_none_or(|at| at.elapsed() < self.limits.time);
        self.passed < self.limits.at_least || (self.read < self.limits.at_most && in_time)
    }

    fn spend(&mut self, passed: u64, capped: bool) {
        self.passed += passed;
        self.read += if capped { JsonlTail::MAX_READ } else { passed };
    }
}

impl Drop for ClaudeReader {
    fn drop(&mut self) {
        self.save();
    }
}

impl Collector for ClaudeReader {
    fn name(&self) -> &'static str {
        "claude"
    }

    fn cadence(&self, demand: &Demand) -> Option<Duration> {
        demand.interval(self.interval * 2, self.interval * 10)
    }

    fn set_interval(&mut self, interval: Duration) {
        self.interval = interval;
    }

    fn set_priming(&mut self, priming: bool) {
        self.priming = priming;
    }

    fn sample(&mut self, ctx: &Ctx, out: &mut Vec<Partial>) -> Result<(), CollectError> {
        let ids = self.homes.accounts(Harness::ClaudeCode, ctx.agent_dirs);
        let mut budget = ReadBudget::new(self.limits, self.priming, ids.len() as u64);
        let before = self.accounts.len();
        self.accounts
            .retain(|dir, _| ids.iter().any(|id| &id.dir == dir));
        let mut accounts_changed = before != self.accounts.len();
        let midnight = local_midnight(ctx.wall);
        let horizon = TRANSCRIPT_HORIZON.as_millis() as u64;
        let cutoff = UnixMillis(ctx.wall.0.saturating_sub(horizon)).min(midnight);
        let new_day = self.midnight.replace(midnight) != Some(midnight);
        let mut transcripts_changed = accounts_changed || new_day;
        let mut claims_changed = accounts_changed;
        let mut readings = Vec::new();

        for id in ids {
            let state = self.accounts.entry(id.dir.clone()).or_insert_with(|| {
                accounts_changed = true;
                transcripts_changed = true;
                AccountState::new(id)
            });
            if let Some(new) = state.refresh_config() {
                accounts_changed = true;
                readings.extend(new);
            }
            claims_changed |= state.refresh_claims();
            state.find_transcripts(ctx.wall, cutoff, &mut self.saved);
        }
        transcripts_changed |= self.read_transcripts(cutoff, &mut budget);
        self.buf = Vec::new();

        let mut sessions = self.accounts.values().flat_map(|s| s.sessions.values());
        let ready = sessions.all(SessionFiles::ready);
        if self.saved.is_due(transcripts_changed, ready) {
            self.save();
        }

        if accounts_changed {
            let rows = self.accounts.values().map(|s| s.info.clone()).collect();
            out.push(Partial::Accounts {
                harness: Harness::ClaudeCode,
                rows,
            });
        }
        if !readings.is_empty() {
            out.push(Partial::Readings(readings));
        }
        if claims_changed {
            let claims = self
                .accounts
                .values()
                .flat_map(|s| s.records.claims().to_vec());
            out.push(Partial::TranscriptClaims(claims.collect()));
        }
        if transcripts_changed {
            let rows = self
                .accounts
                .values()
                .flat_map(|account| account.rows(midnight))
                .collect();
            out.push(Partial::Transcripts {
                harness: Harness::ClaudeCode,
                rows,
            });
        }
        Ok(())
    }
}

impl AccountState {
    fn new(id: AccountId) -> Self {
        Self {
            info: bare_info(&id),
            id,
            config: None,
            last_fetch: None,
            projects: HashMap::new(),
            full_scan_at: None,
            sessions: HashMap::new(),
            records: ProcessRecords::default(),
        }
    }

    fn refresh_claims(&mut self) -> bool {
        let refreshed = self.records.refresh(&self.id);
        if refreshed.new_session {
            self.projects.clear();
        }
        refreshed.changed
    }

    fn refresh_config(&mut self) -> Option<Vec<ReadingUpdate>> {
        let facts = match harness::read_changed(&config_file(&self.id.dir), CONFIG_CAP, self.config)
        {
            Ok(None) => return None,
            Ok(Some((stamp, bytes))) => {
                self.config = Some(stamp);
                parse_config(&bytes, &self.id)
            }
            Err(_) if self.config.is_none() => return None,
            Err(_) => {
                self.config = None;
                None
            }
        };
        let Some(facts) = facts else {
            self.info = bare_info(&self.id);
            return Some(Vec::new());
        };
        self.info = facts.info;
        if facts.fetched_at.is_none() || facts.fetched_at <= self.last_fetch {
            return Some(Vec::new());
        }
        self.last_fetch = facts.fetched_at;
        Some(facts.readings)
    }

    fn find_transcripts(&mut self, wall: UnixMillis, cutoff: UnixMillis, saved: &mut SavedReads) {
        let full_scan = self
            .full_scan_at
            .is_none_or(|at| wall.0.saturating_sub(at.0) >= FULL_SCAN.as_millis() as u64);
        if full_scan {
            self.full_scan_at = Some(wall);
            self.projects.clear();
        }
        for project in subdirs(&self.id.dir.join("projects")) {
            let mtime = dir_mtime(&project);
            if self.projects.get(&project) == Some(&mtime) {
                continue;
            }
            if is_settled(mtime) {
                self.projects.insert(project.clone(), mtime);
            }
            let claimed = |path: &Path| {
                path.file_stem()
                    .and_then(|stem| stem.to_str())
                    .is_some_and(|stem| self.records.claim(stem))
            };
            let mut found = jsonl_files(&project, cutoff, claimed);
            found.retain(|path| !self.sessions.contains_key(path));
            for path in found {
                if let Some(session) = SessionFiles::new(&path, saved) {
                    self.sessions.insert(path, session);
                }
            }
        }
    }

    fn own_cost(
        &self,
        path: &Path,
        session: &SessionFiles,
        midnight: UnixMillis,
    ) -> Option<OwnCost> {
        let main = &session.main.parse;
        let start = main.own.start()?;
        if main.first_record_at < Some(UnixMillis(start)) {
            return None;
        }
        let related = |(at, other): (&PathBuf, &SessionFiles)| {
            let other = &other.main.parse;
            let began = other.first_record_at;
            let same_folder = at.parent() == path.parent();
            match other.own.start() {
                _ if at == path => false,
                _ if same_folder && began == main.first_record_at => true,
                Some(other) => other == start,
                None => {
                    same_folder && began >= Some(UnixMillis(start)) && began <= main.first_record_at
                }
            }
        };
        if self.sessions.iter().any(related) {
            return None;
        }
        let subagents = session.subagents.values().map(|f| Subagent {
            began: f.parse.first_record_at,
            all: &f.parse.by_model,
            recent: &f.parse.recent,
        });
        main.own.cost(&main.recent, subagents, midnight)
    }

    fn rows(&self, midnight: UnixMillis) -> impl Iterator<Item = TranscriptState> + '_ {
        self.sessions.iter().filter_map(move |(path, session)| {
            let main = &session.main.parse;
            let subagents = session.subagents.values().map(|f| &f.parse);
            let (head, state, tail) = match &session.ending {
                Some(ending) => (ending.head(), ending.state(), ending.tail()),
                None => (main, main, main.tail()),
            };
            Some(TranscriptState {
                account: self.id.clone(),
                session_id: session.session_id.clone(),
                path: path.clone(),
                cwd: head.cwd().map(Path::to_path_buf),
                first_record_at: head.first_record_at(),
                last_write: session.main.last_write()?,
                tail,
                tail_at: state.tail_at(),
                tokens: session_tokens(main, subagents.clone()),
                tokens_by_model: session_tokens_by_model(main, subagents.clone()),
                model: state.model().map(str::to_owned),
                reported_cost: None,
                own_cost: self.own_cost(path, session, midnight),
                reading: !session.ready(),
                today: session_today(main, subagents, midnight),
            })
        })
    }
}

fn bare_info(id: &AccountId) -> AccountInfo {
    AccountInfo {
        id: id.clone(),
        email: None,
        plan: None,
        extra: None,
    }
}

impl SessionFiles {
    fn new(path: &Path, saved: &mut SavedReads) -> Option<Self> {
        let session_id = path.file_stem()?.to_str()?.to_owned();
        Some(Self {
            session_id,
            main: saved.follow(&Arc::from(path)),
            ending: None,
            subagent_scan: None,
            subagents: HashMap::new(),
        })
    }

    fn ready(&self) -> bool {
        self.main.caught_up && self.subagents.values().all(|f| f.caught_up)
    }

    fn forget_before(&mut self, at: UnixMillis) {
        self.main.parse.recent.forget_before(at);
        self.main.parse.own.forget_before(at);
        let resumed = self.main.parse.own.resumed_at();
        let at = resumed.map_or(at, |resumed| at.min(resumed));
        for subagent in self.subagents.values_mut() {
            subagent.parse.recent.forget_before(at);
        }
    }

    fn refresh(
        &mut self,
        path: &Path,
        saved: &mut SavedReads,
        budget: &mut ReadBudget,
        buf: &mut Vec<u8>,
    ) -> io::Result<bool> {
        let mut changed = self.main.refresh(path, budget, buf)?;
        if self.main.caught_up {
            self.ending = None;
        } else {
            changed |= Ending::refresh(&mut self.ending, path, buf)?;
        }
        let dir = path.with_extension("").join("subagents");
        let mtime = dir_mtime(&dir);
        if self.subagent_scan != Some(mtime) {
            self.subagent_scan = is_settled(mtime).then_some(mtime);
            for file in jsonl_files(&dir, UnixMillis(0), |_| true) {
                if !self.subagents.contains_key(file.as_path()) {
                    let file = Arc::from(file);
                    let followed = Box::new(saved.follow(&file));
                    self.subagents.insert(file, followed);
                }
            }
        }
        self.subagents
            .retain(|file, followed| match followed.refresh(file, budget, buf) {
                Ok(fresh) => {
                    changed |= fresh;
                    true
                }
                Err(_) => {
                    changed = true;
                    false
                }
            });
        Ok(changed)
    }
}

impl Followed {
    fn from_top(path: impl Into<Arc<Path>>) -> Self {
        Self {
            stamp: None,
            caught_up: false,
            tail: JsonlTail::new(path),
            parse: TranscriptParse::default(),
        }
    }

    fn last_write(&self) -> Option<UnixMillis> {
        self.stamp.map(|stamp| stamp.mtime)
    }

    fn refresh(
        &mut self,
        path: &Path,
        budget: &mut ReadBudget,
        buf: &mut Vec<u8>,
    ) -> io::Result<bool> {
        let stamp = harness::stamp(path)?;
        if self.caught_up && Some(stamp) == self.stamp {
            return Ok(false);
        }
        let only_appended = |old: FileStamp| {
            (old.dev, old.inode) == (stamp.dev, stamp.inode)
                && old.len <= stamp.len
                && (old == stamp || self.tail.still_fits())
        };
        if !self.stamp.is_none_or(only_appended) {
            *self = Self::from_top(path);
        }
        let was_caught_up = self.caught_up;
        self.stamp = Some(stamp);
        self.caught_up = false;
        let mut read = false;
        while budget.is_left() {
            budget.started.get_or_insert_with(Instant::now);
            let start = self.tail.offset();
            let parse = &mut self.parse;
            let lines = self.tail.read_lines(buf, |line| parse.feed(line))?;
            let passed = self.tail.offset().saturating_sub(start);
            budget.spend(passed, self.tail.capped());
            read |= lines > 0 || self.tail.capped();
            if !self.tail.behind() || (lines == 0 && !self.tail.capped()) {
                self.caught_up = true;
                break;
            }
        }
        Ok(was_caught_up || self.caught_up || read)
    }
}

fn dir_mtime(dir: &Path) -> Option<UnixMillis> {
    let modified = fs::symlink_metadata(dir).ok()?.modified().ok()?;
    let since = modified.duration_since(UNIX_EPOCH).ok()?;
    Some(UnixMillis(since.as_millis() as u64))
}

fn is_settled(mtime: Option<UnixMillis>) -> bool {
    let step = FILE_TIME_STEP.as_millis() as u64;
    mtime.is_none_or(|at| UnixMillis::now().0.saturating_sub(at.0) > step)
}

fn subdirs(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .map(|entry| entry.path())
        .collect()
}

fn jsonl_files(dir: &Path, cutoff: UnixMillis, wanted: impl Fn(&Path) -> bool) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "jsonl"))
        .filter(|path| {
            wanted(path) || harness::stamp(path).is_ok_and(|stamp| stamp.mtime >= cutoff)
        })
        .collect()
}

pub fn config_file(dir: &Path) -> PathBuf {
    match (dir.file_name(), dir.parent()) {
        (Some(name), Some(parent)) if name == ".claude" => parent.join(".claude.json"),
        _ => dir.join(".claude.json"),
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ConfigFacts {
    pub info: AccountInfo,
    pub fetched_at: Option<UnixMillis>,
    pub readings: Vec<ReadingUpdate>,
}

#[derive(Deserialize)]
struct ConfigFile {
    #[serde(rename = "cachedUsageUtilization")]
    usage: Option<Lenient<UsageCache>>,
    #[serde(rename = "oauthAccount")]
    account: Option<Lenient<OauthAccount>>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Lenient<T> {
    Known(T),
    Other(serde::de::IgnoredAny),
}

impl<T> Lenient<T> {
    fn known(self) -> Option<T> {
        match self {
            Self::Known(value) => Some(value),
            Self::Other(_) => None,
        }
    }
}

#[derive(Deserialize)]
struct OauthAccount {
    #[serde(rename = "emailAddress")]
    email: Option<String>,
    #[serde(rename = "userRateLimitTier")]
    user_tier: Option<String>,
    #[serde(rename = "organizationRateLimitTier")]
    organization_tier: Option<String>,
}

#[derive(Deserialize)]
struct UsageCache {
    #[serde(rename = "fetchedAtMs")]
    fetched_at_ms: Option<f64>,
    utilization: Option<Lenient<Utilization>>,
}

#[derive(Deserialize)]
struct Utilization {
    five_hour: Option<Lenient<CachedWindow>>,
    seven_day: Option<Lenient<CachedWindow>>,
    seven_day_opus: Option<Lenient<CachedWindow>>,
    seven_day_sonnet: Option<Lenient<CachedWindow>>,
    extra_usage: Option<Lenient<CachedExtra>>,
}

#[derive(Deserialize)]
struct CachedWindow {
    utilization: Option<f64>,
    utilization_precise: Option<f64>,
    resets_at: Option<String>,
}

#[derive(Deserialize)]
struct CachedExtra {
    is_enabled: Option<bool>,
    currency: Option<String>,
    used_credits: Option<f64>,
    monthly_limit: Option<f64>,
    decimal_places: Option<u32>,
    used_dollars: Option<f64>,
    limit_dollars: Option<f64>,
    resets_at: Option<String>,
}

const FIVE_HOURS_S: u32 = 5 * 60 * 60;
const SEVEN_DAYS_S: u32 = 7 * 24 * 60 * 60;

pub fn parse_config(bytes: &[u8], account: &AccountId) -> Option<ConfigFacts> {
    let file: ConfigFile = serde_json::from_slice(bytes).ok()?;
    let oauth = file.account.and_then(Lenient::known);
    let usage = file.usage.and_then(Lenient::known);
    let fetched_at = usage
        .as_ref()
        .and_then(|cache| cache.fetched_at_ms)
        .filter(|ms| ms.is_finite() && *ms > 0.0)
        .map(|ms| UnixMillis(ms as u64));
    let utilization = usage
        .and_then(|cache| cache.utilization)
        .and_then(Lenient::known);

    let mut readings = Vec::new();
    let mut extra = None;
    if let Some(util) = utilization {
        extra = util
            .extra_usage
            .and_then(Lenient::known)
            .and_then(extra_usage);
        if let Some(observed_at) = fetched_at {
            let windows = [
                (WindowKind::ClaudeFiveHour, FIVE_HOURS_S, util.five_hour),
                (WindowKind::ClaudeSevenDay, SEVEN_DAYS_S, util.seven_day),
                (
                    WindowKind::ClaudeSevenDayOpus,
                    SEVEN_DAYS_S,
                    util.seven_day_opus,
                ),
                (
                    WindowKind::ClaudeSevenDaySonnet,
                    SEVEN_DAYS_S,
                    util.seven_day_sonnet,
                ),
            ];
            for (window, length_s, cached) in windows {
                let Some(cached) = cached.and_then(Lenient::known) else {
                    continue;
                };
                let Some(used) = cached.utilization_precise.or(cached.utilization) else {
                    continue;
                };
                readings.push(ReadingUpdate {
                    account: account.clone(),
                    window,
                    length_s: Some(length_s),
                    reading: Reading {
                        used: Percent::new(used as f32),
                        resets_at: cached
                            .resets_at
                            .as_deref()
                            .and_then(parse_timestamp)
                            .map(|at| ResetTime::Reported { at }),
                        source: ReadingSource::ClaudeConfigCache,
                        observed_at,
                    },
                    extra: None,
                });
            }
        }
    }

    let (email, plan) = match oauth {
        Some(oauth) => (oauth.email, oauth.user_tier.or(oauth.organization_tier)),
        None => (None, None),
    };
    Some(ConfigFacts {
        info: AccountInfo {
            id: account.clone(),
            email,
            plan,
            extra,
        },
        fetched_at,
        readings,
    })
}

pub fn extra_from_value(value: &serde_json::Value) -> Option<ExtraUsage> {
    serde_json::from_value::<CachedExtra>(value.clone())
        .ok()
        .and_then(extra_usage)
}

fn extra_usage(cached: CachedExtra) -> Option<ExtraUsage> {
    if cached.is_enabled == Some(false) {
        return None;
    }
    if cached.currency.as_deref().is_some_and(|c| c != "USD") {
        return None;
    }
    let (used, limit) = match (cached.used_dollars, cached.used_credits) {
        (Some(used), _) => (dollars(used), cached.limit_dollars.and_then(dollars)),
        (None, Some(used)) => {
            let scale = 10f64.powi(cached.decimal_places.unwrap_or(2) as i32);
            let minor = |amount: f64| dollars(amount / scale);
            (minor(used), cached.monthly_limit.and_then(minor))
        }
        (None, None) => return None,
    };
    Some(ExtraUsage {
        used: used?,
        limit,
        resets_at: cached.resets_at.as_deref().and_then(parse_timestamp),
    })
}

fn dollars(amount: f64) -> Option<Usd> {
    (amount.is_finite() && amount >= 0.0).then(|| Usd((amount * 1_000_000.0).round() as u64))
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct TranscriptParse {
    cwd: Option<PathBuf>,
    first_record_at: Option<UnixMillis>,
    model: Option<String>,
    tokens: TokenTotals,
    by_model: Split,
    recent: RecentUsage,
    own: OwnTotal,
    last_message: Option<CountedMessage>,
    pending: Vec<PendingTool>,
    started: HashSet<String>,
    last: Last,
    last_at: Option<UnixMillis>,
    main_message: Option<String>,
    settled: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
struct CountedMessage {
    id: String,
    model: Option<String>,
    at: Option<UnixMillis>,
    usage: TokenTotals,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
struct PendingTool {
    id: String,
    runs_subagent: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
enum Last {
    #[default]
    Nothing,
    Assistant {
        stop_reason: Option<String>,
    },
    Prompt,
    Compacted,
    Interrupted,
    TurnDone,
}

#[derive(Deserialize)]
struct Record {
    #[serde(rename = "type")]
    kind: Option<String>,
    subtype: Option<String>,
    timestamp: Option<String>,
    cwd: Option<PathBuf>,
    #[serde(rename = "isSidechain")]
    sidechain: Option<bool>,
    #[serde(rename = "isMeta")]
    meta: Option<bool>,
    #[serde(rename = "isCompactSummary")]
    compact_summary: Option<bool>,
    #[serde(rename = "toolUseId")]
    tool_use_id: Option<String>,
    message: Option<Message>,
}

#[derive(Deserialize)]
struct Message {
    id: Option<String>,
    model: Option<String>,
    stop_reason: Option<String>,
    usage: Option<Usage>,
    #[serde(default)]
    content: Content,
}

#[derive(Deserialize)]
struct Usage {
    input_tokens: Option<u64>,
    output_tokens: Option<u64>,
    cache_read_input_tokens: Option<u64>,
    cache_creation_input_tokens: Option<u64>,
    cache_creation: Option<CacheCreation>,
}

#[derive(Deserialize)]
struct CacheCreation {
    ephemeral_1h_input_tokens: Option<u64>,
}

#[derive(Default)]
struct Content(Vec<Block>);

#[derive(Deserialize)]
struct Block {
    #[serde(rename = "type")]
    kind: Option<String>,
    id: Option<String>,
    name: Option<String>,
    tool_use_id: Option<String>,
    text: Option<String>,
}

impl<'de> Deserialize<'de> for Content {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Visitor;
        impl<'de> serde::de::Visitor<'de> for Visitor {
            type Value = Content;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a string or a list of content blocks")
            }
            fn visit_str<E>(self, text: &str) -> Result<Content, E> {
                Ok(Content(vec![Block {
                    kind: Some("text".into()),
                    id: None,
                    name: None,
                    tool_use_id: None,
                    text: Some(text.to_owned()),
                }]))
            }
            fn visit_seq<A: serde::de::SeqAccess<'de>>(
                self,
                mut seq: A,
            ) -> Result<Content, A::Error> {
                let mut blocks = Vec::new();
                while let Some(block) = seq.next_element()? {
                    blocks.push(block);
                }
                Ok(Content(blocks))
            }
            fn visit_unit<E>(self) -> Result<Content, E> {
                Ok(Content::default())
            }
        }
        deserializer.deserialize_any(Visitor)
    }
}

const INTERRUPTED: &str = "[Request interrupted by user";
const LOCAL_COMMAND: [&str; 3] = [
    "<command-name>",
    "<local-command-stdout>",
    "<local-command-stderr>",
];
const SUBAGENT_TOOLS: [&str; 2] = ["Agent", "Task"];
const SYNTHETIC_MODEL: &str = "<synthetic>";

impl TranscriptParse {
    pub fn feed(&mut self, line: &str) {
        let Ok(record) = serde_json::from_str::<Record>(line) else {
            return;
        };
        let at = record.timestamp.as_deref().and_then(parse_timestamp);
        if self.first_record_at.is_none() {
            self.first_record_at = at;
        }
        if self.cwd.is_none() {
            self.cwd = record.cwd.clone();
        }
        let main_thread = record.sidechain != Some(true) && record.meta != Some(true);
        if let Some(at) = at {
            self.own.seen(at);
        }
        match (record.kind.as_deref(), record.message) {
            (Some("cost-state"), _) => {
                self.own.mark(serde_json::from_str::<CostState>(line).ok());
            }
            (Some("assistant"), Some(message)) => {
                self.assistant(message, at, main_thread);
                if main_thread {
                    self.last_at = at;
                }
            }
            (Some("user"), Some(message)) if main_thread => {
                if self.user(message) {
                    self.last_at = at;
                }
                if record.compact_summary == Some(true) {
                    self.last = Last::Compacted;
                }
            }
            (Some("system"), _)
                if main_thread && record.subtype.as_deref() == Some("turn_duration") =>
            {
                self.end_turn(Last::TurnDone);
                self.last_at = at;
            }
            (Some("call-started"), _) => {
                if let Some(id) = record.tool_use_id {
                    self.started.insert(id);
                }
            }
            _ => {}
        }
    }

    fn assistant(&mut self, message: Message, at: Option<UnixMillis>, main_thread: bool) {
        if let Some(usage) = message.usage {
            let cache_write = usage.cache_creation_input_tokens.unwrap_or(0);
            let for_an_hour = usage
                .cache_creation
                .and_then(|c| c.ephemeral_1h_input_tokens);
            let usage = TokenTotals {
                input: usage.input_tokens.unwrap_or(0),
                output: usage.output_tokens.unwrap_or(0),
                cache_read: usage.cache_read_input_tokens.unwrap_or(0),
                cache_write,
                cache_write_1h: for_an_hour.unwrap_or(0).min(cache_write),
            };
            let model = message
                .model
                .clone()
                .filter(|model| model != SYNTHETIC_MODEL);
            let (previous, model, at) = match (message.id.clone(), &mut self.last_message) {
                (Some(id), Some(last)) if last.id == id => {
                    let previous = std::mem::replace(&mut last.usage, usage);
                    (previous, last.model.clone(), last.at)
                }
                (Some(id), _) => {
                    self.last_message = Some(CountedMessage {
                        id,
                        model: model.clone(),
                        at,
                        usage,
                    });
                    (TokenTotals::default(), model, at)
                }
                (None, _) => (TokenTotals::default(), model, at),
            };
            let none = TokenTotals::default();
            for (prompt, out, back) in [
                (Prompt::of(&previous), previous, none),
                (Prompt::of(&usage), none, usage),
            ] {
                self.recent.replace(at, model.as_deref(), prompt, out, back);
                if let Some(model) = &model {
                    self.by_model.replace(model, prompt, out, back);
                }
            }
            if let Some(model) = &model {
                self.own.used(model, previous, usage);
            }
            self.tokens = self.tokens.saturating_sub(previous).saturating_add(usage);
        }
        if !main_thread {
            return;
        }
        if message.id.is_some() && message.id != self.main_message {
            self.settled |= self.main_message.is_some();
            self.main_message = message.id;
            self.pending.clear();
        }
        if let Some(model) = message.model.filter(|model| model != SYNTHETIC_MODEL) {
            self.model = Some(model);
        }
        for block in message.content.0 {
            if block.kind.as_deref() == Some("tool_use")
                && let Some(id) = block.id
            {
                let runs_subagent = block
                    .name
                    .as_deref()
                    .is_some_and(|n| SUBAGENT_TOOLS.contains(&n));
                self.pending.push(PendingTool { id, runs_subagent });
            }
        }
        self.last = Last::Assistant {
            stop_reason: message.stop_reason,
        };
    }

    fn user(&mut self, message: Message) -> bool {
        let mut tool_results = false;
        for block in &message.content.0 {
            match block.kind.as_deref() {
                Some("tool_result") => {
                    tool_results = true;
                    if let Some(id) = &block.tool_use_id {
                        self.pending.retain(|tool| &tool.id != id);
                        self.started.remove(id);
                    }
                }
                Some("text")
                    if block
                        .text
                        .as_deref()
                        .is_some_and(|t| t.starts_with(INTERRUPTED)) =>
                {
                    self.end_turn(Last::Interrupted);
                    return true;
                }
                Some("text")
                    if block
                        .text
                        .as_deref()
                        .is_some_and(|t| LOCAL_COMMAND.iter().any(|tag| t.starts_with(tag))) =>
                {
                    return self.local_command();
                }
                _ => {}
            }
        }
        if !tool_results {
            self.pending.clear();
            self.started.clear();
            self.settled = true;
        }
        self.last = Last::Prompt;
        true
    }

    fn end_turn(&mut self, last: Last) {
        self.pending.clear();
        self.started.clear();
        self.last = last;
        self.settled = true;
    }

    fn local_command(&mut self) -> bool {
        let free = matches!(self.last, Last::Nothing | Last::Compacted);
        if free {
            self.last = Last::TurnDone;
        }
        free
    }

    pub fn tokens(&self) -> TokenTotals {
        self.tokens
    }

    pub fn model(&self) -> Option<&str> {
        self.model.as_deref()
    }

    pub fn cwd(&self) -> Option<&Path> {
        self.cwd.as_deref()
    }

    pub fn first_record_at(&self) -> Option<UnixMillis> {
        self.first_record_at
    }

    pub fn tail_at(&self) -> Option<UnixMillis> {
        self.last_at
    }

    pub fn tail(&self) -> Tail {
        match &self.last {
            Last::Nothing => Tail::Unknown,
            Last::TurnDone | Last::Interrupted => Tail::TurnEnded,
            Last::Prompt | Last::Compacted => Tail::InProgress,
            Last::Assistant { .. } if !self.pending.is_empty() => {
                let blocked = self
                    .pending
                    .iter()
                    .any(|tool| !tool.runs_subagent && !self.started.contains(&tool.id));
                if blocked {
                    Tail::ToolCallPending
                } else {
                    Tail::InProgress
                }
            }
            Last::Assistant {
                stop_reason: Some(reason),
            } if reason != "tool_use" => Tail::TurnEnded,
            Last::Assistant { .. } => Tail::InProgress,
        }
    }
}

pub fn session_tokens<'a>(
    main: &TranscriptParse,
    subagents: impl IntoIterator<Item = &'a TranscriptParse>,
) -> TokenTotals {
    subagents
        .into_iter()
        .fold(main.tokens(), |total, subagent| {
            total.saturating_add(subagent.tokens())
        })
}

pub fn session_tokens_by_model<'a>(
    main: &'a TranscriptParse,
    subagents: impl IntoIterator<Item = &'a TranscriptParse> + Clone,
) -> Vec<ModelUse> {
    let mut split = Split::default();
    for parse in std::iter::once(main).chain(subagents.clone()) {
        split.add(&parse.by_model);
    }
    split.summing_to(session_tokens(main, subagents), main.model())
}

fn session_today<'a>(
    main: &'a TranscriptParse,
    subagents: impl IntoIterator<Item = &'a TranscriptParse>,
    midnight: UnixMillis,
) -> Option<DayUsage> {
    let mut tokens = TokenTotals::default();
    let mut split = Split::default();
    for parse in std::iter::once(main).chain(subagents) {
        for (model, prompt, used) in parse.recent.since(midnight)? {
            tokens = tokens.saturating_add(used);
            if let Some(model) = model {
                split.replace(model, prompt, TokenTotals::default(), used);
            }
        }
    }
    Some(DayUsage {
        since: midnight,
        tokens,
        tokens_by_model: split.summing_to(tokens, main.model()),
        reported_cost: None,
    })
}

#[cfg(test)]
mod tests;

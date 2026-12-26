use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Deserialize;

use crate::collector::{AccountInfo, CollectError, Collector, Ctx, Demand, Partial, ReadingUpdate};
use crate::harness::{self, FileStamp, Homes, parse_timestamp};
use crate::settings::DaemonSettings;
use crate::snapshot::{
    AccountId, ExtraUsage, Harness, Reading, ReadingSource, ResetTime, TokenTotals, WindowKind,
};
use crate::units::{Percent, UnixMillis, Usd};

const CONFIG_CAP: u64 = 32 * 1024 * 1024;

pub struct ClaudeReader {
    interval: Duration,
    homes: Homes,
    accounts: HashMap<PathBuf, AccountState>,
}

struct AccountState {
    id: AccountId,
    config: Option<FileStamp>,
    info: AccountInfo,
    last_fetch: Option<UnixMillis>,
}

impl ClaudeReader {
    pub fn new(settings: &DaemonSettings, homes: Homes) -> Self {
        Self {
            interval: settings.interval,
            homes,
            accounts: HashMap::new(),
        }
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

    fn sample(&mut self, ctx: &Ctx, out: &mut Vec<Partial>) -> Result<(), CollectError> {
        let ids = self.homes.accounts(Harness::ClaudeCode, ctx.agent_dirs);
        let before = self.accounts.len();
        self.accounts
            .retain(|dir, _| ids.iter().any(|id| &id.dir == dir));
        let mut accounts_changed = before != self.accounts.len();
        let mut readings = Vec::new();

        for id in ids {
            let state = self.accounts.entry(id.dir.clone()).or_insert_with(|| {
                accounts_changed = true;
                AccountState::new(id)
            });
            if let Some(new) = state.refresh_config() {
                accounts_changed = true;
                readings.extend(new);
            }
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
        }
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
}

fn bare_info(id: &AccountId) -> AccountInfo {
    AccountInfo {
        id: id.clone(),
        email: None,
        plan: None,
        extra: None,
    }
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

#[derive(Clone, Debug, Default)]
pub struct TranscriptParse {
    cwd: Option<PathBuf>,
    first_record_at: Option<UnixMillis>,
    model: Option<String>,
    tokens: TokenTotals,
    last_message: Option<CountedMessage>,
}

#[derive(Clone, Debug)]
struct CountedMessage {
    id: String,
    usage: TokenTotals,
}

#[derive(Deserialize)]
struct Record {
    #[serde(rename = "type")]
    kind: Option<String>,
    timestamp: Option<String>,
    cwd: Option<PathBuf>,
    #[serde(rename = "isSidechain")]
    sidechain: Option<bool>,
    #[serde(rename = "isMeta")]
    meta: Option<bool>,
    message: Option<Message>,
}

#[derive(Deserialize)]
struct Message {
    id: Option<String>,
    model: Option<String>,
    usage: Option<Usage>,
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
        if let (Some("assistant"), Some(message)) = (record.kind.as_deref(), record.message) {
            self.assistant(message, main_thread);
        }
    }

    fn assistant(&mut self, message: Message, main_thread: bool) {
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
            let previous = match (&message.id, &mut self.last_message) {
                (Some(id), Some(last)) if last.id == *id => {
                    std::mem::replace(&mut last.usage, usage)
                }
                (Some(id), _) => {
                    let id = id.clone();
                    self.last_message = Some(CountedMessage { id, usage });
                    TokenTotals::default()
                }
                (None, _) => TokenTotals::default(),
            };
            self.tokens = self.tokens.saturating_sub(previous).saturating_add(usage);
        }
        if !main_thread {
            return;
        }
        if let Some(model) = message.model.filter(|model| model != SYNTHETIC_MODEL) {
            self.model = Some(model);
        }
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
}

#[cfg(test)]
mod tests;

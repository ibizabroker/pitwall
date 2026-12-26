use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::session::Harness;
use crate::units::{Percent, UnixMillis, Usd, lossy_path};

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Hash)]
pub struct AccountId {
    pub harness: Harness,
    #[serde(serialize_with = "lossy_path")]
    pub dir: PathBuf,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Account {
    pub id: AccountId,
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plan: Option<String>,
    pub windows: Vec<UsageWindow>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub extra: Option<ExtraUsage>,
    pub live_check: LiveCheckState,
}

impl Account {
    pub fn binding(&self) -> Option<&UsageWindow> {
        self.windows
            .iter()
            .filter_map(|window| window.used().map(|used| (used, window)))
            .max_by(|(a, _), (b, _)| a.get().total_cmp(&b.get()))
            .map(|(_, window)| window)
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct UsageWindow {
    pub kind: WindowKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub length_s: Option<u32>,
    pub state: WindowState,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub history: Vec<UsagePoint>,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub struct UsagePoint {
    pub at: UnixMillis,
    pub used: Percent,
}

impl UsageWindow {
    pub const MAX_POINTS: usize = 200;

    pub fn used(&self) -> Option<Percent> {
        match &self.state {
            WindowState::Known { reading, .. } => Some(reading.used),
            WindowState::Renewed { .. } | WindowState::Unknown => None,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum WindowKind {
    ClaudeFiveHour,
    ClaudeSevenDay,
    ClaudeSevenDayOpus,
    ClaudeSevenDaySonnet,
    CodexPrimary,
    CodexSecondary,
    #[serde(other)]
    Unknown,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum WindowState {
    Known {
        reading: Reading,
        #[serde(skip_serializing_if = "Option::is_none")]
        pace: Option<Pace>,
        #[serde(skip_serializing_if = "Option::is_none")]
        forecast: Option<Forecast>,
    },
    Renewed {
        renewed_at: UnixMillis,
        last: Reading,
    },
    #[serde(other)]
    Unknown,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Reading {
    pub used: Percent,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<ResetTime>,
    pub source: ReadingSource,
    pub observed_at: UnixMillis,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ResetTime {
    Reported {
        at: UnixMillis,
    },
    Inferred {
        at: UnixMillis,
    },
    #[serde(other)]
    Unknown,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum ReadingSource {
    ClaudeConfigCache,
    ClaudeLiveCheck,
    CodexSessionLog,
    CodexLiveCheck,
    #[serde(other)]
    Unknown,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Pace {
    pub elapsed: Percent,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Forecast {
    pub burn_per_hour: f32,
    pub outcome: ForecastOutcome,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ForecastOutcome {
    RunsOutAt {
        at: UnixMillis,
    },
    LastsUntilReset,
    #[serde(other)]
    Unknown,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct ExtraUsage {
    pub used: Usd,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limit: Option<Usd>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<UnixMillis>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LiveCheckState {
    Off,
    Scheduled {
        next_at: UnixMillis,
    },
    Running {
        since: UnixMillis,
    },
    Failed {
        next_at: UnixMillis,
        failures: u8,
        error: LiveCheckError,
    },
    #[serde(other)]
    Unknown,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum LiveCheckError {
    CliMissing,
    Timeout,
    ServedFromCache,
    NotLoggedIn,
    BadOutput,
    #[serde(other)]
    Unknown,
}

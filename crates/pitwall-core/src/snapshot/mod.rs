pub mod event;
pub mod process;
pub mod session;
pub mod system;
pub mod usage;

use std::sync::Arc;

use serde::{Deserialize, Serialize};

pub use event::*;
pub use process::*;
pub use session::*;
pub use system::*;
pub use usage::*;

use crate::settings::ViewSettings;
use crate::units::{Bytes, Cores, Pid, UnixMillis};

pub const SCHEMA: u32 = 1;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Snapshot {
    pub schema: u32,
    pub seq: u64,
    pub taken_at: UnixMillis,
    pub host: Arc<Host>,
    pub system: System,
    pub processes: ProcessTable,
    pub sessions: Arc<Vec<Session>>,
    pub usage: Arc<Vec<Account>>,
    pub events: Arc<Vec<Event>>,
    pub pitwall: SelfCost,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Host {
    pub os: Os,
    pub os_version: String,
    pub arch: Arch,
    pub cpu_model: String,
    pub logical_cores: u16,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum Os {
    Macos,
    Linux,
    #[serde(other)]
    Unknown,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum Arch {
    Aarch64,
    X86_64,
    #[serde(other)]
    Unknown,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct SelfCost {
    pub version: String,
    pub config_hash: u64,
    pub pid: Pid,
    pub cpu: Cores,
    pub rss: Bytes,
    pub uptime_ms: u64,
    pub clients: u16,
}

impl Snapshot {
    pub fn orphans(&self) -> Vec<&Process> {
        self.sessions
            .iter()
            .filter(|session| matches!(session.state, SessionState::Ended { .. }))
            .flat_map(|session| &session.descendants)
            .filter_map(|key| self.processes.get(*key))
            .collect()
    }

    pub fn waiting(&self) -> Vec<&Session> {
        let mut waiting: Vec<(UnixMillis, &Session)> = self
            .sessions
            .iter()
            .filter_map(|session| match &session.state {
                SessionState::Live {
                    activity: Activity::Waiting { since, .. },
                } => Some((*since, session)),
                _ => None,
            })
            .collect();
        waiting.sort_by_key(|(since, _)| *since);
        waiting.into_iter().map(|(_, session)| session).collect()
    }

    pub fn alert(&self, enabled: &[Threshold]) -> Option<Threshold> {
        let highest = self
            .usage
            .iter()
            .filter_map(|account| account.binding()?.used())
            .max_by(|a, b| a.get().total_cmp(&b.get()))?;
        Threshold::reached(highest, enabled)
    }

    pub fn redact(&mut self, view: &ViewSettings) {
        for row in &mut self.processes.rows {
            row.args = row.shown_args().filter(|_| view.full_cmd);
            row.args_end = None;
        }
        self.redact_emails(view);
    }

    pub fn redact_emails(&mut self, view: &ViewSettings) {
        if !view.show_account_email && self.usage.iter().any(|account| account.email.is_some()) {
            for account in Arc::make_mut(&mut self.usage) {
                account.email = None;
            }
        }
    }
}

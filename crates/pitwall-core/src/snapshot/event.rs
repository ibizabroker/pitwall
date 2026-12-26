use serde::{Deserialize, Serialize};

use super::process::ProcKey;
use super::session::WaitReason;
use super::system::PressureLevel;
use super::usage::{AccountId, WindowKind};
use crate::units::{Percent, UnixMillis};

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Event {
    pub seq: u64,
    pub at: UnixMillis,
    pub kind: EventKind,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum EventKind {
    UsageThreshold {
        account: AccountId,
        window: WindowKind,
        threshold: Threshold,
        used: Percent,
    },
    UsageRenewed {
        account: AccountId,
        window: WindowKind,
    },
    MemoryPressure {
        level: PressureLevel,
    },
    SessionWaiting {
        agent: ProcKey,
        reason: WaitReason,
    },
    SessionEnded {
        agent: ProcKey,
        orphans: u16,
    },
    PortExposed {
        agent: ProcKey,
        port: u16,
    },
    #[serde(other)]
    Unknown,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum Threshold {
    P50,
    P75,
    P90,
    P100,
    #[serde(other)]
    Unknown,
}

impl Threshold {
    pub const ALL: [Threshold; 4] = [Self::P50, Self::P75, Self::P90, Self::P100];

    pub fn percent(self) -> Option<Percent> {
        let value = match self {
            Self::P50 => 50.0,
            Self::P75 => 75.0,
            Self::P90 => 90.0,
            Self::P100 => 100.0,
            Self::Unknown => return None,
        };
        Some(Percent::new(value))
    }

    pub fn reached(used: Percent, enabled: &[Threshold]) -> Option<Threshold> {
        enabled
            .iter()
            .filter_map(|threshold| Some((threshold.percent()?, *threshold)))
            .filter(|(at, _)| used >= *at)
            .max_by(|(a, _), (b, _)| a.get().total_cmp(&b.get()))
            .map(|(_, threshold)| threshold)
    }
}

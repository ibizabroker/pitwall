use serde::{Deserialize, Serialize};

use crate::units::{Bytes, BytesPerSec, Cores, Pid, UnixMillis, Watts};

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ProcKey {
    pub pid: Pid,
    pub start: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct ProcessTable {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub at: Option<UnixMillis>,
    pub scope: ProcScope,
    pub rows: Vec<Process>,
}

#[derive(
    Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord,
)]
#[serde(rename_all = "snake_case")]
pub enum ProcScope {
    #[default]
    SessionsOnly,
    All,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Process {
    pub key: ProcKey,
    pub ppid: Pid,
    pub pgid: Pid,
    pub uid: u32,
    pub started_at: UnixMillis,
    pub exe: String,
    pub argc: u16,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub args: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub args_end: Option<u16>,
    pub cpu: Cores,
    pub mem: Bytes,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub power: Option<Watts>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disk_read: Option<BytesPerSec>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disk_write: Option<BytesPerSec>,
}

impl Process {
    pub fn shown_args(&self) -> Option<String> {
        let args = self.args.as_deref()?;
        let Some(end) = self.args_end else {
            return Some(args.to_owned());
        };
        Some(args.chars().take(end.into()).chain(['…']).collect())
    }
}

impl ProcessTable {
    pub fn get(&self, key: ProcKey) -> Option<&Process> {
        self.rows
            .binary_search_by_key(&key, |row| row.key)
            .ok()
            .map(|index| &self.rows[index])
    }
}

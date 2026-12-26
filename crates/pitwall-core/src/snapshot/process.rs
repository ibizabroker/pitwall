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

const ARGS_CAP: usize = 256;

pub(crate) fn join_args(args: &[String]) -> (Option<String>, Option<u16>) {
    let is_variable = |arg: &String| arg.contains('=') && !arg.starts_with('-');
    let is_own = |arg: &String| !arg.is_empty() && !is_variable(arg);
    let own = args.iter().rposition(is_own).map_or(0, |at| at + 1);
    let end = args[own..].iter().any(is_variable).then(|| {
        let chars = args[..own].iter().map(|arg| arg.chars().count() + 1);
        chars.sum::<usize>().min(ARGS_CAP) as u16
    });
    let joined = args.iter().flat_map(|arg| [" ", arg]).flat_map(str::chars);
    let joined: String = joined.skip(1).take(ARGS_CAP).collect();
    ((!args.is_empty()).then_some(joined), end)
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

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(args: &[&str]) -> Option<String> {
        let args: Vec<String> = args.iter().map(|arg| arg.to_string()).collect();
        let text = include_str!("../../tests/fixtures/snapshot-v1.json");
        let snapshot: crate::snapshot::Snapshot = serde_json::from_str(text).unwrap();
        let mut process = snapshot.processes.rows[0].clone();
        (process.args, process.args_end) = join_args(&args);
        process.shown_args()
    }

    #[test]
    fn what_may_be_a_variable_at_the_end_is_not_shown() {
        for (args, want) in [
            (&["--resume", "two words"][..], "--resume two words"),
            (&["1 2 3", "A=hunter3", "B=hunter3 up"], "1 2 3 …"),
            (&["xxxx", "A=hunter3", "", ""], "xxxx …"),
            (&["", "", "A=hunter3"], "…"),
            (&["-f", "mk", "CC=k"], "-f mk …"),
            (&["A=b", "node", "--port=3"], "A=b node --port=3"),
            (&["-p", ""], "-p "),
        ] {
            assert_eq!(shown(args).as_deref(), Some(want), "{args:?}");
        }
        assert_eq!(shown(&[]), None);
    }

    #[test]
    fn arguments_are_capped_at_256_chars() {
        let (long, more) = ("é".repeat(200), "x".repeat(200));
        let text = shown(&[&long, &more]).unwrap();
        assert_eq!(text.chars().count(), 256);
        assert!(text.starts_with(&long));
        assert!(!shown(&[&long, "A=hunter3"]).unwrap().contains("hunter3"));
        assert!(
            !shown(&[&long, &more, "A=hunter3"])
                .unwrap()
                .contains("hunter3")
        );
    }
}

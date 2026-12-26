use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::{fs, io};

use serde::Deserialize;

use crate::collector::TranscriptClaim;
use crate::harness::{self, FileStamp};
use crate::snapshot::AccountId;
use crate::units::Pid;

const CLAIM_CAP: u64 = 64 * 1024;

#[derive(Default)]
pub struct ProcessRecords {
    files: HashMap<PathBuf, (FileStamp, Option<TranscriptClaim>)>,
    claims: Vec<TranscriptClaim>,
}

pub struct Refreshed {
    pub changed: bool,
    pub new_session: bool,
}

impl ProcessRecords {
    pub fn claims(&self) -> &[TranscriptClaim] {
        &self.claims
    }

    pub fn claim(&self, session_id: &str) -> bool {
        self.claims
            .iter()
            .any(|claim| claim.session_id == session_id)
    }

    pub fn refresh(&mut self, account: &AccountId) -> Refreshed {
        let mut found = HashMap::new();
        for entry in fs::read_dir(account.dir.join("sessions"))
            .into_iter()
            .flatten()
            .flatten()
        {
            let path = entry.path();
            let Some(pid) = record_pid(&path).filter(|pid| is_running(*pid)) else {
                continue;
            };
            let known = self.files.remove(&path);
            let last = known.as_ref().map(|(stamp, _)| *stamp);
            let record = match harness::read_changed(&path, CLAIM_CAP, last) {
                Ok(None) => known,
                Ok(Some((stamp, bytes))) => {
                    let claim = parse_record(&bytes)
                        .filter(|record| record.pid == pid.0)
                        .map(|record| TranscriptClaim {
                            account: account.clone(),
                            pid,
                            session_id: record.session_id,
                            written_at: stamp.mtime,
                        });
                    match (claim, known) {
                        (None, Some((_, Some(old)))) => Some((stamp, Some(old))),
                        (claim, _) => Some((stamp, claim)),
                    }
                }
                Err(_) => None,
            };
            if let Some(record) = record {
                found.insert(path, record);
            }
        }
        self.files = found;
        let mut claims: Vec<TranscriptClaim> = self
            .files
            .values()
            .filter_map(|(_, claim)| claim.clone())
            .collect();
        claims.sort_by_key(|claim| claim.pid);
        let ids = |claims: &[TranscriptClaim]| -> HashSet<String> {
            claims
                .iter()
                .map(|claim| claim.session_id.clone())
                .collect()
        };
        let refreshed = Refreshed {
            changed: claims != self.claims,
            new_session: !ids(&claims).is_subset(&ids(&self.claims)),
        };
        self.claims = claims;
        refreshed
    }
}

#[derive(Deserialize)]
struct ProcessRecord {
    pid: u32,
    #[serde(rename = "sessionId")]
    session_id: String,
}

fn parse_record(bytes: &[u8]) -> Option<ProcessRecord> {
    serde_json::from_slice(bytes).ok()
}

fn record_pid(path: &Path) -> Option<Pid> {
    let name = path.file_name()?.to_str()?;
    name.strip_suffix(".json")?.parse().ok().map(Pid)
}

fn is_running(pid: Pid) -> bool {
    let Ok(pid) = libc::pid_t::try_from(pid.0) else {
        return false;
    };
    pid > 0
        && (unsafe { libc::kill(pid, 0) } == 0
            || io::Error::last_os_error().raw_os_error() == Some(libc::EPERM))
}

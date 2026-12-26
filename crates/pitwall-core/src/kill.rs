use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::client::Killed;
use crate::protocol::{ProtoError, own_uid};
use crate::snapshot::{ProcKey, SessionState, Snapshot};
use crate::units::Pid;

pub const GRACE: Duration = Duration::from_secs(3);

pub struct Signaled {
    pub killed: Killed,
    pub sigkill: JoinHandle<()>,
}

pub fn kill(
    snapshot: &Snapshot,
    targets: &[ProcKey],
    tree: bool,
    allow_agent: bool,
    spare: &[Pid],
) -> Result<Signaled, ProtoError> {
    let uid = own_uid();
    let mut chosen = Vec::new();
    let mut stale = Vec::new();
    for &target in targets {
        if !may_signal(target.pid) {
            return Err(ProtoError::NotPermitted);
        }
        match live(target.pid) {
            Some(found) if found.start == target.start => {
                if found.uid != uid {
                    return Err(ProtoError::NotPermitted);
                }
            }
            _ => {
                stale.push(target);
                continue;
            }
        }
        push_new(&mut chosen, target);
        if tree {
            for key in descendants(snapshot, target, spare) {
                push_new(&mut chosen, key);
            }
        }
    }

    if !allow_agent && chosen.iter().any(|key| is_live_agent(snapshot, *key)) {
        return Err(ProtoError::AgentGuard);
    }

    let signaled: Vec<ProcKey> = chosen
        .into_iter()
        .filter(|key| signal(*key, libc::SIGTERM))
        .collect();
    let survivors = signaled.clone();
    let sigkill = thread::spawn(move || {
        let deadline = Instant::now() + GRACE;
        while Instant::now() < deadline
            && survivors
                .iter()
                .any(|&key| process_key(key.pid) == Some(key))
        {
            thread::sleep(Duration::from_millis(50));
        }
        for key in survivors {
            signal(key, libc::SIGKILL);
        }
    });
    Ok(Signaled {
        killed: Killed { signaled, stale },
        sigkill,
    })
}

pub fn process_key(pid: Pid) -> Option<ProcKey> {
    live(pid).map(|found| ProcKey {
        pid,
        start: found.start,
    })
}

fn push_new(keys: &mut Vec<ProcKey>, key: ProcKey) {
    if !keys.contains(&key) {
        keys.push(key);
    }
}

fn is_live_agent(snapshot: &Snapshot, key: ProcKey) -> bool {
    snapshot
        .sessions
        .iter()
        .any(|session| session.agent == key && matches!(session.state, SessionState::Live { .. }))
}

fn descendants(snapshot: &Snapshot, root: ProcKey, spare: &[Pid]) -> Vec<ProcKey> {
    let rows = &snapshot.processes.rows;
    let mut found = Vec::new();
    let mut queue = vec![root];
    while let Some(parent) = queue.pop() {
        for row in rows {
            if row.ppid == parent.pid
                && row.key != parent
                && row.key.start >= parent.start
                && may_signal(row.key.pid)
                && !spare.contains(&row.key.pid)
                && !found.contains(&row.key)
            {
                found.push(row.key);
                queue.push(row.key);
            }
        }
    }
    found
}

fn may_signal(pid: Pid) -> bool {
    pid.0 > 1 && pid.0 != std::process::id()
}

fn signal(key: ProcKey, signal: libc::c_int) -> bool {
    if !may_signal(key.pid) {
        return false;
    }
    match live(key.pid) {
        Some(found) if found.start == key.start && found.uid == own_uid() => {
            let Ok(pid) = libc::pid_t::try_from(key.pid.0) else {
                return false;
            };
            unsafe { libc::kill(pid, signal) == 0 }
        }
        _ => false,
    }
}

struct Live {
    start: u64,
    uid: u32,
}

#[cfg(target_os = "macos")]
fn live(pid: Pid) -> Option<Live> {
    let pid = libc::c_int::try_from(pid.0).ok()?;
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = libc::c_int::try_from(std::mem::size_of::<libc::proc_bsdinfo>()).ok()?;
    let written =
        unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, (&raw mut info).cast(), size) };
    (written == size && info.pbi_status != libc::SZOMB).then(|| Live {
        start: info.pbi_start_tvsec * 1_000_000 + info.pbi_start_tvusec,
        uid: info.pbi_uid,
    })
}

#[cfg(target_os = "linux")]
fn live(pid: Pid) -> Option<Live> {
    use std::os::unix::fs::MetadataExt;

    let dir = format!("/proc/{}", pid.0);
    let stat = std::fs::read_to_string(format!("{dir}/stat")).ok()?;
    let mut fields = stat[stat.rfind(')')? + 1..].split_whitespace();
    if fields.next()? == "Z" {
        return None;
    }
    let start = fields.nth(18)?.parse().ok()?;
    let uid = std::fs::metadata(&dir).ok()?.uid();
    Some(Live { start, uid })
}

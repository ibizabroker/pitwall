use std::collections::{HashMap, HashSet};
use std::fs::{self, OpenOptions};
use std::io::Read;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use crate::collector::{AgentProc, Listener, ProcessSample};
use crate::snapshot::{
    AccountId, Activity, Harness, Port, ProcKey, Process, Repo, Session, SessionState,
};
use crate::units::{Pid, UnixMillis};

pub fn build_sessions(
    procs: &ProcessSample,
    listeners: &[Listener],
    prev: &[Session],
    wall: UnixMillis,
) -> Vec<Session> {
    if procs.rows.is_empty() {
        return prev.to_vec();
    }
    let tree = Tree::new(&procs.rows);
    let mut seen = HashSet::new();
    let agents: Vec<&AgentProc> = procs
        .agents
        .iter()
        .filter(|agent| tree.contains(agent.key) && seen.insert(agent.key))
        .collect();
    let agent_keys: HashSet<ProcKey> = agents.iter().map(|agent| agent.key).collect();
    let prev_by_agent: HashMap<ProcKey, &Session> = prev
        .iter()
        .map(|session| (session.agent, session))
        .collect();

    let walks: Vec<Vec<ProcKey>> = agents
        .iter()
        .map(|agent| match agent.harness {
            Harness::OpenCode => Vec::new(),
            _ => tree.walk(&[agent.key], &agent_keys),
        })
        .collect();
    let mut claimed: HashSet<ProcKey> = walks.iter().flatten().copied().collect();

    let mut sessions = Vec::new();
    for (agent, mut descendants) in agents.iter().zip(walks) {
        let before = prev_by_agent.get(&agent.key);
        if let Some(before) = before {
            descendants.extend(tree.claim_survivors(
                &before.descendants,
                &agent_keys,
                &mut claimed,
            ));
        }
        sessions.push(live_session(agent, descendants));
    }
    for before in prev.iter().filter(|before| !tree.contains(before.agent)) {
        let orphans = tree.claim_survivors(&before.descendants, &agent_keys, &mut claimed);
        if orphans.is_empty() {
            continue;
        }
        sessions.push(ended_session(before, orphans, wall));
    }
    for session in &mut sessions {
        session.ports = ports_of(session, listeners);
    }
    sessions.sort_by_key(|session| session.agent);
    sessions
}

fn live_session(agent: &AgentProc, mut descendants: Vec<ProcKey>) -> Session {
    descendants.sort();
    let account = agent.config_dir.as_ref().map(|dir| AccountId {
        harness: agent.harness,
        dir: dir.clone(),
    });
    Session {
        agent: agent.key,
        harness: agent.harness,
        account,
        cwd: agent.cwd.clone(),
        repo: find_repo(&agent.cwd),
        transcript: None,
        reading_transcript: false,
        state: SessionState::Live {
            activity: Activity::Unknown,
        },
        descendants,
        ports: Vec::new(),
        terminal: agent.terminal.clone(),
    }
}

fn ended_session(before: &Session, mut orphans: Vec<ProcKey>, wall: UnixMillis) -> Session {
    orphans.sort();
    let ended_at = match before.state {
        SessionState::Ended { ended_at } => ended_at,
        _ => wall,
    };
    Session {
        state: SessionState::Ended { ended_at },
        descendants: orphans,
        ..before.clone()
    }
}

fn ports_of(session: &Session, listeners: &[Listener]) -> Vec<Port> {
    let owners: HashSet<ProcKey> = session
        .descendants
        .iter()
        .copied()
        .chain([session.agent])
        .collect();
    let mut ports: Vec<Port> = listeners
        .iter()
        .filter(|listener| owners.contains(&listener.owner))
        .map(|listener| Port::new(listener.port, listener.addr, listener.owner))
        .collect();
    ports.sort_by_key(|port| (port.port, port.addr, port.owner));
    ports.dedup();
    ports
}

fn find_repo(cwd: &Path) -> Option<Repo> {
    if !cwd.is_absolute() {
        return None;
    }
    let root = cwd.ancestors().find(|dir| {
        fs::metadata(dir.join(".git")).is_ok_and(|meta| meta.is_dir() || meta.is_file())
    })?;
    let dot_git = root.join(".git");
    let git_dir = if dot_git.is_dir() {
        Some(dot_git)
    } else {
        read_small(&dot_git)
            .and_then(|text| Some(root.join(text.trim().strip_prefix("gitdir:")?.trim())))
    };
    let branch = git_dir
        .and_then(|dir| read_small(&dir.join("HEAD")))
        .and_then(|head| Some(head.trim().strip_prefix("ref: refs/heads/")?.to_owned()));
    Some(Repo {
        root: root.to_path_buf(),
        branch,
    })
}

fn read_small(path: &Path) -> Option<String> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)
        .ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut text = String::new();
    file.take(4096).read_to_string(&mut text).ok()?;
    Some(text)
}

struct Tree<'a> {
    rows: HashMap<ProcKey, &'a Process>,
    children: HashMap<Pid, Vec<&'a Process>>,
}

impl<'a> Tree<'a> {
    fn new(rows: &'a [Process]) -> Self {
        let mut children: HashMap<Pid, Vec<&Process>> = HashMap::new();
        for row in rows {
            children.entry(row.ppid).or_default().push(row);
        }
        Self {
            rows: rows.iter().map(|row| (row.key, row)).collect(),
            children,
        }
    }

    fn contains(&self, key: ProcKey) -> bool {
        self.rows.contains_key(&key)
    }

    fn walk(&self, roots: &[ProcKey], agent_keys: &HashSet<ProcKey>) -> Vec<ProcKey> {
        let mut found = Vec::new();
        let mut visited: HashSet<ProcKey> = roots.iter().copied().collect();
        let mut queue: Vec<ProcKey> = roots.to_vec();
        while let Some(parent) = queue.pop() {
            for child in self.children_of(parent) {
                if agent_keys.contains(&child.key) || !visited.insert(child.key) {
                    continue;
                }
                found.push(child.key);
                queue.push(child.key);
            }
        }
        found
    }

    fn claim_survivors(
        &self,
        keys: &[ProcKey],
        agent_keys: &HashSet<ProcKey>,
        claimed: &mut HashSet<ProcKey>,
    ) -> Vec<ProcKey> {
        let alive: Vec<ProcKey> = keys
            .iter()
            .copied()
            .filter(|key| {
                self.contains(*key) && !agent_keys.contains(key) && !claimed.contains(key)
            })
            .collect();
        let mut found = self.walk(&alive, agent_keys);
        found.extend(alive);
        found.retain(|key| claimed.insert(*key));
        found
    }

    fn children_of(&self, parent: ProcKey) -> impl Iterator<Item = &'a Process> + '_ {
        self.children
            .get(&parent.pid)
            .into_iter()
            .flatten()
            .copied()
            .filter(move |child| child.key != parent && child.key.start >= parent.start)
    }
}

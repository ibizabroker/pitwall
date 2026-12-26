use std::collections::{HashMap, HashSet};
use std::fs::{self, OpenOptions};
use std::io::Read;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use crate::collector::{
    AgentProc, Listener, ModelUse, ProcessSample, Tail, TranscriptClaim, TranscriptState,
};
use crate::prices::{Prices, Prompt};
use crate::snapshot::{
    AccountId, Activity, Cost, CostBasis, Harness, Port, ProcKey, Process, Repo, Session,
    SessionState, Today, TokenTotals, Transcript, WaitReason,
};
use crate::units::{Pid, UnixMillis, Usd};

const START_SLACK_MS: u64 = 2_000;
const IDLE_CORES: f32 = 0.2;
const PERMISSION_GRACE_MS: u64 = 3_000;

pub fn build_sessions(
    procs: &ProcessSample,
    listeners: &[Listener],
    transcripts: &[TranscriptState],
    claims: &[TranscriptClaim],
    prev: &[Session],
    prices: &Prices,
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

    let matches = match_transcripts(&agents, &tree, transcripts, claims);

    let mut sessions = Vec::new();
    for ((agent, mut descendants), matched) in agents.iter().zip(walks).zip(matches) {
        let before = prev_by_agent.get(&agent.key);
        if let Some(before) = before {
            descendants.extend(tree.claim_survivors(
                &before.descendants,
                &agent_keys,
                &mut claimed,
            ));
        }
        let was = before.and_then(|before| match &before.state {
            SessionState::Live { activity } => Some(activity),
            _ => None,
        });
        let idle = tree.cpu(&descendants) + tree.cpu(&[agent.key]) < IDLE_CORES;
        let tail = matched.map(|state| current_tail(state, earliest(&tree, agent)));
        let activity = guess_activity(tail, idle, was, wall);
        sessions.push(live_session(agent, descendants, matched, activity, prices));
    }
    for before in prev.iter().filter(|before| !tree.contains(before.agent)) {
        let orphans = tree.claim_survivors(&before.descendants, &agent_keys, &mut claimed);
        if orphans.is_empty() {
            continue;
        }
        let mut session = ended_session(before, orphans, wall);
        let latest = session
            .transcript
            .as_ref()
            .and_then(|known| transcripts.iter().find(|state| state.path == known.path));
        match (latest, &mut session.transcript) {
            (Some(state), _) => {
                session.transcript = Some(transcript(state, prices));
                session.reading_transcript = state.reading;
            }
            (None, Some(known)) => known.today = None,
            (None, None) => {}
        }
        sessions.push(session);
    }
    for session in &mut sessions {
        session.ports = ports_of(session, listeners);
    }
    sessions.sort_by_key(|session| session.agent);
    sessions
}

fn live_session(
    agent: &AgentProc,
    mut descendants: Vec<ProcKey>,
    matched: Option<&TranscriptState>,
    activity: Activity,
    prices: &Prices,
) -> Session {
    descendants.sort();
    let account = match &agent.config_dir {
        Some(dir) => Some(AccountId {
            harness: agent.harness,
            dir: dir.clone(),
        }),
        None => matched.map(|state| state.account.clone()),
    };
    Session {
        agent: agent.key,
        harness: agent.harness,
        account,
        cwd: agent.cwd.clone(),
        repo: find_repo(&agent.cwd),
        transcript: matched.map(|state| transcript(state, prices)),
        reading_transcript: matched.is_some_and(|state| state.reading),
        state: SessionState::Live { activity },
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

fn earliest(tree: &Tree, agent: &AgentProc) -> u64 {
    tree.started_at(agent.key).saturating_sub(START_SLACK_MS)
}

fn current_tail(state: &TranscriptState, earliest: u64) -> (Tail, UnixMillis) {
    let at = state.tail_at.unwrap_or(state.last_write);
    let tail = match state.tail {
        Tail::InProgress | Tail::ToolCallPending if at.0 < earliest => Tail::TurnEnded,
        tail => tail,
    };
    (tail, at)
}

fn guess_activity(
    tail: Option<(Tail, UnixMillis)>,
    idle: bool,
    before: Option<&Activity>,
    wall: UnixMillis,
) -> Activity {
    let waiting = match tail {
        None | Some((Tail::Unknown, _)) => return Activity::Unknown,
        Some((Tail::TurnEnded, at)) if idle => Some((WaitReason::TurnDone, at)),
        Some((Tail::ToolCallPending, at)) if idle && wall.0 >= at.0 + PERMISSION_GRACE_MS => {
            Some((WaitReason::Permission, at))
        }
        Some(_) => None,
    };
    match (waiting, before) {
        (Some((reason, _)), Some(Activity::Waiting { since, reason: was })) if *was == reason => {
            Activity::Waiting {
                since: *since,
                reason,
            }
        }
        (Some((reason, at)), _) => Activity::Waiting {
            since: at.min(wall),
            reason,
        },
        (None, Some(Activity::Working { since })) => Activity::Working { since: *since },
        (None, _) => Activity::Working { since: wall },
    }
}

fn match_transcripts<'t>(
    agents: &[&AgentProc],
    tree: &Tree,
    transcripts: &'t [TranscriptState],
    claims: &[TranscriptClaim],
) -> Vec<Option<&'t TranscriptState>> {
    let earliest = |agent: &AgentProc| earliest(tree, agent);
    let claimed: Vec<Option<&TranscriptClaim>> = agents
        .iter()
        .map(|agent| claim_of(agent, earliest(agent), claims))
        .collect();
    let is_claimed = |state: &TranscriptState| claimed.iter().flatten().any(|c| names(c, state));
    let matches: Vec<Option<&TranscriptState>> = agents
        .iter()
        .zip(&claimed)
        .map(|(agent, claim)| {
            if let Some(claim) = claim {
                return transcripts
                    .iter()
                    .filter(|state| names(claim, state))
                    .max_by_key(|state| state.last_write);
            }
            let rivals: Vec<(ProcKey, u64)> = agents
                .iter()
                .filter(|other| same_slot(agent, other))
                .map(|other| (other.key, earliest(other)))
                .collect();
            let mine: Vec<&TranscriptState> = transcripts
                .iter()
                .filter(|state| {
                    !is_claimed(state)
                        && could_belong(state, agent, earliest(agent))
                        && (rivals.len() == 1
                            || first_record_owner(state, &rivals) == Some(agent.key))
                })
                .collect();
            match mine.as_slice() {
                [only] => Some(*only),
                [_, _, ..] if rivals.len() == 1 => newest(&mine),
                _ => None,
            }
        })
        .collect();
    matches
        .iter()
        .map(|matched| {
            matched.filter(|state| {
                let same = |other: &&&TranscriptState| {
                    other.path == state.path && other.session_id == state.session_id
                };
                matches.iter().flatten().filter(same).count() == 1
            })
        })
        .collect()
}

fn claim_of<'c>(
    agent: &AgentProc,
    earliest: u64,
    claims: &'c [TranscriptClaim],
) -> Option<&'c TranscriptClaim> {
    claims
        .iter()
        .filter(|claim| {
            claim.pid == agent.key.pid
                && claim.account.harness == agent.harness
                && agent
                    .config_dir
                    .as_ref()
                    .is_none_or(|dir| claim.account.dir == *dir)
                && claim.written_at.0 >= earliest
        })
        .max_by_key(|claim| claim.written_at)
}

fn names(claim: &TranscriptClaim, state: &TranscriptState) -> bool {
    claim.session_id == state.session_id && claim.account == state.account
}

fn same_slot(agent: &AgentProc, other: &AgentProc) -> bool {
    other.harness == agent.harness && other.cwd == agent.cwd && other.config_dir == agent.config_dir
}

fn could_belong(state: &TranscriptState, agent: &AgentProc, earliest: u64) -> bool {
    state.account.harness == agent.harness
        && state.cwd.as_deref() == Some(agent.cwd.as_path())
        && agent
            .config_dir
            .as_ref()
            .is_none_or(|dir| state.account.dir == *dir)
        && state.last_write.0 >= earliest
}

fn first_record_owner(state: &TranscriptState, rivals: &[(ProcKey, u64)]) -> Option<ProcKey> {
    let first = state.first_record_at?.0;
    let mut eligible: Vec<(ProcKey, u64)> = rivals
        .iter()
        .copied()
        .filter(|(_, earliest)| *earliest <= first)
        .collect();
    eligible.sort_by_key(|(_, earliest)| *earliest);
    match eligible.as_slice() {
        [.., (_, before), (_, last)] if before == last => None,
        [.., (key, _)] => Some(*key),
        [] => None,
    }
}

fn newest<'t>(states: &[&'t TranscriptState]) -> Option<&'t TranscriptState> {
    let mut sorted = states.to_vec();
    sorted.sort_by_key(|state| std::cmp::Reverse(state.last_write));
    match sorted.as_slice() {
        [first, second, ..] if first.last_write == second.last_write => None,
        [first, ..] => Some(*first),
        [] => None,
    }
}

fn transcript(state: &TranscriptState, prices: &Prices) -> Transcript {
    let model = state.model.as_deref();
    let mut whole = priced(
        state.reported_cost,
        model,
        state.tokens,
        &state.tokens_by_model,
        prices,
    );
    let own = state.own_cost.as_ref();
    let price = |split: &[ModelUse]| priced(None, None, TokenTotals::default(), split, prices);
    let after = own.map(|own| price(&own.since)).unwrap_or_default();
    if let Some(own) = own {
        let usd = own.usd.0.saturating_add(after.micros());
        if usd > whole.micros() {
            whole = Priced::own(usd, after.unpriced.clone());
        }
    }
    let ceiling = whole.micros();
    Transcript {
        session_id: state.session_id.clone(),
        path: state.path.clone(),
        last_write: state.last_write,
        tokens: state.tokens,
        model: state.model.clone(),
        cost: whole.cost,
        unpriced: whole.unpriced,
        today: state.today.as_ref().map(|day| {
            let mut part = priced(
                day.reported_cost,
                model,
                day.tokens,
                &day.tokens_by_model,
                prices,
            );
            if let Some(own) = own.and_then(|own| own.today.as_ref()) {
                let grown = own.grown.0.saturating_add(after.micros());
                let hidden = grown.saturating_sub(price(&own.shown).micros());
                let usd = part.micros().saturating_add(hidden).min(ceiling);
                if usd > part.micros() {
                    part = Priced::own(usd, part.unpriced);
                }
            }
            Today {
                since: day.since,
                tokens: day.tokens,
                cost: part.cost,
                unpriced: part.unpriced,
            }
        }),
    }
}

#[derive(Default)]
struct Priced {
    cost: Option<Cost>,
    unpriced: Vec<String>,
}

impl Priced {
    fn micros(&self) -> u64 {
        self.cost.as_ref().map_or(0, |cost| cost.usd.0)
    }

    fn own(usd: u64, unpriced: Vec<String>) -> Self {
        let cost = Some(Cost {
            usd: Usd(usd),
            basis: CostBasis::ReportedThenPriced,
        });
        Self { cost, unpriced }
    }
}

fn priced(
    reported: Option<Usd>,
    model: Option<&str>,
    tokens: TokenTotals,
    by_model: &[ModelUse],
    prices: &Prices,
) -> Priced {
    if let Some(usd) = reported {
        return Priced {
            cost: Some(Cost {
                usd,
                basis: CostBasis::Reported,
            }),
            ..Priced::default()
        };
    }
    let whole = model.map(|model| ModelUse {
        model: model.to_owned(),
        prompt: Prompt::Short,
        tokens,
    });
    let split = by_model
        .iter()
        .chain(whole.as_ref().filter(|_| by_model.is_empty()));
    let mut found = Priced::default();
    if model.is_some() && by_model.is_empty() && tokens == TokenTotals::default() {
        found.cost = Some(Cost {
            usd: Usd(0),
            basis: CostBasis::PriceTable,
        });
        return found;
    }
    for used in split {
        match prices.cost(&used.model, used.prompt, &used.tokens) {
            Some(Usd(usd)) => {
                let cost = found.cost.get_or_insert(Cost {
                    usd: Usd(0),
                    basis: CostBasis::PriceTable,
                });
                cost.usd = Usd(cost.usd.0.saturating_add(usd));
            }
            None if used.tokens == TokenTotals::default() => {}
            None if found.unpriced.contains(&used.model) => {}
            None => found.unpriced.push(used.model.clone()),
        }
    }
    found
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

    fn cpu(&self, keys: &[ProcKey]) -> f32 {
        keys.iter()
            .filter_map(|key| self.rows.get(key))
            .map(|row| row.cpu.0)
            .sum()
    }

    fn started_at(&self, key: ProcKey) -> u64 {
        self.rows.get(&key).map_or(0, |row| row.started_at.0)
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

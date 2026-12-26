use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use crate::alerts;
use crate::collector::{
    AccountInfo, Listener, Partial, ProcessSample, TranscriptClaim, TranscriptState,
};
use crate::history::{self, Past};
use crate::join;
use crate::limits::{self, ReadingHistory};
use crate::prices::Prices;
use crate::settings::DaemonSettings;
use crate::snapshot::{
    Account, AccountId, Event, Harness, Host, LiveCheckState, ProcKey, ProcScope, ProcessTable,
    SCHEMA, SelfCost, Session, Snapshot, System, Threshold, UsageWindow,
};
use crate::units::UnixMillis;

const USAGE_REFRESH_MS: u64 = 10_000;

pub struct Assembler {
    host: Arc<Host>,
    thresholds: Vec<Threshold>,
    config_hash: u64,
    prices: Prices,
    seq: u64,
    system: System,
    procs: Option<Arc<ProcessSample>>,
    listeners: Vec<Listener>,
    transcripts: BTreeMap<Harness, Vec<TranscriptState>>,
    transcript_rows: Vec<TranscriptState>,
    claims: Vec<TranscriptClaim>,
    infos: BTreeMap<Harness, Vec<AccountInfo>>,
    info_rows: Vec<AccountInfo>,
    history: ReadingHistory,
    checks: Vec<(AccountId, LiveCheckState)>,
    agent_dirs: Vec<(Harness, PathBuf)>,
    sessions_dirty: bool,
    usage_dirty: bool,
    usage_built_at: Option<UnixMillis>,
    sessions: Arc<Vec<Session>>,
    usage: Arc<Vec<Account>>,
    events: Arc<Vec<Event>>,
    event_seq: u64,
    last: Option<Arc<Snapshot>>,
    from_past: Vec<(AccountId, UsageWindow)>,
}

impl Assembler {
    pub fn new(host: Host, settings: &DaemonSettings) -> Self {
        Self {
            host: Arc::new(host),
            thresholds: settings.thresholds.clone(),
            config_hash: settings.config_hash(),
            prices: Prices::bundled(),
            seq: 0,
            system: System::default(),
            procs: None,
            listeners: Vec::new(),
            transcripts: BTreeMap::new(),
            transcript_rows: Vec::new(),
            claims: Vec::new(),
            infos: BTreeMap::new(),
            info_rows: Vec::new(),
            history: ReadingHistory::default(),
            checks: Vec::new(),
            agent_dirs: Vec::new(),
            sessions_dirty: false,
            usage_dirty: false,
            usage_built_at: None,
            sessions: Arc::default(),
            usage: Arc::default(),
            events: Arc::default(),
            event_seq: 0,
            last: None,
            from_past: Vec::new(),
        }
    }

    pub fn configure(&mut self, settings: &DaemonSettings) {
        self.thresholds.clone_from(&settings.thresholds);
        self.config_hash = settings.config_hash();
    }

    pub fn restore(&mut self, past: Past) {
        self.event_seq = past.events.last().map_or(0, |event| event.seq);
        self.events = Arc::new(past.events);
        self.from_past = past.readings.as_last_read();
        self.history = past.readings;
    }

    pub fn events(&self) -> &[Event] {
        &self.events
    }

    pub fn readings(&self) -> &ReadingHistory {
        &self.history
    }

    pub fn apply(&mut self, partial: Partial) {
        let system = &mut self.system;
        match partial {
            Partial::Cpu(cpu) => system.cpu = Some(cpu),
            Partial::Memory(memory) => system.memory = Some(memory),
            Partial::Gpus { vendor, gpus } => {
                system.gpus.retain(|gpu| gpu.vendor != vendor);
                system.gpus.extend(gpus);
            }
            Partial::Power(power) => system.power = Some(power),
            Partial::Thermal(thermal) => system.thermal = Some(thermal),
            Partial::Fans(fans) => system.fans = Some(fans),
            Partial::Battery(battery) => system.battery = battery,
            Partial::Network(network) => system.network = Some(network),
            Partial::Processes(mut sample) => {
                sample.rows.sort_by_key(|row| row.key);
                let mut dirs: Vec<(Harness, PathBuf)> = sample
                    .agents
                    .iter()
                    .filter_map(|agent| Some((agent.harness, agent.config_dir.clone()?)))
                    .collect();
                dirs.sort();
                dirs.dedup();
                self.agent_dirs = dirs;
                self.procs = Some(Arc::new(sample));
                self.sessions_dirty = true;
            }
            Partial::Listeners(listeners) => {
                if listeners != self.listeners {
                    self.listeners = listeners;
                    self.sessions_dirty = true;
                }
            }
            Partial::Transcripts { harness, rows } => {
                if self.transcripts.get(&harness) != Some(&rows) {
                    self.transcripts.insert(harness, rows);
                    self.transcript_rows = self.transcripts.values().flatten().cloned().collect();
                    self.sessions_dirty = true;
                }
            }
            Partial::TranscriptClaims(claims) => {
                if claims != self.claims {
                    self.claims = claims;
                    self.sessions_dirty = true;
                }
            }
            Partial::Accounts { harness, rows } => {
                if self.infos.get(&harness) != Some(&rows) {
                    self.infos.insert(harness, rows);
                    self.info_rows = self.infos.values().flatten().cloned().collect();
                    self.usage_dirty = true;
                }
            }
            Partial::Readings(updates) => {
                for update in updates {
                    self.history.push(update);
                    self.usage_dirty = true;
                }
            }
            Partial::LiveCheck { account, state } => {
                match self.checks.iter_mut().find(|(id, _)| *id == account) {
                    Some((_, current)) if *current == state => return,
                    Some((_, current)) => *current = state,
                    None => self.checks.push((account, state)),
                }
                self.usage_dirty = true;
            }
        }
    }

    pub fn agent_dirs(&self) -> &[(Harness, PathBuf)] {
        &self.agent_dirs
    }

    pub fn publish(&mut self, wall: UnixMillis, scope: ProcScope, cost: SelfCost) -> Arc<Snapshot> {
        self.publish_scopes(wall, cost).get(scope)
    }

    pub fn publish_scopes(&mut self, wall: UnixMillis, cost: SelfCost) -> Published {
        self.seq += 1;
        self.run_joins(wall);
        let mut next = self.snapshot(wall, cost);
        if let Some(prev) = self.previous(&next) {
            let kinds = alerts::detect(&prev, &next, &self.thresholds);
            if !kinds.is_empty() {
                let events = Arc::make_mut(&mut self.events);
                for kind in kinds {
                    self.event_seq = wall.0.max(self.event_seq + 1);
                    events.push(Event {
                        seq: self.event_seq,
                        at: alerts::occurred_at(&kind, &prev, &next, wall),
                        kind,
                    });
                }
            }
        }
        if history::has_expired(&self.events, wall) {
            history::expire_events(Arc::make_mut(&mut self.events), wall);
        }
        next.events = Arc::clone(&self.events);

        let next = Arc::new(next);
        self.last = Some(Arc::clone(&next));
        self.published(next)
    }

    fn previous(&mut self, next: &Snapshot) -> Option<Arc<Snapshot>> {
        let seen_now = |(id, past): &mut (AccountId, UsageWindow)| {
            next.usage.iter().any(|account| {
                account.id == *id
                    && account
                        .windows
                        .iter()
                        .any(|window| window.kind == past.kind)
            })
        };
        let returned: Vec<(AccountId, UsageWindow)> =
            self.from_past.extract_if(.., seen_now).collect();
        if returned.is_empty() {
            return self.last.clone();
        }
        let mut prev = match &self.last {
            Some(last) => (**last).clone(),
            None => Snapshot {
                usage: Arc::default(),
                ..next.clone()
            },
        };
        let mut usage: Vec<Account> = next.usage.to_vec();
        for account in &mut usage {
            let before = prev.usage.iter().find(|before| before.id == account.id);
            account.windows = before.map_or_else(Vec::new, |before| before.windows.clone());
            let past = returned.iter().filter(|(id, _)| *id == account.id);
            account
                .windows
                .extend(past.map(|(_, window)| window.clone()));
        }
        prev.usage = Arc::new(usage);
        Some(Arc::new(prev))
    }

    pub fn unpublished(&self, wall: UnixMillis, cost: SelfCost) -> Published {
        self.published(Arc::new(self.snapshot(wall, cost)))
    }

    fn published(&self, base: Arc<Snapshot>) -> Published {
        Published {
            base,
            procs: self.procs.clone(),
        }
    }

    fn snapshot(&self, wall: UnixMillis, mut cost: SelfCost) -> Snapshot {
        cost.config_hash = self.config_hash;
        Snapshot {
            schema: SCHEMA,
            seq: self.seq,
            taken_at: wall,
            host: Arc::clone(&self.host),
            system: self.system.clone(),
            processes: sessions_only(self.procs.as_deref(), &self.sessions),
            sessions: Arc::clone(&self.sessions),
            usage: Arc::clone(&self.usage),
            events: Arc::clone(&self.events),
            pitwall: cost,
        }
    }

    fn run_joins(&mut self, wall: UnixMillis) {
        if self.sessions_dirty {
            self.sessions_dirty = false;
            let empty = ProcessSample {
                at: wall,
                rows: Vec::new(),
                agents: Vec::new(),
            };
            let sessions = join::build_sessions(
                self.procs.as_deref().unwrap_or(&empty),
                &self.listeners,
                &self.transcript_rows,
                &self.claims,
                &self.sessions,
                &self.prices,
                wall,
            );
            if sessions != *self.sessions {
                self.sessions = Arc::new(sessions);
            }
        }

        let stale = self
            .usage_built_at
            .is_none_or(|at| wall.0.saturating_sub(at.0) >= USAGE_REFRESH_MS);
        if self.usage_dirty || stale {
            self.usage_dirty = false;
            self.usage_built_at = Some(wall);
            let usage = limits::build_accounts(&self.info_rows, &self.history, &self.checks, wall);
            if usage != *self.usage {
                self.usage = Arc::new(usage);
            }
        }
    }
}

fn sessions_only(procs: Option<&ProcessSample>, sessions: &[Session]) -> ProcessTable {
    let mut keep: Vec<ProcKey> = sessions
        .iter()
        .flat_map(|session| std::iter::once(&session.agent).chain(&session.descendants))
        .copied()
        .collect();
    keep.sort_unstable();
    keep.dedup();
    ProcessTable {
        at: procs.map(|procs| procs.at),
        scope: ProcScope::SessionsOnly,
        rows: procs
            .iter()
            .flat_map(|procs| &procs.rows)
            .filter(|row| keep.binary_search(&row.key).is_ok())
            .cloned()
            .collect(),
    }
}

pub struct Published {
    base: Arc<Snapshot>,
    procs: Option<Arc<ProcessSample>>,
}

impl Published {
    pub fn seq(&self) -> u64 {
        self.base.seq
    }

    pub fn get(&self, scope: ProcScope) -> Arc<Snapshot> {
        match scope {
            ProcScope::SessionsOnly => Arc::clone(&self.base),
            ProcScope::All => {
                let mut all = (*self.base).clone();
                all.processes = ProcessTable {
                    at: self.procs.as_ref().map(|procs| procs.at),
                    scope: ProcScope::All,
                    rows: self
                        .procs
                        .as_ref()
                        .map(|procs| procs.rows.clone())
                        .unwrap_or_default(),
                };
                Arc::new(all)
            }
        }
    }
}

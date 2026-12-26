use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use pitwall_core::Snapshot;
use pitwall_core::client::{Client, ClientError, Killed};
use pitwall_core::names::{self, ProcessKind};
use pitwall_core::protocol::ProtoError;
use pitwall_core::settings::DaemonConfig;
use pitwall_core::snapshot::{ProcKey, Process, Session, SessionState};
use pitwall_core::units::Bytes;

use super::screens::{Overlay, View, machine, words};
use super::stopping::Stage;

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Nothing,
    Go(View),
    Open(Overlay),
    Back,
    Quit,
    Machine(machine::Msg),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub key: ProcKey,
    pub name: String,
    pub detail: Option<String>,
    pub kind: ProcessKind,
    pub mem: Bytes,
    ends: Vec<ProcKey>,
}

impl Target {
    pub fn is_live_agent(&self) -> bool {
        self.ends.contains(&self.key)
    }

    pub fn ends_an_agent(&self) -> bool {
        !self.ends.is_empty()
    }

    fn part(&self) -> Option<&str> {
        let app = matches!(
            self.kind,
            ProcessKind::App | ProcessKind::Browser | ProcessKind::Editor
        );
        self.detail.as_deref().filter(|_| app)
    }

    pub fn full(&self) -> String {
        match self.part() {
            Some(part) => format!("this {} {part}", self.name),
            None => self.name.clone(),
        }
    }

    pub fn short(&self) -> String {
        match self.part() {
            Some(part) => format!("this {part}"),
            None => self.name.clone(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StopPlan {
    targets: Vec<Target>,
    subject: Option<Box<Target>>,
    not_yours: usize,
}

impl StopPlan {
    pub fn targets(&self) -> &[Target] {
        &self.targets
    }

    pub fn keys(&self) -> Vec<ProcKey> {
        self.targets.iter().map(|target| target.key).collect()
    }

    pub fn subject(&self) -> Option<&Target> {
        self.subject.as_deref()
    }

    pub fn live_agents(&self) -> usize {
        let ended = self.targets.iter().flat_map(|target| &target.ends);
        ended.collect::<BTreeSet<_>>().len()
    }

    pub fn live_agent(&self) -> bool {
        self.live_agents() > 0
    }

    pub fn not_yours(&self) -> usize {
        self.not_yours
    }

    pub fn frees(&self) -> Bytes {
        Bytes(self.targets.iter().map(|target| target.mem.0).sum())
    }

    pub fn without(&self, skip: &BTreeSet<ProcKey>) -> Option<StopPlan> {
        let mut plan = self.clone();
        plan.targets.retain(|target| !skip.contains(&target.key));
        if plan.targets.len() < self.targets.len() {
            plan.subject = None;
        }
        (!plan.targets.is_empty()).then_some(plan)
    }
}

pub fn nothing_to_stop(me: u32, snapshot: &Snapshot, roots: &[ProcKey]) -> &'static str {
    let rows = roots.iter().filter_map(|key| snapshot.processes.get(*key));
    let (mut found, mut mine) = (false, false);
    for row in rows {
        found = true;
        mine |= row.uid == me;
    }
    match (found, mine) {
        (false, _) => "It has already gone.",
        (true, false) => "That belongs to the system, so pitwall can't stop it.",
        (true, true) => "pitwall won't stop itself. Press q to quit it.",
    }
}

pub fn plan(me: u32, snapshot: &Snapshot, roots: &[ProcKey]) -> Option<StopPlan> {
    let started = |root: &ProcKey| {
        let session = snapshot.sessions.iter().find(|s| s.agent == *root);
        session.map_or(&[][..], |s| &s.descendants[..])
    };
    let found: BTreeSet<ProcKey> = roots
        .iter()
        .flat_map(|root| std::iter::once(root).chain(started(root)))
        .flat_map(|root| subtree(snapshot, *root))
        .filter(|key| !is_viewer_or_daemon(snapshot, *key))
        .collect();
    let mine = |key: &ProcKey| snapshot.processes.get(*key).is_some_and(|p| p.uid == me);
    let (targets, others): (BTreeSet<ProcKey>, BTreeSet<ProcKey>) =
        found.into_iter().partition(mine);
    if targets.is_empty() {
        return None;
    }
    let live = |key: &ProcKey| {
        let agent = |session: &&Session| session.agent == *key;
        snapshot.sessions.iter().find(agent).is_some_and(is_live)
    };
    let mut ends: BTreeMap<ProcKey, Vec<ProcKey>> = BTreeMap::new();
    let by_pid: BTreeMap<_, _> = targets.iter().map(|key| (key.pid, *key)).collect();
    for agent in targets.iter().filter(|key| live(key)) {
        let mut above = Some(*agent);
        for _ in 0..targets.len() {
            let Some(key) = above else { break };
            ends.entry(key).or_default().push(*agent);
            let parent = snapshot.processes.get(key).map(|process| process.ppid);
            above = parent.and_then(|pid| by_pid.get(&pid).copied());
        }
    }
    let target = |process: &Process| {
        let label = names::describe(process);
        Target {
            key: process.key,
            name: label.title().to_owned(),
            detail: label.detail().map(str::to_owned),
            kind: label.kind(),
            mem: process.mem,
            ends: ends.get(&process.key).cloned().unwrap_or_default(),
        }
    };
    let subject = match roots {
        [one] if targets.contains(one) => snapshot.processes.get(*one).map(target).map(Box::new),
        _ => None,
    };
    let rows = targets
        .iter()
        .filter_map(|key| snapshot.processes.get(*key));
    Some(StopPlan {
        targets: rows.map(target).collect(),
        subject,
        not_yours: others.len(),
    })
}

fn is_viewer_or_daemon(snapshot: &Snapshot, key: ProcKey) -> bool {
    key.pid == snapshot.pitwall.pid || key.pid.0 == std::process::id()
}

fn subtree(snapshot: &Snapshot, root: ProcKey) -> Vec<ProcKey> {
    if snapshot.processes.get(root).is_none() {
        return Vec::new();
    }
    let mut found = vec![root];
    let mut next = 0;
    while let Some(parent) = found.get(next).copied() {
        next += 1;
        let children: Vec<ProcKey> = snapshot
            .processes
            .rows
            .iter()
            .filter(|row| row.ppid == parent.pid && row.key.start >= parent.start)
            .map(|row| row.key)
            .filter(|key| !found.contains(key))
            .collect();
        found.extend(children);
    }
    found
}

pub fn is_live(session: &Session) -> bool {
    matches!(session.state, SessionState::Live { .. })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NotStopped {
    Refused(String),
    NoAnswer,
}

pub fn ask_to_stop(
    plan: &StopPlan,
    socket: &Path,
    daemon: &DaemonConfig,
    file: Option<&Path>,
) -> Result<Killed, NotStopped> {
    let refused = |why: &str| NotStopped::Refused(format!("Nothing was stopped: {why}."));
    let asked = Client::connect_at(socket, daemon, file)
        .map_err(|err| refused(&err.to_string()))?
        .kill(plan.keys(), false, plan.live_agent());
    asked.map_err(|err| match err {
        ClientError::Refused(ProtoError::NotPermitted) => {
            refused("part of it is not yours to stop")
        }
        ClientError::Refused(ProtoError::AgentGuard) => {
            refused("an agent runs there now. Ask again to confirm that")
        }
        err @ (ClientError::Refused(_) | ClientError::NoDaemon) => refused(&err.to_string()),
        ClientError::Io(_) | ClientError::BadReply(_) => NotStopped::NoAnswer,
    })
}

pub fn stop_ended(
    plan: &StopPlan,
    asked: Result<Killed, NotStopped>,
    running: &[ProcKey],
) -> (Stage, String) {
    let targets = &plan.targets;
    let left: Vec<&Target> = targets
        .iter()
        .filter(|t| running.contains(&t.key))
        .collect();
    if let Some(still) = still_running(plan, &left) {
        let said = match asked {
            Ok(_) => still,
            Err(NotStopped::Refused(why)) => why,
            Err(NotStopped::NoAnswer) => {
                format!("{still} No answer came from pitwall's background helper.")
            }
        };
        return (Stage::Failed, said);
    }
    let Ok(killed) = asked else {
        let they = one_or(plan, "It is", "They are");
        return (Stage::Done, format!("{they} no longer running."));
    };
    let ours = targets.iter().filter(|t| killed.signaled.contains(&t.key));
    let (stopped, freed) = ours.fold((0, 0), |(n, mem), t| (n + 1, mem + t.mem.0));
    let what = match (stopped, targets.len() - stopped) {
        (0, _) => {
            let they = one_or(plan, "It had", "They had");
            return (Stage::Done, format!("{they} already gone."));
        }
        (_, 0) => what(plan),
        _ => count(stopped),
    };
    let freed = words::memory(Bytes(freed));
    let mut said = format!("Stopped {what} and freed about {freed} of memory.");
    if stopped < targets.len() {
        said.push_str(&format!(" {} had already gone.", targets.len() - stopped));
    }
    (Stage::Done, said)
}

fn still_running(plan: &StopPlan, left: &[&Target]) -> Option<String> {
    let (first, others) = left.split_first()?;
    let name = begin(&first.short());
    let still = match others.len() {
        0 => format!("{name} is still running."),
        n => format!("{name} and {n} more are still running."),
    };
    let all = plan.targets.len();
    Some(match all - left.len() {
        0 => still,
        1 => format!("{still} 1 of {all} has stopped."),
        gone => format!("{still} {gone} of {all} have stopped."),
    })
}

fn what(plan: &StopPlan) -> String {
    match plan.subject() {
        Some(subject) => subject.full(),
        None => count(plan.targets.len()),
    }
}

pub fn begin(name: &str) -> String {
    match name.strip_prefix("this ") {
        Some(part) => format!("This {part}"),
        None => name.into(),
    }
}

fn one_or(plan: &StopPlan, one: &'static str, many: &'static str) -> &'static str {
    if plan.targets.len() == 1 { one } else { many }
}

pub fn count(n: usize) -> String {
    if n == 1 {
        "1 process".into()
    } else {
        format!("{} processes", words::whole(n))
    }
}

#[cfg(test)]
mod tests {
    use pitwall_core::units::Pid;

    use super::*;
    use crate::tui::screens::testing::fixture;

    const ME: u32 = 501;

    fn key(snapshot: &Snapshot, pid: u32) -> ProcKey {
        let row = snapshot
            .processes
            .rows
            .iter()
            .find(|row| row.key.pid == Pid(pid));
        row.expect("the fixture has that process").key
    }

    fn pids(plan: &StopPlan) -> Vec<u32> {
        plan.targets.iter().map(|target| target.key.pid.0).collect()
    }

    #[test]
    fn stopping_a_live_agent_takes_what_it_started_and_needs_a_second_yes() {
        let snapshot = fixture();
        let plan = plan(ME, &snapshot, &[key(&snapshot, 4100)]).unwrap();
        assert_eq!(pids(&plan), [4100, 4180, 4205]);
        assert!(plan.live_agent());
        let helpers: BTreeSet<ProcKey> = [4180, 4205].map(|pid| key(&snapshot, pid)).into();
        let agent_only = plan.without(&helpers).unwrap();
        assert_eq!(pids(&agent_only), [4100]);
        let helpers_only = plan.without(&[key(&snapshot, 4100)].into()).unwrap();
        assert!(!helpers_only.live_agent(), "the agent was unticked");
        let all = plan.targets().iter().map(|target| target.key).collect();
        assert_eq!(plan.without(&all), None);
    }

    #[test]
    fn a_stop_is_done_only_when_nothing_on_the_list_runs() {
        let snapshot = fixture();
        let plan = plan(ME, &snapshot, &[key(&snapshot, 4100)]).unwrap();
        let keys = plan.keys();
        let killed = |signaled: &[ProcKey], stale: &[ProcKey]| {
            Ok(Killed {
                signaled: signaled.to_vec(),
                stale: stale.to_vec(),
            })
        };
        let ended = |asked, running: &[ProcKey]| stop_ended(&plan, asked, running);
        let done = |said: &str| (Stage::Done, said.to_owned());
        let failed = |said: &str| (Stage::Failed, said.to_owned());
        let all = words::memory(plan.frees());
        let whole = format!("Stopped Claude and freed about {all} of memory.");
        assert_eq!(ended(killed(&keys, &[]), &[]), done(&whole));
        let two = words::memory(Bytes(plan.frees().0 - plan.targets()[0].mem.0));
        let two =
            format!("Stopped 2 processes and freed about {two} of memory. 1 had already gone.");
        assert_eq!(ended(killed(&keys[1..], &keys[..1]), &[]), done(&two));
        assert_eq!(
            ended(killed(&[], &keys), &[]),
            done("They had already gone.")
        );

        let left = "Claude and 1 more are still running. 1 of 3 has stopped.";
        assert_eq!(ended(killed(&keys, &[]), &keys[..2]), failed(left));
        let refused = || Err(NotStopped::Refused("Nothing was stopped: no.".into()));
        assert_eq!(ended(refused(), &keys), failed("Nothing was stopped: no."));
        let silent =
            "Claude and 2 more are still running. No answer came from pitwall's background helper.";
        assert_eq!(ended(Err(NotStopped::NoAnswer), &keys), failed(silent));
        let gone = done("They are no longer running.");
        assert_eq!(ended(Err(NotStopped::NoAnswer), &[]), gone);

        let kept = plan.without(&BTreeSet::from([keys[0]])).unwrap();
        let (_, said) = stop_ended(&kept, killed(&keys[1..], &[]), &[]);
        assert!(
            said.starts_with("Stopped 2 processes and"),
            "Claude was kept: {said}"
        );
    }

    #[test]
    fn leftovers_and_single_helpers_need_no_second_yes() {
        let snapshot = fixture();
        let leftover = plan(ME, &snapshot, &[key(&snapshot, 6410)]).unwrap();
        assert_eq!(pids(&leftover), [6410]);
        assert!(!leftover.live_agent());
        let helper = plan(ME, &snapshot, &[key(&snapshot, 4180)]).unwrap();
        assert_eq!(pids(&helper), [4180]);
        let mem = snapshot.processes.get(key(&snapshot, 4180)).unwrap().mem;
        assert_eq!(helper.frees(), mem);
        assert!(!helper.live_agent());
    }

    #[test]
    fn a_process_older_than_its_parent_is_not_stopped_with_it() {
        let mut snapshot = fixture();
        let old = key(&snapshot, 6410);
        for row in &mut snapshot.processes.rows {
            if row.key == old {
                row.ppid = Pid(4100);
            }
        }
        let plan = plan(ME, &snapshot, &[key(&snapshot, 4100)]).unwrap();
        assert_eq!(pids(&plan), [4100, 4180, 4205]);
    }

    #[test]
    fn a_plan_spares_the_daemon_and_is_none_when_nothing_is_left() {
        let mut snapshot = fixture();
        let agent = key(&snapshot, 4100);
        snapshot.pitwall.pid = Pid(4205);
        assert_eq!(pids(&plan(ME, &snapshot, &[agent]).unwrap()), [4100, 4180]);
        let daemon = key(&snapshot, 4205);
        assert_eq!(plan(ME, &snapshot, &[daemon]), None);
        let gone = ProcKey {
            pid: Pid(1),
            start: 1,
        };
        assert_eq!(plan(ME, &snapshot, &[gone]), None);
        assert_eq!(
            nothing_to_stop(ME, &snapshot, &[gone]),
            "It has already gone."
        );
        assert!(nothing_to_stop(ME, &snapshot, &[daemon]).starts_with("pitwall won't stop itself"));
    }

    #[test]
    fn processes_of_another_user_stay_on_and_are_counted() {
        let mut snapshot = fixture();
        for row in &mut snapshot.processes.rows {
            match row.key.pid.0 {
                4180 => row.uid = 0,
                4205 => row.ppid = Pid(4180),
                _ => {}
            }
        }
        let kept = plan(ME, &snapshot, &[key(&snapshot, 4100)]).unwrap();
        assert_eq!(pids(&kept), [4100, 4205], "what runs under it still stops");
        assert_eq!(kept.not_yours(), 1);
        let mut alone = snapshot;
        alone.processes.rows.retain(|row| row.uid == 0);
        let system = [key(&alone, 4180)];
        assert_eq!(plan(ME, &alone, &system), None);
        assert!(nothing_to_stop(ME, &alone, &system).starts_with("That belongs to the system"));
    }
}

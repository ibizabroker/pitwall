pub mod claude;
pub mod codex;

use std::collections::HashMap;
use std::ffi::OsString;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::process::CommandExt;
use std::process::{self, ChildStdin, Command, Stdio};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::collector::{Attention, Demand, Partial, ReadingUpdate};
use crate::harness::{self, Homes};
use crate::scheduler::{AgentDirs, DemandCell, Inbox, LiveSettings, Msg};
use crate::snapshot::{AccountId, Harness, LiveCheckError, LiveCheckState};
use crate::units::UnixMillis;

const TIMEOUT: Duration = Duration::from_secs(25);
const USAGE_VISIBLE: Duration = Duration::from_secs(60);
const BACKGROUND: Duration = Duration::from_secs(5 * 60);
const SIGNED_OUT: Duration = Duration::from_secs(30 * 60);
const BACKOFF: [Duration; 4] = [
    Duration::from_secs(5 * 60),
    Duration::from_secs(10 * 60),
    Duration::from_secs(20 * 60),
    Duration::from_secs(30 * 60),
];
const MAX_OUTPUT: u64 = 8 << 20;

pub fn spawn(
    inbox: Inbox,
    demand: Arc<DemandCell>,
    agent_dirs: Arc<AgentDirs>,
    settings: Arc<LiveSettings>,
) -> JoinHandle<()> {
    thread::spawn(move || {
        let enabled = || {
            settings
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .live_checks
        };
        let homes = Homes::of_this_user();
        let accounts = || discover(&homes, &agent_dirs);
        run(&inbox, &demand, enabled, accounts, check);
    })
}

fn discover(homes: &Homes, agent_dirs: &AgentDirs) -> Vec<AccountId> {
    let dirs = agent_dirs.lock().unwrap_or_else(|e| e.into_inner()).clone();
    [Harness::ClaudeCode, Harness::Codex]
        .into_iter()
        .flat_map(|harness| homes.accounts(harness, &dirs))
        .filter(harness::has_config)
        .collect()
}

fn check(account: &AccountId) -> Result<Vec<ReadingUpdate>, LiveCheckError> {
    match account.harness {
        Harness::ClaudeCode => claude::check(account),
        Harness::Codex => codex::check(account),
        Harness::OpenCode | Harness::Unknown => Err(LiveCheckError::Unknown),
    }
}

fn interval(demand: Demand) -> Option<Duration> {
    match demand.attention {
        Attention::None | Attention::Polled => None,
        Attention::Unfocused => Some(BACKGROUND),
        Attention::Focused if demand.usage_visible => Some(USAGE_VISIBLE),
        Attention::Focused => Some(BACKGROUND),
    }
}

#[derive(Clone, Copy, Debug)]
struct Outcome {
    at: Instant,
    failures: u8,
    error: Option<LiveCheckError>,
}

impl Outcome {
    fn delay(&self, interval: Duration) -> Duration {
        match self.error {
            None | Some(LiveCheckError::ServedFromCache) => interval,
            Some(LiveCheckError::CliMissing | LiveCheckError::NotLoggedIn) => SIGNED_OUT,
            Some(_) => BACKOFF[usize::from(self.failures.clamp(1, 4)) - 1],
        }
    }
}

fn run(
    inbox: &Inbox,
    demand: &DemandCell,
    enabled: impl Fn() -> bool,
    discover: impl Fn() -> Vec<AccountId>,
    check: impl Fn(&AccountId) -> Result<Vec<ReadingUpdate>, LiveCheckError>,
) {
    let send = |partial| inbox.send(Msg::Partial(partial)).is_ok();
    let mut outcomes: HashMap<AccountId, Outcome> = HashMap::new();
    loop {
        let Some(mut wait) = interval(demand.get()) else {
            thread::park();
            continue;
        };
        let on = enabled();
        let accounts = if on { discover() } else { Vec::new() };
        let retired: Vec<AccountId> = outcomes
            .keys()
            .filter(|account| !accounts.contains(account))
            .cloned()
            .collect();
        for account in retired {
            outcomes.remove(&account);
            let state = LiveCheckState::Off;
            if !send(Partial::LiveCheck { account, state }) {
                return;
            }
        }
        for account in accounts {
            let Some(interval) = interval(demand.get()).filter(|_| enabled()) else {
                break;
            };
            let previous = outcomes.get(&account).copied();
            if let Some(due) = previous.map(|o| o.at + o.delay(interval)) {
                let now = Instant::now();
                if due > now {
                    wait = wait.min(due - now);
                    continue;
                }
            }
            let since = UnixMillis::now();
            let state = LiveCheckState::Running { since };
            if !send(Partial::LiveCheck {
                account: account.clone(),
                state,
            }) {
                return;
            }
            let result = check(&account);
            let failures = previous.map_or(0, |o| o.failures);
            let outcome = Outcome {
                at: Instant::now(),
                failures: match result {
                    Ok(_) => 0,
                    Err(LiveCheckError::ServedFromCache) => failures,
                    Err(_) => failures.saturating_add(1),
                },
                error: result.as_ref().err().copied(),
            };
            let delay = outcome.delay(interval);
            wait = wait.min(delay);
            let next_at = UnixMillis(UnixMillis::now().0 + delay.as_millis() as u64);
            let state = match result {
                Ok(updates) => {
                    if !updates.is_empty() && !send(Partial::Readings(updates)) {
                        return;
                    }
                    LiveCheckState::Scheduled { next_at }
                }
                Err(error) => LiveCheckState::Failed {
                    next_at,
                    failures: outcome.failures,
                    error,
                },
            };
            if !send(Partial::LiveCheck {
                account: account.clone(),
                state,
            }) {
                return;
            }
            outcomes.insert(account, outcome);
        }
        if enabled() == on {
            thread::park_timeout(wait);
        }
    }
}

fn scrub_env(
    vars: impl IntoIterator<Item = (OsString, OsString)>,
    prefixes: &[&str],
) -> Vec<(OsString, OsString)> {
    vars.into_iter()
        .filter(|(name, _)| {
            let name = name.to_string_lossy();
            !prefixes.iter().any(|prefix| name.starts_with(prefix))
        })
        .collect()
}

struct Child {
    process: process::Child,
    stdin: Option<ChildStdin>,
    lines: Receiver<String>,
    deadline: Instant,
}

impl Child {
    fn spawn(mut command: Command, timeout: Duration) -> Result<Self, LiveCheckError> {
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .process_group(0);
        let deadline = Instant::now() + timeout;
        let mut process = command.spawn().map_err(|error| match error.kind() {
            std::io::ErrorKind::NotFound => LiveCheckError::CliMissing,
            _ => LiveCheckError::BadOutput,
        })?;
        let stdin = process.stdin.take();
        let stdout = process.stdout.take();
        let (tx, lines) = mpsc::channel();
        if let Some(stdout) = stdout {
            thread::spawn(move || {
                for line in BufReader::new(stdout.take(MAX_OUTPUT)).lines() {
                    let Ok(line) = line else { break };
                    if tx.send(line).is_err() {
                        break;
                    }
                }
            });
        }
        Ok(Self {
            process,
            stdin,
            lines,
            deadline,
        })
    }

    fn send(&mut self, message: &Value) -> Result<(), LiveCheckError> {
        let stdin = self.stdin.as_mut().ok_or(LiveCheckError::BadOutput)?;
        let mut line = message.to_string().into_bytes();
        line.push(b'\n');
        stdin
            .write_all(&line)
            .and_then(|()| stdin.flush())
            .map_err(|_| LiveCheckError::BadOutput)
    }

    fn recv<T>(&mut self, mut pick: impl FnMut(&Value) -> Option<T>) -> Result<T, LiveCheckError> {
        loop {
            let left = self.deadline.saturating_duration_since(Instant::now());
            match self.lines.recv_timeout(left) {
                Ok(line) => {
                    if let Some(found) = serde_json::from_str(&line).ok().and_then(|v| pick(&v)) {
                        return Ok(found);
                    }
                }
                Err(RecvTimeoutError::Timeout) => return Err(LiveCheckError::Timeout),
                Err(RecvTimeoutError::Disconnected) => return Err(LiveCheckError::BadOutput),
            }
        }
    }

    fn exited(&self) -> bool {
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        let flags = libc::WEXITED | libc::WNOHANG | libc::WNOWAIT;
        let status = unsafe { libc::waitid(libc::P_PID, self.process.id(), &mut info, flags) };
        status != 0 || info.si_signo != 0
    }
}

impl Drop for Child {
    fn drop(&mut self) {
        self.stdin.take();
        while Instant::now() < self.deadline && !self.exited() {
            thread::sleep(Duration::from_millis(20));
        }
        let group = -(self.process.id() as libc::pid_t);
        unsafe { libc::kill(group, libc::SIGKILL) };
        let _ = self.process.wait();
    }
}

#[cfg(test)]
fn fixtures() -> std::path::PathBuf {
    concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/livecheck").into()
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::*;
    use crate::snapshot::{ProcScope, Reading, ReadingSource, WindowKind};
    use crate::units::Percent;

    fn shell(body: &str) -> Command {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", body]);
        command
    }

    fn demand(attention: Attention, usage_visible: bool) -> Demand {
        Demand {
            attention,
            processes: ProcScope::SessionsOnly,
            usage_visible,
        }
    }

    #[test]
    fn agent_config_folders_join_the_accounts_to_check() {
        let dir = tempfile::tempdir().unwrap();
        let work = dir.path().join("work");
        let empty = dir.path().join("empty");
        std::fs::create_dir_all(&work).unwrap();
        std::fs::create_dir_all(&empty).unwrap();
        std::fs::write(work.join(".claude.json"), "{}").unwrap();
        let dirs = Mutex::new(vec![
            (Harness::ClaudeCode, work.clone()),
            (Harness::ClaudeCode, empty),
        ]);
        let work = AccountId {
            harness: Harness::ClaudeCode,
            dir: work,
        };
        assert_eq!(discover(&Homes::default(), &dirs), [work]);
    }

    #[test]
    fn a_silent_child_is_killed_at_the_deadline() {
        let command = shell("/bin/sleep 30 & wait");
        let started = Instant::now();
        let mut child = Child::spawn(command, Duration::from_millis(300)).unwrap();
        assert_eq!(child.recv(|_| Some(())), Err(LiveCheckError::Timeout));
        drop(child);
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn nothing_the_child_started_outlives_it() {
        let dir = tempfile::tempdir().unwrap();
        let pidfile = dir.path().join("pid");
        let body = format!(
            "/bin/sleep 30 </dev/null >/dev/null 2>&1 & echo $! > {}; echo '{{\"id\":1}}'",
            pidfile.display()
        );
        let mut child = Child::spawn(shell(&body), TIMEOUT).unwrap();
        child.recv(|line| (line["id"] == 1).then_some(())).unwrap();
        thread::sleep(Duration::from_millis(200));
        drop(child);

        let pid: i32 = std::fs::read_to_string(&pidfile)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        let gone = (0..100).any(|_| {
            thread::sleep(Duration::from_millis(20));
            (unsafe { libc::kill(pid, 0) }) != 0
        });
        assert!(gone, "grandchild {pid} outlived the Live check");
    }

    #[test]
    fn an_early_error_still_lets_the_child_finish_its_exit() {
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("wrote");
        let body = format!(
            "echo '{{\"id\":1}}'; read -r _; /bin/sleep 0.3; echo done > {}",
            marker.display()
        );
        let mut child = Child::spawn(shell(&body), TIMEOUT).unwrap();
        child.recv(|line| (line["id"] == 1).then_some(())).unwrap();
        drop(child);

        assert!(
            marker.exists(),
            "the CLI was killed before its exit path ran"
        );
    }

    #[test]
    fn a_missing_program_is_a_missing_cli() {
        let result = Child::spawn(Command::new("/nonexistent/cli"), TIMEOUT);
        assert_eq!(result.err(), Some(LiveCheckError::CliMissing));
    }

    #[test]
    fn lines_that_are_not_the_answer_are_skipped() {
        let command = shell("echo noise; echo '{\"id\":1}'; echo '{\"id\":2}'");
        let mut child = Child::spawn(command, TIMEOUT).unwrap();
        assert_eq!(child.recv(|line| (line["id"] == 2).then_some(())), Ok(()));
    }

    #[test]
    fn checks_run_only_while_a_viewer_is_open() {
        assert_eq!(interval(demand(Attention::None, true)), None);
        assert_eq!(interval(demand(Attention::Polled, true)), None);
        assert_eq!(
            interval(demand(Attention::Unfocused, true)),
            Some(BACKGROUND)
        );
        assert_eq!(
            interval(demand(Attention::Focused, false)),
            Some(BACKGROUND)
        );
        assert_eq!(
            interval(demand(Attention::Focused, true)),
            Some(USAGE_VISIBLE)
        );
    }

    #[test]
    fn failures_back_off_and_signed_out_accounts_wait_longest() {
        let delay = |failures, error| {
            Outcome {
                at: Instant::now(),
                failures,
                error,
            }
            .delay(USAGE_VISIBLE)
        };
        let minutes = |m: u64| Duration::from_secs(m * 60);
        assert_eq!(delay(0, None), USAGE_VISIBLE);
        let backoff: Vec<_> = (1..=5)
            .map(|n| delay(n, Some(LiveCheckError::Timeout)))
            .collect();
        assert_eq!(backoff, [5, 10, 20, 30, 30].map(minutes));
        assert_eq!(delay(1, Some(LiveCheckError::NotLoggedIn)), minutes(30));
        assert_eq!(delay(1, Some(LiveCheckError::CliMissing)), minutes(30));
        assert_eq!(
            delay(0, Some(LiveCheckError::ServedFromCache)),
            USAGE_VISIBLE
        );
    }

    fn kinds(rx: &mpsc::Receiver<Msg>, count: usize) -> Vec<String> {
        (0..count)
            .map(
                |_| match rx.recv_timeout(Duration::from_secs(5)).expect("a message") {
                    Msg::Partial(Partial::LiveCheck { state, .. }) => serde_json::to_value(state)
                        .unwrap()["kind"]
                        .as_str()
                        .unwrap()
                        .to_owned(),
                    Msg::Partial(Partial::Readings(rows)) => format!("readings {}", rows.len()),
                    _ => "other".into(),
                },
            )
            .collect()
    }

    #[test]
    fn the_thread_waits_for_a_viewer_then_reports_each_check() {
        let signed_in = AccountId {
            harness: Harness::Codex,
            dir: PathBuf::from("/a"),
        };
        let silent = AccountId {
            harness: Harness::Codex,
            dir: PathBuf::from("/b"),
        };
        let update = ReadingUpdate {
            account: signed_in.clone(),
            window: WindowKind::CodexPrimary,
            length_s: None,
            reading: Reading {
                used: Percent::new(1.0),
                resets_at: None,
                source: ReadingSource::CodexLiveCheck,
                observed_at: UnixMillis(1),
            },
            extra: None,
        };
        let cell = Arc::new(DemandCell::new(demand(Attention::None, false)));
        let (tx, rx) = mpsc::channel();
        let thread = {
            let cell = Arc::clone(&cell);
            let accounts = vec![signed_in.clone(), silent];
            thread::spawn(move || {
                run(
                    &tx,
                    &cell,
                    || true,
                    || accounts.clone(),
                    |account| {
                        if *account == signed_in {
                            Ok(vec![update.clone()])
                        } else {
                            Err(LiveCheckError::Timeout)
                        }
                    },
                )
            })
        };
        assert!(rx.recv_timeout(Duration::from_millis(200)).is_err());

        cell.set(demand(Attention::Focused, true));
        thread.thread().unpark();
        assert_eq!(
            kinds(&rx, 5),
            ["running", "readings 1", "scheduled", "running", "failed"]
        );

        thread.thread().unpark();
        assert!(rx.recv_timeout(Duration::from_millis(200)).is_err());
    }

    #[test]
    fn an_account_no_agent_uses_any_more_is_switched_off() {
        let gone = AccountId {
            harness: Harness::ClaudeCode,
            dir: PathBuf::from("/agent-dir"),
        };
        let accounts = Arc::new(Mutex::new(vec![gone.clone()]));
        let cell = Arc::new(DemandCell::new(demand(Attention::Focused, true)));
        let (tx, rx) = mpsc::channel();
        let thread = {
            let (cell, accounts) = (Arc::clone(&cell), Arc::clone(&accounts));
            thread::spawn(move || {
                run(
                    &tx,
                    &cell,
                    || true,
                    || accounts.lock().unwrap().clone(),
                    |_| Ok(vec![]),
                )
            })
        };
        assert_eq!(kinds(&rx, 2), ["running", "scheduled"]);

        accounts.lock().unwrap().clear();
        thread.thread().unpark();
        assert_eq!(kinds(&rx, 1), ["off"]);
        thread.thread().unpark();
        assert!(rx.recv_timeout(Duration::from_millis(200)).is_err());
    }

    #[test]
    fn checks_follow_the_setting_while_the_thread_runs() {
        let account = AccountId {
            harness: Harness::Codex,
            dir: PathBuf::from("/a"),
        };
        let enabled = Arc::new(AtomicBool::new(false));
        let cell = DemandCell::new(demand(Attention::Focused, true));
        let (tx, rx) = mpsc::channel();
        let thread = {
            let enabled = Arc::clone(&enabled);
            thread::spawn(move || {
                run(
                    &tx,
                    &cell,
                    || enabled.load(Ordering::SeqCst),
                    || vec![account.clone()],
                    |_| Ok(vec![]),
                )
            })
        };
        assert!(rx.recv_timeout(Duration::from_millis(200)).is_err());

        let turn = |on| {
            enabled.store(on, Ordering::SeqCst);
            thread.thread().unpark();
        };
        turn(true);
        assert_eq!(kinds(&rx, 2), ["running", "scheduled"]);
        turn(false);
        assert_eq!(kinds(&rx, 1), ["off"]);
        assert!(rx.recv_timeout(Duration::from_millis(200)).is_err());
    }

    #[test]
    fn a_check_that_uses_up_the_wake_up_does_not_hide_the_switch_off() {
        let account = AccountId {
            harness: Harness::Codex,
            dir: PathBuf::from("/a"),
        };
        let enabled = Arc::new(AtomicBool::new(true));
        let cell = DemandCell::new(demand(Attention::Focused, true));
        let (tx, rx) = mpsc::channel();
        let switch = Arc::clone(&enabled);
        thread::spawn(move || {
            run(
                &tx,
                &cell,
                || enabled.load(Ordering::SeqCst),
                || vec![account.clone()],
                |_| {
                    switch.store(false, Ordering::SeqCst);
                    Ok(vec![])
                },
            )
        });
        assert_eq!(kinds(&rx, 3), ["running", "scheduled", "off"]);
    }
}

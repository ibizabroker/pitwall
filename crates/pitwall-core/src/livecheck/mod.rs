pub mod claude;
pub mod codex;

use std::ffi::OsString;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::process::CommandExt;
use std::process::{self, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::snapshot::LiveCheckError;

const TIMEOUT: Duration = Duration::from_secs(25);
const MAX_OUTPUT: u64 = 8 << 20;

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
    use super::*;

    fn shell(body: &str) -> Command {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", body]);
        command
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
}

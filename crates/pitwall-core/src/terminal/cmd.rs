use std::cell::Cell;
use std::io::{ErrorKind, Read};
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const POLL: Duration = Duration::from_millis(10);

#[derive(Clone, Copy, Debug)]
pub struct Patience {
    pub quick: Duration,
    pub asking: Duration,
    pub tell: Duration,
}

impl Default for Patience {
    fn default() -> Self {
        Self {
            quick: Duration::from_secs(5),
            asking: Duration::from_secs(60),
            tell: Duration::from_secs(2),
        }
    }
}

pub struct Attempt {
    stop: Arc<AtomicBool>,
    patience: Patience,
    quick_until: Cell<Instant>,
    asking_until: Cell<Option<Instant>>,
    may_ask: Box<dyn Fn()>,
    told: Cell<bool>,
    ran_out: Cell<bool>,
}

impl Default for Attempt {
    fn default() -> Self {
        Self::new(Patience::default(), Arc::default(), || {})
    }
}

impl Attempt {
    pub fn new(patience: Patience, stop: Arc<AtomicBool>, may_ask: impl Fn() + 'static) -> Self {
        Self {
            stop,
            patience,
            quick_until: Cell::new(Instant::now() + patience.quick),
            asking_until: Cell::new(None),
            may_ask: Box::new(may_ask),
            told: Cell::new(false),
            ran_out: Cell::new(false),
        }
    }

    pub fn ran_out(&self) -> bool {
        self.ran_out.get()
    }

    pub fn leave(&self, time: Duration) {
        let until = self.quick_until.get().max(Instant::now() + time);
        self.quick_until.set(until);
    }

    fn until(&self, cmd: &Cmd) -> Instant {
        if !cmd.asks_user {
            return self.quick_until.get();
        }
        let first = || Instant::now() + self.patience.asking;
        let until = self.asking_until.get().unwrap_or_else(first);
        self.asking_until.set(Some(until));
        until
    }

    fn goes_on(&self, cmd: &Cmd, started: Instant) -> bool {
        if self.stop.load(Ordering::Relaxed) {
            return false;
        }
        if Instant::now() >= self.until(cmd) {
            self.ran_out.set(true);
            return false;
        }
        let long = started.elapsed() >= self.patience.tell;
        if cmd.asks_user && long && !self.told.replace(true) {
            (self.may_ask)();
        }
        true
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cmd {
    pub program: String,
    pub args: Vec<String>,
    pub asks_user: bool,
}

impl Cmd {
    pub fn new<I, S>(program: &str, args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Self {
            program: program.into(),
            args: args.into_iter().map(Into::into).collect(),
            asks_user: false,
        }
    }

    pub fn run(&self, attempt: &Attempt) -> Option<String> {
        let started = Instant::now();
        if !attempt.goes_on(self, started) {
            return None;
        }
        let (mut stdout, theirs) = UnixStream::pair().ok()?;
        stdout.set_nonblocking(true).ok()?;
        let mut command = Command::new(&self.program);
        command
            .args(&self.args)
            .stdin(Stdio::null())
            .stdout(OwnedFd::from(theirs))
            .stderr(Stdio::null())
            .process_group(0);
        let mut child = command.spawn().ok()?;
        let mut out = Vec::new();
        let status = loop {
            let exited = child.try_wait().ok()?;
            read_ready(&mut stdout, &mut out);
            if let Some(status) = exited {
                break status;
            }
            if !attempt.goes_on(self, started) {
                end(&mut child);
                return None;
            }
            std::thread::sleep(POLL);
        };
        status
            .success()
            .then(|| String::from_utf8_lossy(&out).trim().to_owned())
    }
}

fn end(child: &mut Child) {
    unsafe { libc::kill(-(child.id() as libc::pid_t), libc::SIGKILL) };
    let _ = child.kill();
    let _ = child.wait();
}

fn read_ready(from: &mut UnixStream, out: &mut Vec<u8>) {
    let mut chunk = [0; 4096];
    loop {
        match from.read(&mut chunk) {
            Ok(0) => return,
            Ok(n) => out.extend_from_slice(&chunk[..n]),
            Err(err) if err.kind() == ErrorKind::Interrupted => {}
            Err(_) => return,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;
    use std::thread;

    use super::*;

    const LONG: Duration = Duration::from_secs(20);

    fn attempt(quick: u64, asking: u64) -> Attempt {
        let patience = Patience {
            quick: Duration::from_millis(quick),
            asking: Duration::from_millis(asking),
            tell: Duration::from_millis(100),
        };
        Attempt::new(patience, Arc::default(), || {})
    }

    fn shell(body: &str) -> Cmd {
        Cmd::new("/bin/sh", ["-c", body])
    }

    fn is_gone(pid: &str) -> bool {
        let pid: libc::pid_t = pid.trim().parse().unwrap();
        (0..200).any(|_| {
            thread::sleep(POLL);
            (unsafe { libc::kill(pid, 0) }) != 0
        })
    }

    #[test]
    fn a_silent_command_and_what_it_started_are_ended_when_time_is_up() {
        let dir = tempfile::tempdir().unwrap();
        let pids = dir.path().join("pids");
        let body = format!("/bin/sleep 30 & echo $$ $! > {}; wait", pids.display());
        let attempt = attempt(3000, 0);
        let started = Instant::now();
        assert_eq!(shell(&body).run(&attempt), None);
        assert!(attempt.ran_out() && started.elapsed() < LONG);
        let pids = std::fs::read_to_string(pids).unwrap();
        assert!(pids.split_whitespace().all(is_gone), "{pids}");
        assert_eq!(shell("echo late").run(&attempt), None, "one time for all");
        attempt.leave(LONG);
        assert_eq!(shell("echo last").run(&attempt).as_deref(), Some("last"));
    }

    #[test]
    fn a_command_that_may_ask_has_its_own_time_and_says_so_once() {
        let told = Rc::new(Cell::new(0));
        let counts = Rc::clone(&told);
        let may_ask = move || counts.set(counts.get() + 1);
        let attempt = Attempt {
            may_ask: Box::new(may_ask),
            ..attempt(0, 20_000)
        };
        let asks = Cmd {
            asks_user: true,
            ..shell("/bin/sleep 0.4; echo found")
        };
        assert_eq!(asks.run(&attempt).as_deref(), Some("found"));
        assert_eq!(asks.run(&attempt).as_deref(), Some("found"));
        assert_eq!(told.get(), 1);
        assert!(!attempt.ran_out());
    }

    #[test]
    fn stopping_ends_the_command_at_once_and_is_no_silence() {
        let attempt = attempt(60_000, 0);
        let stop = Arc::clone(&attempt.stop);
        let started = Instant::now();
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(100));
            stop.store(true, Ordering::Relaxed);
        });
        assert_eq!(shell("/bin/sleep 30").run(&attempt), None);
        assert!(started.elapsed() < LONG && !attempt.ran_out());
    }

    #[test]
    fn a_program_left_behind_with_the_output_does_not_hold_the_answer() {
        let started = Instant::now();
        let left = shell("echo found; /bin/sleep 25 &").run(&attempt(60_000, 0));
        assert_eq!(left.as_deref(), Some("found"));
        assert!(started.elapsed() < LONG);
        let much = shell("/usr/bin/head -c 300000 /dev/zero | /usr/bin/tr '\\0' x");
        assert_eq!(
            much.run(&attempt(60_000, 0)).map(|out| out.len()),
            Some(300_000)
        );
        assert_eq!(shell("echo no; exit 1").run(&attempt(60_000, 0)), None);
    }
}

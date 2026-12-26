use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use pitwall_core::kill::{GRACE, process_key};
use pitwall_core::snapshot::ProcKey;

use super::actions::{self, NotStopped, StopPlan};
use crate::config::Config;

const CLOSE_WAIT: Duration = GRACE.saturating_add(Duration::from_secs(2));
const LEAVE_WAIT: Duration = Duration::from_millis(500);
const POLL: Duration = Duration::from_millis(50);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Done,
    Failed,
}

pub struct Stopped {
    pub plan: StopPlan,
    pub stage: Stage,
    pub said: String,
}

pub struct Stops<S> {
    socket: PathBuf,
    send: S,
    answer: Option<(Vec<ProcKey>, Receiver<Option<NotStopped>>)>,
}

impl<S: Fn(Stopped) + Clone + Send + 'static> Stops<S> {
    pub fn new(socket: PathBuf, send: S) -> Self {
        Self {
            socket,
            send,
            answer: None,
        }
    }

    pub fn start(&mut self, plan: StopPlan, config: &Config) {
        let (socket, send) = (self.socket.clone(), self.send.clone());
        let (daemon, file) = (config.daemon.clone(), config.path.clone());
        let (answered, answer) = mpsc::channel();
        self.answer = Some((plan.keys(), answer));
        thread::spawn(move || {
            let asked = actions::ask_to_stop(&plan, &socket, &daemon, file.as_deref());
            let _ = answered.send(asked.as_ref().err().cloned());
            let wait = if asked.is_ok() {
                CLOSE_WAIT
            } else {
                Duration::ZERO
            };
            let running = outlasting(&plan.keys(), wait);
            let (stage, said) = actions::stop_ended(&plan, asked, &running);
            send(Stopped { plan, stage, said });
        });
    }

    pub fn over(&mut self) {
        self.answer = None;
    }

    pub fn leave(self) -> Option<String> {
        let (keys, answer) = self.answer?;
        match answer.recv_timeout(LEAVE_WAIT) {
            Ok(None) | Err(RecvTimeoutError::Disconnected) => {
                let left = !outlasting(&keys, Duration::ZERO).is_empty();
                left.then(|| "some of what you chose is still running.".into())
            }
            Ok(Some(NotStopped::Refused(why))) => Some(why),
            Ok(Some(NotStopped::NoAnswer)) | Err(RecvTimeoutError::Timeout) => Some(
                "its background helper gave no clear answer. Check whether it stopped what you chose."
                    .into(),
            ),
        }
    }
}

fn outlasting(keys: &[ProcKey], wait: Duration) -> Vec<ProcKey> {
    let started = Instant::now();
    loop {
        let running = |key: &&ProcKey| process_key(key.pid) == Some(**key);
        let left: Vec<ProcKey> = keys.iter().filter(running).copied().collect();
        if left.is_empty() || started.elapsed() >= wait {
            return left;
        }
        thread::sleep(POLL);
    }
}

#[cfg(test)]
mod tests {
    use std::io::{BufReader, Write};
    use std::os::unix::net::UnixListener;
    use std::process::{Child, Command};

    use pitwall_core::protocol::{Envelope, Request, own_uid, read_msg};
    use pitwall_core::units::Pid;

    use super::*;
    use crate::tui::screens::testing::fixture;

    fn victim() -> (Child, StopPlan) {
        let child = Command::new("/bin/sleep").arg("60").spawn().unwrap();
        let mut snapshot = fixture();
        snapshot.processes.rows.truncate(1);
        let row = &mut snapshot.processes.rows[0];
        row.key = process_key(Pid(child.id())).unwrap();
        row.uid = own_uid();
        let key = row.key;
        let plan = actions::plan(own_uid(), &snapshot, &[key]).unwrap();
        assert_eq!(plan.keys(), [key]);
        (child, plan)
    }

    fn stop(
        plan: &StopPlan,
        leave: bool,
        answer: impl FnOnce(Request) -> Option<String>,
    ) -> Result<Stopped, Option<String>> {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("daemon.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let (tx, ended) = mpsc::channel();
        let mut stops = Stops::new(socket, move |stopped| drop(tx.send(stopped)));
        stops.start(plan.clone(), &Config::default());
        let (mut stream, _) = listener.accept().unwrap();
        let sent: Option<Envelope> = read_msg(&mut BufReader::new(&stream)).unwrap();
        if let Some(reply) = answer(sent.unwrap().req) {
            writeln!(stream, "{reply}").unwrap();
        }
        if leave {
            return Err(stops.leave());
        }
        Ok(ended.recv_timeout(Duration::from_secs(30)).unwrap())
    }

    fn killed(key: ProcKey) -> String {
        let (pid, start) = (key.pid.0, key.start);
        format!(
            r#"{{"daemon_version":"0.0.0","schema":1,"body":{{"type":"killed","signaled":[{{"pid":{pid},"start":{start}}}],"stale":[]}}}}"#
        )
    }

    fn end(mut child: Child) {
        child.kill().unwrap();
        child.wait().unwrap();
    }

    #[test]
    fn exactly_what_was_confirmed_is_asked_for_and_seen_to_end() {
        let (child, plan) = victim();
        let key = plan.keys()[0];
        let stopped = stop(&plan, false, |sent| {
            let Request::Kill { targets, tree, .. } = sent else {
                panic!("{sent:?}");
            };
            assert_eq!((targets, tree), (plan.keys(), false));
            end(child);
            Some(killed(key))
        });
        let stopped = stopped.unwrap_or_else(|_| panic!("it was waited for"));
        assert_eq!(stopped.stage, Stage::Done, "{}", stopped.said);
        assert!(stopped.said.starts_with("Stopped "), "{}", stopped.said);
        assert_eq!(stopped.plan, plan);
    }

    #[test]
    fn a_process_that_does_not_end_is_told_as_running() {
        let (child, plan) = victim();
        let key = plan.keys()[0];
        let stopped = stop(&plan, false, |_| Some(killed(key)));
        let stopped = stopped.unwrap_or_else(|_| panic!("it was waited for"));
        end(child);
        assert_eq!(stopped.stage, Stage::Failed);
        assert!(
            stopped.said.ends_with("is still running."),
            "{}",
            stopped.said
        );
    }

    #[test]
    fn silence_is_told_as_silence() {
        let (child, plan) = victim();
        let stopped = stop(&plan, false, |_| None);
        let stopped = stopped.unwrap_or_else(|_| panic!("it was waited for"));
        end(child);
        assert_eq!(stopped.stage, Stage::Failed);
        assert!(stopped.said.contains("No answer came"), "{}", stopped.said);
    }

    #[test]
    fn a_refusal_gives_its_own_reason() {
        let (child, plan) = victim();
        for (kind, why) in [
            ("not_permitted", "part of it is not yours to stop."),
            (
                "agent_guard",
                "an agent runs there now. Ask again to confirm that.",
            ),
        ] {
            let refused = format!(
                r#"{{"daemon_version":"0.0.0","schema":1,"body":{{"type":"error","error":{{"kind":"{kind}"}}}}}}"#
            );
            let stopped = stop(&plan, false, |_| Some(refused.clone()));
            let stopped = stopped.unwrap_or_else(|_| panic!("it was waited for"));
            assert_eq!(stopped.said, format!("Nothing was stopped: {why}"));
            let said = stop(&plan, true, |_| Some(refused)).err().unwrap();
            assert_eq!(said, Some(stopped.said), "the same on the way out");
        }
        end(child);
    }

    #[test]
    fn leaving_says_what_is_not_known_or_not_over_yet() {
        let (child, plan) = victim();
        let key = plan.keys()[0];
        let asked = Instant::now();
        let left = |reply: Option<String>| stop(&plan, true, |_| reply).err().unwrap();
        let said = left(Some(killed(key))).unwrap();
        assert!(said.contains("still running"), "{said}");
        let garbage = left(Some("?".into())).unwrap();
        assert!(garbage.contains("Check whether"), "{garbage}");
        assert_eq!(left(None).unwrap(), garbage);
        assert!(asked.elapsed() < Duration::from_secs(3));
        end(child);
        assert_eq!(left(Some(killed(key))), None, "it is gone");
    }
}

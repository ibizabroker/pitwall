use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use pitwall_core::snapshot::{ProcKey, TerminalRef};
use pitwall_core::terminal::{Attempt, Patience};

use super::actions;

const BROWSER_WAIT: Duration = Duration::from_secs(5);
const BROWSER_LATE: Duration = Duration::from_secs(30);
const STOP_WAIT: Duration = Duration::from_millis(500);
const POLL: Duration = Duration::from_millis(10);

#[derive(Clone, Debug, PartialEq)]
pub enum Errand {
    Jump(ProcKey, Result<TerminalRef, String>),
    Visit {
        agent: ProcKey,
        port: u16,
        browser: PathBuf,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum About {
    Jump(ProcKey),
    Visit(ProcKey, u16),
}

impl About {
    pub fn agent(self) -> ProcKey {
        match self {
            Self::Jump(agent) | Self::Visit(agent, _) => agent,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Busy,
    Done,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct News {
    pub about: About,
    pub stage: Stage,
    pub said: String,
}

impl News {
    pub fn is_busy(&self) -> bool {
        self.stage == Stage::Busy
    }
}

pub struct Step {
    errand: u64,
    news: News,
}

struct Running {
    about: About,
    stop: Arc<AtomicBool>,
    thread: JoinHandle<()>,
}

impl Running {
    fn end(self) -> JoinHandle<()> {
        self.stop.store(true, Ordering::Relaxed);
        self.thread
    }
}

pub struct Errands<S> {
    send: S,
    patience: Patience,
    last: u64,
    running: Option<Running>,
}

impl<S: Fn(Step) + Clone + Send + 'static> Errands<S> {
    pub fn new(patience: Patience, send: S) -> Self {
        Self {
            send,
            patience,
            last: 0,
            running: None,
        }
    }

    pub fn start(&mut self, errand: Errand) -> Option<News> {
        let about = match &errand {
            Errand::Jump(agent, _) => About::Jump(*agent),
            Errand::Visit { agent, port, .. } => About::Visit(*agent, *port),
        };
        if self.running.as_ref().is_some_and(|run| run.about == about) {
            return None;
        }
        let before = self.running.take().map(Running::end);
        self.last += 1;
        let news = move |stage, said| News { about, stage, said };
        let said = match &errand {
            Errand::Jump(_, Err(why)) => {
                if let Some(before) = before {
                    wait_for(&before);
                }
                return Some(news(Stage::Failed, why.clone()));
            }
            Errand::Jump(_, Ok(target)) => actions::going(target),
            Errand::Visit { port, .. } => format!("Opening localhost:{port}…"),
        };
        let stop = Arc::new(AtomicBool::new(false));
        let (send, id, patience) = (self.send.clone(), self.last, self.patience);
        let tell = move |stage, said| {
            send(Step {
                errand: id,
                news: news(stage, said),
            });
        };
        let stopped = Arc::clone(&stop);
        let thread = thread::spawn(move || {
            if let Some(before) = before {
                let _ = before.join();
            }
            let (stage, said) = match errand {
                Errand::Jump(_, Ok(target)) => {
                    let (asking, tell) = (actions::may_ask(&target), tell.clone());
                    let may_ask = move || tell(Stage::Busy, asking.clone());
                    actions::go(&target, &Attempt::new(patience, stopped, may_ask))
                }
                Errand::Visit { port, browser, .. } => {
                    visit(&browser, port, &stopped, tell.clone())
                }
                Errand::Jump(_, Err(_)) => return,
            };
            tell(stage, said);
        });
        self.running = Some(Running {
            about,
            stop,
            thread,
        });
        Some(news(Stage::Busy, said))
    }

    pub fn step(&mut self, step: Step) -> Option<News> {
        if step.errand != self.last {
            return None;
        }
        if !step.news.is_busy() {
            self.running = None;
        }
        Some(step.news)
    }
}

impl<S> Drop for Errands<S> {
    fn drop(&mut self) {
        if let Some(running) = self.running.take() {
            wait_for(&running.end());
        }
    }
}

fn wait_for(thread: &JoinHandle<()>) {
    let asked = Instant::now();
    while !thread.is_finished() && asked.elapsed() < STOP_WAIT {
        thread::sleep(POLL);
    }
}

fn visit(
    browser: &Path,
    port: u16,
    stop: &AtomicBool,
    correct: impl FnOnce(Stage, String) + Send + 'static,
) -> (Stage, String) {
    let failed = move || (Stage::Failed, format!("Couldn't open localhost:{port}"));
    let child = Command::new(browser)
        .arg(format!("http://localhost:{port}/"))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn();
    let Ok(mut child) = child else {
        return failed();
    };
    let asked = Instant::now();
    while !stop.load(Ordering::Relaxed) && asked.elapsed() < BROWSER_WAIT {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => break,
            Ok(None) => thread::sleep(POLL),
            _ => return failed(),
        }
    }
    thread::spawn(move || {
        let ended = child.wait();
        let late = asked.elapsed() < BROWSER_LATE;
        if late && ended.is_ok_and(|status| !status.success()) {
            let (stage, said) = failed();
            correct(stage, said);
        }
    });
    (Stage::Done, format!("Sent localhost:{port} to a browser"))
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::{self, Receiver};

    use pitwall_core::snapshot::{Mux, TerminalApp};
    use pitwall_core::units::Pid;

    use super::*;

    const AGENT: ProcKey = ProcKey {
        pid: Pid(7),
        start: 1,
    };
    const LATE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/late-browser");
    const SLOW: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/slow-browser");

    fn errands() -> (
        Errands<impl Fn(Step) + Clone + Send + 'static>,
        Receiver<Step>,
    ) {
        let (tx, steps) = mpsc::channel();
        let send = move |step| drop(tx.send(step));
        (Errands::new(Patience::default(), send), steps)
    }

    fn visit_with(browser: &str) -> Errand {
        Errand::Visit {
            agent: AGENT,
            port: 3000,
            browser: browser.into(),
        }
    }

    fn jump() -> Errand {
        let target = TerminalRef {
            app: TerminalApp::Unknown,
            mux: Some(Mux::Unknown),
            tty: None,
        };
        Errand::Jump(AGENT, Ok(target))
    }

    fn next(steps: &Receiver<Step>) -> Step {
        let wait = Duration::from_secs(20);
        steps.recv_timeout(wait).expect("every errand ends")
    }

    #[test]
    fn a_visit_says_what_became_of_it() {
        for (browser, stage) in [
            ("/usr/bin/true", Stage::Done),
            ("/usr/bin/false", Stage::Failed),
            ("/missing/browser", Stage::Failed),
        ] {
            let (mut errands, steps) = errands();
            assert!(errands.start(visit_with(browser)).unwrap().is_busy());
            let news = errands.step(next(&steps)).unwrap();
            assert_eq!(news.stage, stage, "{browser}: {}", news.said);
            assert!(errands.start(visit_with(browser)).is_some(), "once more");
        }
    }

    #[test]
    fn a_browser_that_fails_late_takes_back_what_was_said() {
        let (mut errands, steps) = errands();
        errands.start(visit_with(LATE));
        let sent = errands.step(next(&steps)).unwrap();
        assert_eq!(sent.stage, Stage::Done, "{}", sent.said);
        let failed = errands.step(next(&steps)).unwrap();
        assert_eq!(failed.stage, Stage::Failed, "{}", failed.said);
    }

    #[test]
    fn a_newer_errand_takes_over_and_the_late_result_is_dropped() {
        let (mut errands, steps) = errands();
        assert!(errands.start(visit_with(SLOW)).is_some());
        assert_eq!(errands.start(visit_with(SLOW)), None, "under way");
        assert!(errands.start(jump()).unwrap().is_busy());
        assert_eq!(errands.step(next(&steps)), None, "the visit came late");
        let news = errands.step(next(&steps)).unwrap();
        assert_eq!(
            (news.about, news.stage),
            (About::Jump(AGENT), Stage::Failed)
        );
        assert!(news.said.contains("couldn't switch"), "{}", news.said);
    }

    #[test]
    fn a_jump_to_nowhere_ends_what_was_under_way_too() {
        let (mut errands, steps) = errands();
        errands.start(visit_with(SLOW));
        let gone = Errand::Jump(AGENT, Err("That session has ended.".into()));
        let news = errands.start(gone).unwrap();
        assert_eq!(
            (news.stage, &*news.said),
            (Stage::Failed, "That session has ended.")
        );
        assert_eq!(errands.step(next(&steps)), None);
    }

    #[test]
    fn leaving_does_not_wait_for_a_slow_program() {
        let (mut errands, _steps) = errands();
        errands.start(visit_with(SLOW));
        let asked = Instant::now();
        drop(errands);
        assert!(asked.elapsed() < Duration::from_secs(2));
    }
}

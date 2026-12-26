use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use pitwall_core::snapshot::{ProcKey, TerminalRef};
use pitwall_core::terminal::{Attempt, Patience};

use super::actions;

const STOP_WAIT: Duration = Duration::from_millis(500);
const POLL: Duration = Duration::from_millis(10);

#[derive(Clone, Debug, PartialEq)]
pub enum Errand {
    Jump(ProcKey, Result<TerminalRef, String>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum About {
    Jump(ProcKey),
}

impl About {
    pub fn agent(self) -> ProcKey {
        let Self::Jump(agent) = self;
        agent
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
        let Errand::Jump(agent, target) = errand;
        let about = About::Jump(agent);
        if self.running.as_ref().is_some_and(|run| run.about == about) {
            return None;
        }
        let before = self.running.take().map(Running::end);
        self.last += 1;
        let news = move |stage, said| News { about, stage, said };
        let target = match target {
            Ok(target) => target,
            Err(why) => {
                if let Some(before) = before {
                    wait_for(&before);
                }
                return Some(news(Stage::Failed, why));
            }
        };
        let said = actions::going(&target);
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
            let (asking, asks) = (actions::may_ask(&target), tell.clone());
            let may_ask = move || asks(Stage::Busy, asking.clone());
            let (stage, said) = actions::go(&target, &Attempt::new(patience, stopped, may_ask));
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

    fn errands() -> (
        Errands<impl Fn(Step) + Clone + Send + 'static>,
        Receiver<Step>,
    ) {
        let (tx, steps) = mpsc::channel();
        let send = move |step| drop(tx.send(step));
        (Errands::new(Patience::default(), send), steps)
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
    fn a_jump_says_that_it_started_and_what_became_of_it() {
        let (mut errands, steps) = errands();
        assert!(errands.start(jump()).unwrap().is_busy());
        assert_eq!(errands.start(jump()), None, "under way");
        let news = errands.step(next(&steps)).unwrap();
        assert_eq!(
            (news.about, news.stage),
            (About::Jump(AGENT), Stage::Failed)
        );
        assert!(news.said.contains("couldn't switch"), "{}", news.said);
        assert!(errands.start(jump()).is_some(), "once more");
    }

    #[test]
    fn a_jump_to_nowhere_fails_at_once() {
        let (mut errands, _steps) = errands();
        let gone = Errand::Jump(AGENT, Err("That session has ended.".into()));
        let news = errands.start(gone).unwrap();
        assert_eq!(
            (news.stage, &*news.said),
            (Stage::Failed, "That session has ended.")
        );
    }
}

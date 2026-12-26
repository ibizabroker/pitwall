use std::io;
use std::path::Path;
use std::sync::PoisonError;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant};

use pitwall_core::client::{Client, ClientError};
use pitwall_core::protocol::ProtoError;
use pitwall_core::{DaemonSettings, SavedSettings};

use super::link;
use crate::config::{Change, Config, Setting};

const RETRY: Duration = Duration::from_millis(500);
const LONGEST_ABSENCE: Duration = Duration::from_secs(5);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Saving {
    Busy,
    Done,
    Failed(String),
}

pub enum Step {
    Wrote(Change, Result<Box<Config>, String>),
    Told(SavedSettings, Result<(), String>),
}

pub struct Saves {
    pub config: Config,
    changes: Sender<Change>,
    news: Sender<SavedSettings>,
    wanted: link::Shared,
    writing: usize,
    told: Option<SavedSettings>,
    waiting: bool,
    taken: Option<DaemonSettings>,
    not_written: Vec<(Setting, String)>,
    not_taken: Option<String>,
    told_not_written: bool,
    unseen: Option<Saving>,
}

impl Saves {
    pub fn start(
        config: &Config,
        wanted: link::Shared,
        send: impl Fn(Step) -> bool + Clone + Send + 'static,
    ) -> Self {
        let (changes, to_write) = mpsc::channel::<Change>();
        let (news, to_tell) = mpsc::channel();
        let socket = lock(&wanted).socket.clone();
        let (from, wrote) = (config.clone(), send.clone());
        thread::spawn(move || write(&from, to_write, wrote));
        thread::spawn(move || tell(&socket, &to_tell, send));
        Self {
            config: config.clone(),
            changes,
            news,
            wanted,
            writing: 0,
            told: None,
            waiting: false,
            taken: Some(config.daemon.saved.settings.clone()),
            not_written: Vec::new(),
            not_taken: None,
            told_not_written: false,
            unseen: None,
        }
    }

    pub fn save(&mut self, change: Change) -> Saving {
        self.writing += 1;
        self.told_not_written = false;
        let _ = self.changes.send(change);
        Saving::Busy
    }

    pub fn step(&mut self, step: Step) -> Option<Saving> {
        match step {
            Step::Wrote(change, next) => {
                self.writing -= 1;
                let setting = change.setting();
                self.not_written.retain(|(other, _)| *other != setting);
                match next {
                    Ok(next) => self.wrote(&change, *next),
                    Err(why) => self.not_written.push((setting, why)),
                }
            }
            Step::Told(saved, answer) => {
                let news = self.waiting || (answer.is_err() && self.taken.is_some());
                self.taken = answer.is_ok().then(|| saved.settings.clone());
                if self.told.as_ref() != Some(&saved) {
                    return None;
                }
                self.waiting = false;
                self.not_taken = answer.err().filter(|_| news);
                if !news {
                    return None;
                }
            }
        }
        if self.is_busy() {
            return None;
        }
        self.unseen = Some(self.failures().map_or(Saving::Done, Saving::Failed));
        self.unseen.clone()
    }

    pub fn seen(&mut self) {
        self.unseen = None;
    }

    pub fn unseen(&mut self) -> Option<Saving> {
        self.unseen.take()
    }

    pub fn failures(&mut self) -> Option<String> {
        self.told_not_written = !self.not_written.is_empty();
        let mut all: Vec<String> = self.not_written.drain(..).map(|(_, why)| why).collect();
        all.dedup();
        all.extend(self.not_taken.take());
        (!all.is_empty()).then(|| all.join(" Also: "))
    }

    fn wrote(&mut self, change: &Change, next: Config) {
        {
            let mut wanted = lock(&self.wanted);
            wanted.daemon = next.daemon.clone();
            wanted.path = next.path.clone();
        }
        let saved = &next.daemon.saved;
        let told = self.told.as_ref().map(|told| &told.settings);
        let news = change.is_for_daemon() || told.or(self.taken.as_ref()) != Some(&saved.settings);
        if news || (self.taken.is_none() && !self.waiting) {
            self.waiting |= news;
            self.told = Some(saved.clone());
            let _ = self.news.send(saved.clone());
        }
        self.config = next;
    }

    pub fn reconnected(&mut self) -> Option<Saving> {
        let saved = self.told.clone()?;
        let missing = self.taken.as_ref() != Some(&saved.settings) && !self.told_not_written;
        let _ = self.news.send(saved);
        self.waiting |= missing;
        missing.then_some(Saving::Busy)
    }

    pub fn is_writing(&self) -> bool {
        self.writing > 0
    }

    pub fn is_busy(&self) -> bool {
        self.is_writing() || self.waiting
    }
}

fn lock(wanted: &link::Shared) -> std::sync::MutexGuard<'_, link::Wanted> {
    wanted.lock().unwrap_or_else(PoisonError::into_inner)
}

fn write(config: &Config, changes: Receiver<Change>, send: impl Fn(Step) -> bool) {
    for change in changes {
        let next = config.change(change.clone()).map(Box::new);
        let next = next.map_err(|err| plain(&err.to_string()));
        if !send(Step::Wrote(change, next)) {
            return;
        }
    }
}

fn tell(socket: &Path, news: &Receiver<SavedSettings>, send: impl Fn(Step) -> bool) {
    let mut next = news.recv().ok();
    let mut away: Option<Instant> = None;
    while let Some(first) = next {
        let saved = news.try_iter().last().unwrap_or(first);
        let answer = match Client::configure(socket, &saved) {
            Ok(true) => Ok(()),
            Ok(false) if away.get_or_insert_with(Instant::now).elapsed() < LONGEST_ABSENCE => {
                next = match news.recv_timeout(RETRY) {
                    Err(RecvTimeoutError::Timeout) => Some(saved),
                    newer => newer.ok(),
                };
                continue;
            }
            Ok(false) => Err("Saved, but pitwall's background helper cannot be reached. \
                              It gets your choice when it is back."
                .into()),
            Err(err) => Err(not_taken(&err)),
        };
        away = None;
        if !send(Step::Told(saved, answer)) {
            return;
        }
        next = news.recv().ok();
    }
}

fn not_taken(err: &ClientError) -> String {
    match err {
        ClientError::Refused(ProtoError::BadRequest { .. }) => {
            "Saved, but pitwall's background helper follows another settings file. \
             What you choose for it counts once that program starts again."
                .into()
        }
        ClientError::Io(err)
            if matches!(
                err.kind(),
                io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
            ) =>
        {
            "Saved, but pitwall's background helper does not answer. \
             It may still use what you chose before."
                .into()
        }
        _ => plain(&format!(
            "Saved, but pitwall's background helper did not take it: {err}"
        )),
    }
}

fn plain(why: &str) -> String {
    let line = why.lines().next().unwrap_or(why);
    match line.split_once(" (os error ") {
        Some((before, code)) => {
            let after = code.split_once(')').map_or("", |(_, after)| after);
            format!("{before}{after}")
        }
        None => line.into(),
    }
}

#[cfg(test)]
mod tests {
    use std::fs::{self, Permissions};
    use std::io::{Read, Write};
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::PathBuf;
    use std::sync::{Arc, Mutex};
    use std::thread::JoinHandle;

    use pitwall_core::collector::Demand;
    use pitwall_core::daemon::{Bound, Source};
    use pitwall_core::protocol::ViewDemand;
    use pitwall_core::snapshot::ProcScope;
    use pitwall_core::units::UnixMillis;
    use pitwall_core::{DaemonConfig, Snapshot};

    use super::*;
    use crate::config::ThemeChoice;
    use crate::tui::screens::testing::fixture;

    const WAIT: Duration = Duration::from_secs(10);

    #[derive(Clone)]
    struct Engine {
        ready: Instant,
        taken: Arc<Mutex<Vec<u64>>>,
    }

    impl Engine {
        fn new(first: Duration) -> Self {
            Self {
                ready: Instant::now() + first,
                taken: Arc::default(),
            }
        }

        fn taken(&self) -> Vec<u64> {
            self.taken.lock().unwrap().clone()
        }
    }

    impl Source for Engine {
        fn latest(&self, _: ProcScope) -> Arc<Snapshot> {
            let mut snapshot = fixture();
            snapshot.seq = u64::from(Instant::now() >= self.ready);
            Arc::new(snapshot)
        }

        fn wait_newer(
            &self,
            after: u64,
            scope: ProcScope,
            timeout: Duration,
        ) -> Option<Arc<Snapshot>> {
            let left = self.ready.saturating_duration_since(Instant::now());
            thread::sleep(if after == 0 {
                left.min(timeout)
            } else {
                timeout
            });
            Some(self.latest(scope)).filter(|snapshot| snapshot.seq > after)
        }

        fn configure(&self, settings: DaemonSettings) {
            self.taken.lock().unwrap().push(settings.interval.as_secs());
        }

        fn set_demand(&self, _: Demand) {}
        fn set_clients(&self, _: u16) {}
        fn shutdown(&self) {}
    }

    struct Rig {
        saves: Saves,
        steps: Receiver<Step>,
        wanted: link::Shared,
        socket: PathBuf,
        dir: tempfile::TempDir,
    }

    impl Rig {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            fs::set_permissions(dir.path(), Permissions::from_mode(0o700)).unwrap();
            let socket = dir.path().join("daemon.sock");
            let file = dir.path().join("mine.toml");
            let mut config = Config::default();
            config.daemon = following(&file, UnixMillis::now());
            config.file = Some(file);
            let wanted = Arc::new(Mutex::new(link::Wanted {
                socket: socket.clone(),
                daemon: config.daemon.clone(),
                path: config.path.clone(),
                demand: view(),
            }));
            let (tx, steps) = mpsc::channel();
            let saves = Saves::start(&config, Arc::clone(&wanted), move |step| {
                tx.send(step).is_ok()
            });
            Self {
                saves,
                steps,
                wanted,
                socket,
                dir,
            }
        }

        fn serve(&self, file: &str, engine: &Engine) -> JoinHandle<()> {
            self.serve_read_at(file, engine, UnixMillis::now())
        }

        fn serve_read_at(&self, file: &str, engine: &Engine, at: UnixMillis) -> JoinHandle<()> {
            let config = following(&self.dir.path().join(file), at);
            let bound = Bound::bind(&self.socket, config).unwrap();
            let engine = engine.clone();
            thread::spawn(move || bound.serve(engine).unwrap())
        }

        fn step(&mut self) -> Option<Saving> {
            let step = self.steps.recv_timeout(WAIT).expect("a save goes on");
            self.saves.step(step)
        }

        fn ended(&mut self) -> Saving {
            loop {
                if let Some(ended) = self.step() {
                    return ended;
                }
            }
        }

        fn save(&mut self, change: Change) -> Saving {
            assert_eq!(self.saves.save(change), Saving::Busy);
            self.ended()
        }

        fn text(&self) -> String {
            fs::read_to_string(self.dir.path().join("mine.toml")).unwrap()
        }

        fn link(&self) -> Receiver<link::Update> {
            let daemon = lock(&self.wanted).daemon.clone();
            let client = Client::connect_at(&self.socket, &daemon, None).unwrap();
            let watch = client.watch(view()).unwrap();
            let (tx, updates) = mpsc::channel();
            link::spawn(watch, Arc::clone(&self.wanted), move |update| {
                tx.send(update).is_ok()
            });
            updates
        }

        fn shut_down(&self, daemon: JoinHandle<()>) {
            let mut stream = UnixStream::connect(&self.socket).unwrap();
            stream
                .write_all(b"{\"v\":1,\"req\":{\"op\":\"shutdown\"}}\n")
                .unwrap();
            let _ = stream.read_to_end(&mut Vec::new());
            daemon.join().unwrap();
        }
    }

    fn following(file: &Path, read_at: UnixMillis) -> DaemonConfig {
        DaemonConfig::new(DaemonSettings::default(), Some(file), read_at)
    }

    fn view() -> ViewDemand {
        ViewDemand {
            focused: true,
            processes: ProcScope::SessionsOnly,
            usage_visible: false,
        }
    }

    fn every(seconds: u64) -> Change {
        Change::Interval(Duration::from_secs(seconds))
    }

    fn wait_until_up(updates: &Receiver<link::Update>) {
        let up = |update| matches!(update, link::Update::Up(_));
        while !up(updates.recv_timeout(WAIT).expect("it reconnects")) {}
    }

    fn why(saving: &Saving) -> &str {
        match saving {
            Saving::Failed(why) => why,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_saved_setting_is_done_once_the_daemon_has_it() {
        let mut rig = Rig::new();
        let engine = Engine::new(Duration::ZERO);
        let _daemon = rig.serve("mine.toml", &engine);
        assert_eq!(rig.save(every(2)), Saving::Done);
        assert_eq!(engine.taken(), [2]);
        assert_eq!(rig.save(Change::Theme(ThemeChoice::Paper)), Saving::Done);
        assert_eq!(engine.taken(), [2]);
        assert!(rig.text().contains("paper") && rig.text().contains("interval"));
    }

    #[test]
    fn a_setting_the_daemon_refuses_is_never_called_saved() {
        let mut rig = Rig::new();
        let engine = Engine::new(Duration::ZERO);
        let _daemon = rig.serve("other.toml", &engine);
        for seconds in [1, 2, 2] {
            assert!(why(&rig.save(every(seconds))).contains("follows another settings file"));
        }
        assert_eq!(rig.save(Change::Theme(ThemeChoice::Paper)), Saving::Done);
        assert_eq!(rig.step(), None, "told before");
        assert!(engine.taken().is_empty());
    }

    #[test]
    fn a_setting_saved_while_reconnecting_reaches_the_next_daemon() {
        let mut rig = Rig::new();
        let old = rig.serve("mine.toml", &Engine::new(Duration::ZERO));
        let updates = rig.link();
        rig.shut_down(old);
        assert_eq!(rig.saves.save(every(2)), Saving::Busy);
        assert_eq!(rig.step(), None, "written, and no daemon to tell");

        let next = Engine::new(Duration::ZERO);
        let _next = rig.serve_read_at("mine.toml", &next, UnixMillis(0));
        wait_until_up(&updates);
        assert_eq!(rig.saves.reconnected(), Some(Saving::Busy));
        assert_eq!(rig.ended(), Saving::Done);
        assert_eq!(next.taken(), [2]);
    }

    #[test]
    fn a_setting_saved_while_the_next_daemon_takes_its_first_sample_is_not_lost() {
        let mut rig = Rig::new();
        let old = rig.serve("mine.toml", &Engine::new(Duration::ZERO));
        let updates = rig.link();
        rig.shut_down(old);
        let next = Engine::new(Duration::from_secs(2));
        let _next = rig.serve("mine.toml", &next);
        thread::sleep(Duration::from_secs(1));
        assert_eq!(rig.save(every(2)), Saving::Done);
        wait_until_up(&updates);
        assert_eq!(next.taken(), [2]);
    }

    #[test]
    fn a_new_connection_opens_with_what_was_saved_last() {
        let mut rig = Rig::new();
        let old = rig.serve("mine.toml", &Engine::new(Duration::ZERO));
        let updates = rig.link();
        let next = Engine::new(Duration::ZERO);
        assert_eq!(rig.save(every(2)), Saving::Done);
        rig.shut_down(old);
        let _next = rig.serve_read_at("mine.toml", &next, UnixMillis(0));
        wait_until_up(&updates);
        assert_eq!(next.taken(), [2]);
    }

    #[test]
    fn a_daemon_that_read_the_file_too_early_is_told_after_the_reconnect() {
        let mut rig = Rig::new();
        let first = Engine::new(Duration::ZERO);
        let old = rig.serve("mine.toml", &first);
        assert_eq!(rig.save(every(2)), Saving::Done);
        rig.shut_down(old);
        let next = Engine::new(Duration::ZERO);
        let _next = rig.serve_read_at("mine.toml", &next, UnixMillis(0));
        assert_eq!(rig.saves.reconnected(), None);
        assert_eq!(rig.step(), None, "nothing new for the user");
        assert_eq!(next.taken(), [2]);
    }

    #[test]
    fn a_silent_daemon_holds_up_neither_the_screen_nor_the_next_choice() {
        let mut rig = Rig::new();
        let _silent = UnixListener::bind(&rig.socket).unwrap();
        let asked = Instant::now();
        rig.saves.save(every(2));
        rig.saves.save(Change::Theme(ThemeChoice::Paper));
        rig.saves.save(Change::Theme(ThemeChoice::Terminal));
        for _ in 0..3 {
            assert_eq!(rig.step(), None);
        }
        assert!(
            asked.elapsed() < Duration::from_secs(3),
            "{:?}",
            asked.elapsed()
        );
        assert_eq!(rig.saves.config.theme, ThemeChoice::Terminal);
        assert!(rig.text().contains("theme = \"terminal\""));
        let ended = rig.ended();
        assert!(
            why(&ended).contains("does not answer") && !why(&ended).contains("os error"),
            "{ended:?}"
        );
    }

    #[test]
    fn a_daemon_that_stays_away_does_not_keep_the_user_waiting() {
        let mut rig = Rig::new();
        assert!(why(&rig.save(every(2))).contains("cannot be reached"));
        let next = Engine::new(Duration::ZERO);
        let _next = rig.serve_read_at("mine.toml", &next, UnixMillis(0));
        assert_eq!(rig.saves.reconnected(), Some(Saving::Busy));
        assert_eq!(rig.ended(), Saving::Done);
        assert_eq!(next.taken(), [2]);
    }

    #[test]
    fn a_reconnect_does_not_turn_not_saved_into_saved() {
        let mut rig = Rig::new();
        let other = rig.serve("other.toml", &Engine::new(Duration::ZERO));
        assert!(why(&rig.save(every(2))).contains("follows another"));
        rig.saves.save(Change::IdleExit(Duration::ZERO));
        assert!(why(&rig.ended()).contains("Not saved"));
        rig.shut_down(other);
        let next = Engine::new(Duration::ZERO);
        let _next = rig.serve_read_at("mine.toml", &next, UnixMillis(0));
        assert_eq!(rig.saves.reconnected(), None);
        assert_eq!(
            rig.step(),
            None,
            "the user still reads why it was not saved"
        );
        assert_eq!(next.taken(), [2]);
    }

    #[test]
    fn a_late_answer_ends_an_older_silence() {
        let mut rig = Rig::new();
        let every_two = |mouse| {
            let mut next = rig.saves.config.clone();
            next.mouse = mouse;
            next.daemon.saved.settings.interval = Duration::from_secs(2);
            Ok(Box::new(next))
        };
        let (first, second, third) = (every_two(true), every_two(false), every_two(true));
        let saved = first.as_ref().unwrap().daemon.saved.clone();
        rig.saves.writing = 3;
        let saves = &mut rig.saves;
        assert_eq!(saves.step(Step::Wrote(every(2), first)), None);
        let silent = Err("silent".into());
        assert_eq!(saves.step(Step::Told(saved.clone(), silent)), None);
        assert_eq!(saves.step(Step::Wrote(Change::Mouse(false), second)), None);
        assert_eq!(saves.step(Step::Told(saved, Ok(()))), None);
        let ended = saves.step(Step::Wrote(Change::Mouse(true), third));
        assert_eq!(ended, Some(Saving::Done));
    }

    #[test]
    fn a_choice_that_was_not_written_is_told_even_if_a_later_one_was() {
        let mut rig = Rig::new();
        fs::write(rig.dir.path().join("mine.toml"), "").unwrap();
        rig.saves.save(Change::Interval(Duration::ZERO));
        rig.saves.save(Change::Mouse(false));
        assert!(why(&rig.ended()).contains("interval"));
        assert!(!rig.saves.config.mouse);
    }

    #[test]
    fn a_choice_that_was_written_at_the_second_try_did_not_fail() {
        let mut rig = Rig::new();
        rig.saves.save(Change::Interval(Duration::ZERO));
        rig.saves.save(Change::IdleExit(Duration::ZERO));
        let _daemon = rig.serve("mine.toml", &Engine::new(Duration::ZERO));
        rig.saves.save(every(2));
        let ended = rig.ended();
        assert!(why(&ended).contains("idle_exit") && !why(&ended).contains("interval"));
    }
}

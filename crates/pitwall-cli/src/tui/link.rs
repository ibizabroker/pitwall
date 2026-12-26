use std::io;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use pitwall_core::client::{Client, ClientError, DemandSender, Starter, Watch};
use pitwall_core::protocol::ViewDemand;
use pitwall_core::{DaemonConfig, Snapshot};

const FIRST_PAUSE: Duration = Duration::from_millis(250);
const LONGEST_PAUSE: Duration = Duration::from_secs(4);
const GIVE_UP: Duration = Duration::from_secs(30);
const LET_OTHERS_START: Duration = Duration::from_secs(2);
const MOST_WAITING: usize = 8;
const ROOM_WAIT: Duration = Duration::from_secs(1);

#[derive(Clone)]
pub struct Waiting(Arc<Mutex<Option<Box<Snapshot>>>>);

impl Waiting {
    fn lock(&self) -> MutexGuard<'_, Option<Box<Snapshot>>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn take(&self) -> Option<Box<Snapshot>> {
        self.lock().take()
    }
}

#[derive(Default)]
struct Queue {
    waiting: Vec<Waiting>,
    stuck: bool,
    cut: bool,
}

impl Queue {
    fn has_room(&mut self) -> bool {
        let asked = Instant::now();
        loop {
            self.waiting.retain(|waiting| waiting.lock().is_some());
            if self.waiting.len() < MOST_WAITING {
                self.stuck = false;
                return true;
            }
            if self.stuck || asked.elapsed() > ROOM_WAIT {
                self.stuck = true;
                return false;
            }
            thread::sleep(Duration::from_millis(5));
        }
    }

    fn put(&mut self, snapshot: Snapshot) -> Option<Waiting> {
        if !self.has_room()
            && let Some(last) = self.waiting.last()
        {
            let mut last = last.lock();
            if last.take().is_some() && !self.cut {
                *last = Some(Box::new(snapshot));
                return None;
            }
        }
        self.cut = false;
        let waiting = Waiting(Arc::new(Mutex::new(Some(Box::new(snapshot)))));
        self.waiting.push(waiting.clone());
        Some(waiting)
    }
}

pub struct Wanted {
    pub socket: PathBuf,
    pub daemon: DaemonConfig,
    pub path: Option<PathBuf>,
    pub demand: ViewDemand,
}

pub type Shared = Arc<Mutex<Wanted>>;

pub enum Update {
    Snapshot(Waiting),
    Down,
    Up(DemandSender),
    Lost(ClientError),
}

pub fn again<T>(
    mut connect: impl FnMut(Duration) -> Result<T, ClientError>,
    mut pause: impl FnMut(Duration),
) -> Result<T, ClientError> {
    let (mut next, mut waited) = (FIRST_PAUSE, Duration::ZERO);
    loop {
        match connect(waited) {
            Err(ClientError::Io(_) | ClientError::NoDaemon) if waited < GIVE_UP => {
                pause(next);
                waited += next;
                next = (next * 2).min(LONGEST_PAUSE);
            }
            result => return result,
        }
    }
}

fn open(wanted: &Shared, waited: Duration) -> Result<Watch, ClientError> {
    let (socket, daemon, path, demand) = {
        let wanted = wanted.lock().unwrap_or_else(PoisonError::into_inner);
        (
            wanted.socket.clone(),
            wanted.daemon.clone(),
            wanted.path.clone(),
            wanted.demand,
        )
    };
    if waited >= LET_OTHERS_START {
        return Client::connect_at(&socket, &daemon, path.as_deref())?.watch(demand);
    }
    let none: Starter = Arc::new(|| Err(io::ErrorKind::NotFound.into()));
    Client::connect_with(&socket, &daemon, none)?.watch(demand)
}

pub fn spawn(mut watch: Watch, wanted: Shared, send: impl Fn(Update) -> bool + Send + 'static) {
    thread::spawn(move || {
        let mut queue = Queue::default();
        loop {
            while let Ok(snapshot) = watch.recv() {
                if let Some(waiting) = queue.put(snapshot)
                    && !send(Update::Snapshot(waiting))
                {
                    return;
                }
            }
            queue.cut = true;
            if !send(Update::Down) {
                return;
            }
            let sender = again(|waited| open(&wanted, waited), thread::sleep)
                .and_then(|watch| Ok((watch.demand_sender()?, watch)));
            match sender {
                Ok((sender, next)) => {
                    watch = next;
                    if !send(Update::Up(sender)) {
                        return;
                    }
                }
                Err(err) => {
                    send(Update::Lost(err));
                    return;
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use std::fs::{self, Permissions};
    use std::io::Write;
    use std::iter;
    use std::ops::RangeInclusive;
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::UnixStream;
    use std::path::Path;
    use std::sync::mpsc::{self, Receiver};
    use std::thread::JoinHandle;

    use pitwall_core::DaemonSettings;
    use pitwall_core::collector::Demand;
    use pitwall_core::daemon::{Bound, Source};
    use pitwall_core::snapshot::ProcScope;
    use pitwall_core::units::UnixMillis;

    use super::*;
    use crate::tui::screens::testing::fixture;

    fn gone() -> ClientError {
        ClientError::Io(io::Error::from(io::ErrorKind::ConnectionRefused))
    }

    #[derive(Clone)]
    struct Burst(RangeInclusive<u64>);

    impl Burst {
        fn snapshot(&self, seq: u64) -> Arc<Snapshot> {
            let mut snapshot = fixture();
            snapshot.seq = seq;
            Arc::new(snapshot)
        }

        fn serve(self, socket: &Path) -> JoinHandle<()> {
            let bound = Bound::bind(socket, settings()).unwrap();
            thread::spawn(move || bound.serve(self).unwrap())
        }
    }

    impl Source for Burst {
        fn latest(&self, _: ProcScope) -> Arc<Snapshot> {
            self.snapshot(*self.0.start())
        }

        fn wait_newer(&self, after: u64, _: ProcScope, most: Duration) -> Option<Arc<Snapshot>> {
            let next = (after + 1).max(*self.0.start());
            if next > *self.0.end() {
                thread::sleep(most);
                return None;
            }
            Some(self.snapshot(next))
        }

        fn configure(&self, _: DaemonSettings) {}
        fn set_demand(&self, _: Demand) {}
        fn set_clients(&self, _: u16) {}
        fn shutdown(&self) {}
    }

    fn settings() -> DaemonConfig {
        DaemonConfig::new(DaemonSettings::default(), None, UnixMillis(0))
    }

    fn follow(socket: &Path) -> Receiver<Update> {
        let demand = ViewDemand {
            focused: true,
            processes: ProcScope::SessionsOnly,
            usage_visible: false,
        };
        let client = Client::connect_at(socket, &settings(), None).unwrap();
        let wanted = Arc::new(Mutex::new(Wanted {
            socket: socket.into(),
            daemon: settings(),
            path: None,
            demand,
        }));
        let (tx, updates) = mpsc::channel();
        spawn(client.watch(demand).unwrap(), wanted, move |update| {
            tx.send(update).is_ok()
        });
        updates
    }

    fn folder() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        fs::set_permissions(dir.path(), Permissions::from_mode(0o700)).unwrap();
        dir
    }

    type Read = Vec<Result<u64, &'static str>>;

    fn read_after(pause: Duration, updates: &Receiver<Update>, last: u64) -> Read {
        thread::sleep(pause);
        let held: Vec<Update> = updates.try_iter().collect();
        let mut read = Vec::new();
        let more = iter::from_fn(|| updates.recv_timeout(Duration::from_secs(10)).ok());
        for update in held.into_iter().chain(more) {
            read.push(match update {
                Update::Snapshot(waiting) => match waiting.take() {
                    Some(snapshot) => Ok(snapshot.seq),
                    None => continue,
                },
                Update::Down => Err("down"),
                Update::Up(_) => Err("up"),
                Update::Lost(err) => panic!("{err}"),
            });
            if read.last() == Some(&Ok(last)) {
                return read;
            }
        }
        panic!("{last} never came: {read:?}");
    }

    #[test]
    fn a_burst_arrives_whole() {
        let dir = folder();
        let socket = dir.path().join("daemon.sock");
        let _daemon = Burst(1..=40).serve(&socket);
        let read = read_after(Duration::from_millis(200), &follow(&socket), 40);
        assert!(read.into_iter().eq((1..=40).map(Ok)));
    }

    const STALL: Duration = Duration::from_millis(2500);

    #[test]
    fn a_screen_that_stood_still_shows_the_last_snapshot_of_a_daemon_gone_quiet() {
        let dir = folder();
        let socket = dir.path().join("daemon.sock");
        let _daemon = Burst(1..=40).serve(&socket);
        let read = read_after(STALL, &follow(&socket), 40);
        assert!(read.is_sorted_by(|a, b| a < b), "{read:?}");
        assert!(read.len() <= MOST_WAITING, "{read:?}");
    }

    #[test]
    fn a_reconnect_stays_between_the_snapshots_of_the_two_daemons() {
        let dir = folder();
        let socket = dir.path().join("daemon.sock");
        let old = Burst(1..=20).serve(&socket);
        let updates = follow(&socket);
        thread::sleep(STALL);
        let mut asking = UnixStream::connect(&socket).unwrap();
        let shutdown = b"{\"v\":1,\"req\":{\"op\":\"shutdown\"}}\n";
        asking.write_all(shutdown).unwrap();
        old.join().unwrap();
        let _next = Burst(101..=120).serve(&socket);
        let read = read_after(STALL, &updates, 120);
        let news: Vec<_> = read.iter().filter(|update| update.is_err()).collect();
        assert_eq!(news, [&Err("down"), &Err("up")]);
        let (before, after) = read.split_at(read.iter().position(Result::is_err).unwrap());
        assert!(before.iter().all(|seq| *seq <= Ok(20)), "{read:?}");
        assert!(after[2..].iter().all(|seq| *seq > Ok(100)), "{read:?}");
        assert!(read.len() <= MOST_WAITING + 2, "{read:?}");
    }

    #[test]
    fn each_try_is_told_how_long_it_has_been_so_the_first_ones_can_hold_back() {
        let mut seen = Vec::new();
        let _ = again::<()>(
            |waited| {
                seen.push(waited >= LET_OTHERS_START);
                if seen.len() < 6 {
                    Err(gone())
                } else {
                    Err(ClientError::BadReply(String::new()))
                }
            },
            |_| {},
        );
        assert_eq!(seen, [false, false, false, false, true, true]);
    }

    #[test]
    fn it_gives_up_after_half_a_minute_of_silence_with_the_last_error() {
        let mut waited = Duration::ZERO;
        let never = again::<()>(|_| Err(ClientError::NoDaemon), |pause| waited += pause);
        assert!(matches!(never, Err(ClientError::NoDaemon)));
        assert!(
            (GIVE_UP..GIVE_UP + LONGEST_PAUSE).contains(&waited),
            "{waited:?}"
        );
    }

    #[test]
    fn a_daemon_that_refuses_is_not_asked_twice() {
        let mut tries = 0;
        let refused = again::<()>(
            |_| {
                tries += 1;
                Err(ClientError::BadReply("schema 9".into()))
            },
            |_| panic!("no pause before giving up"),
        );
        assert!(matches!(refused, Err(ClientError::BadReply(_))));
        assert_eq!(tries, 1);
    }
}

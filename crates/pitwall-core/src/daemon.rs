use std::collections::HashMap;
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufReader, Read, Seek, Write};
use std::net::Shutdown;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::Value;
use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};

use crate::collector::{Attention, Demand};
use crate::history::{self, Store};
use crate::kill;
use crate::protocol::{self, Envelope, PROTOCOL, ProtoError, Reply, Request, Response, ViewDemand};
use crate::scheduler::{Engine, EngineHandle};
use crate::settings::{DaemonConfig, DaemonSettings, SavedSettings};
use crate::snapshot::{ProcScope, SCHEMA, Snapshot};
use crate::units::{Pid, UnixMillis};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub(crate) const REPLY_WAIT: Duration = Duration::from_secs(5);
const FIRST_SNAPSHOT_WAIT: Duration = Duration::from_secs(4);
const NOT_READY: &str = "no snapshot yet: the first sample is still running, try again";
const WRITE_TIMEOUT: Duration = Duration::from_secs(5);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
const WATCH_TICK: Duration = Duration::from_secs(1);
const LOCK_WAIT: Duration = Duration::from_secs(1);
const ENGINE_WAIT: Duration = REPLY_WAIT.saturating_sub(Duration::from_secs(1));

#[derive(Debug)]
pub enum DaemonError {
    AlreadyRunning,
    UnsafeSocketDir,
    Io(io::Error),
}

impl fmt::Display for DaemonError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::AlreadyRunning => f.write_str("another pitwall daemon is already running"),
            Self::UnsafeSocketDir => {
                f.write_str("the socket directory must be a directory of this user with mode 0700")
            }
            Self::Io(err) => write!(f, "{err}"),
        }
    }
}

impl std::error::Error for DaemonError {}

impl From<io::Error> for DaemonError {
    fn from(err: io::Error) -> Self {
        Self::Io(err)
    }
}

pub trait Source: Send + Sync + 'static {
    fn latest(&self, scope: ProcScope) -> Arc<Snapshot>;
    fn wait_newer(&self, after: u64, scope: ProcScope, timeout: Duration) -> Option<Arc<Snapshot>>;
    fn set_demand(&self, demand: Demand);
    fn configure(&self, settings: DaemonSettings);
    fn set_clients(&self, clients: u16);
    fn shutdown(&self);
}

impl Source for EngineHandle {
    fn latest(&self, scope: ProcScope) -> Arc<Snapshot> {
        EngineHandle::latest(self, scope)
    }

    fn wait_newer(&self, after: u64, scope: ProcScope, timeout: Duration) -> Option<Arc<Snapshot>> {
        EngineHandle::wait_newer(self, after, scope, timeout)
    }

    fn set_demand(&self, demand: Demand) {
        EngineHandle::set_demand(self, demand);
    }

    fn configure(&self, settings: DaemonSettings) {
        EngineHandle::configure(self, settings);
    }

    fn set_clients(&self, clients: u16) {
        EngineHandle::set_clients(self, clients);
    }

    fn shutdown(&self) {
        let engine = self.clone();
        let (done, stopped) = mpsc::channel();
        thread::spawn(move || {
            EngineHandle::shutdown(&engine);
            let _ = done.send(());
        });
        if stopped.recv_timeout(ENGINE_WAIT).is_err() {
            eprintln!("pitwall: a reading took too long, so the last save was skipped");
        }
    }
}

pub fn run(config: DaemonConfig) -> Result<(), DaemonError> {
    let settings = config.settings.clone();
    let bound = Bound::bind(&protocol::socket_path(), config)?;
    bound.stop_on_signals()?;
    let store = history::state_dir().and_then(|dir| {
        Store::open(&dir, UnixMillis::now())
            .inspect_err(|err| eprintln!("pitwall: history is off: {err}"))
            .ok()
    });
    bound.serve(Engine::start(settings, store))
}

pub struct Bound {
    listener: UnixListener,
    path: PathBuf,
    socket: FileId,
    lock: File,
    config: DaemonConfig,
    stopping: Arc<AtomicBool>,
    wake_rx: UnixStream,
    wake_tx: UnixStream,
}

impl Bound {
    pub fn bind(path: &Path, config: DaemonConfig) -> Result<Bound, DaemonError> {
        let dir = path.parent().ok_or(DaemonError::UnsafeSocketDir)?;
        ensure_private_dir(dir)?;
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(dir.join("daemon.pid"))?;
        let deadline = Instant::now() + LOCK_WAIT;
        loop {
            match lock.try_lock() {
                Ok(()) => break,
                Err(fs::TryLockError::WouldBlock) if Instant::now() < deadline => {
                    thread::sleep(Duration::from_millis(20));
                }
                Err(fs::TryLockError::WouldBlock) => return Err(DaemonError::AlreadyRunning),
                Err(fs::TryLockError::Error(err)) => return Err(err.into()),
            }
        }
        match fs::symlink_metadata(path) {
            Ok(meta) if meta.file_type().is_socket() => fs::remove_file(path)?,
            Ok(_) => {
                return Err(DaemonError::Io(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    format!("{} exists and is not a socket", path.display()),
                )));
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => return Err(err.into()),
        }
        let listener = UnixListener::bind(path)?;
        let socket = file_id(path)?;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
        write_pid_file(&lock, &config)?;
        let (wake_rx, wake_tx) = UnixStream::pair()?;
        wake_rx.set_nonblocking(true)?;
        wake_tx.set_nonblocking(true)?;
        Ok(Bound {
            listener,
            path: path.to_path_buf(),
            socket,
            lock,
            config,
            stopping: Arc::new(AtomicBool::new(false)),
            wake_rx,
            wake_tx,
        })
    }

    fn stop_on_signals(&self) -> io::Result<()> {
        for signal in [SIGTERM, SIGINT, SIGHUP] {
            if signal != SIGTERM && ignored(signal)? {
                continue;
            }
            signal_hook::flag::register(signal, Arc::clone(&self.stopping))?;
            signal_hook::low_level::pipe::register(signal, self.wake_tx.try_clone()?)?;
        }
        Ok(())
    }

    pub fn serve<S: Source>(self, source: S) -> Result<(), DaemonError> {
        let Bound {
            listener,
            path,
            socket,
            lock,
            config,
            stopping,
            wake_rx,
            wake_tx,
        } = self;
        listener.set_nonblocking(true)?;
        let shared = Arc::new(Shared {
            source,
            config: Mutex::new(config),
            lock,
            state: Mutex::new(State {
                next_id: 0,
                conns: HashMap::new(),
                watchers: HashMap::new(),
                last_activity: Instant::now(),
                last_get: None,
                demand: Demand::default(),
            }),
            cache: Mutex::new([None, None]),
            sigkills: Mutex::new(Vec::new()),
            stopping,
            wake: wake_tx,
            finished: (Mutex::new(false), Condvar::new()),
        });

        let result = shared.accept_loop(&listener, &wake_rx);

        shared.stopping.store(true, Ordering::SeqCst);
        shared.source.shutdown();
        let removed = remove_own(&path, socket);
        drop(listener);
        let unlocked = shared.release_pid_file();
        for conn in shared.state().conns.values() {
            let _ = conn.shutdown(Shutdown::Both);
        }
        *lock_ignoring_poison(&shared.finished.0) = true;
        shared.finished.1.notify_all();
        for sigkill in lock_ignoring_poison(&shared.sigkills).drain(..) {
            let _ = sigkill.join();
        }
        result?;
        unlocked?;
        match removed {
            Err(err) if err.kind() != io::ErrorKind::NotFound => Err(err.into()),
            _ => Ok(()),
        }
    }
}

type FileId = (u64, u64);

fn file_id(path: &Path) -> io::Result<FileId> {
    fs::symlink_metadata(path).map(|meta| (meta.dev(), meta.ino()))
}

fn remove_own(path: &Path, socket: FileId) -> io::Result<()> {
    if file_id(path)? == socket {
        fs::remove_file(path)?;
    }
    Ok(())
}

fn ignored(signal: libc::c_int) -> io::Result<bool> {
    let mut now: libc::sigaction = unsafe { std::mem::zeroed() };
    if unsafe { libc::sigaction(signal, std::ptr::null(), &mut now) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(now.sa_sigaction == libc::SIG_IGN)
}

fn write_pid_file(mut file: &File, settings: &DaemonSettings) -> io::Result<()> {
    file.set_len(0)?;
    file.rewind()?;
    let hash = settings.config_hash();
    writeln!(file, "{}\n{hash}", std::process::id())
}

pub(crate) fn running_settings_hash(dir: &Path) -> Option<u64> {
    let text = fs::read_to_string(dir.join("daemon.pid")).ok()?;
    text.lines().nth(1)?.trim().parse().ok()
}

pub(crate) fn ensure_private_dir(dir: &Path) -> Result<(), DaemonError> {
    match fs::symlink_metadata(dir) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(dir)?;
        }
        Err(err) => return Err(err.into()),
        Ok(_) => {}
    }
    if !protocol::is_private_dir(&fs::symlink_metadata(dir)?, protocol::own_uid()) {
        return Err(DaemonError::UnsafeSocketDir);
    }
    Ok(())
}

struct Shared<S> {
    source: S,
    config: Mutex<DaemonConfig>,
    lock: File,
    state: Mutex<State>,
    cache: Mutex<[Option<Encoded>; 2]>,
    sigkills: Mutex<Vec<thread::JoinHandle<()>>>,
    stopping: Arc<AtomicBool>,
    wake: UnixStream,
    finished: (Mutex<bool>, Condvar),
}

struct Encoded {
    seq: u64,
    line: Arc<[u8]>,
}

struct State {
    next_id: u64,
    conns: HashMap<u64, UnixStream>,
    watchers: HashMap<u64, ViewDemand>,
    last_activity: Instant,
    last_get: Option<(Instant, ProcScope)>,
    demand: Demand,
}

fn lock_ignoring_poison<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl<S: Source> Shared<S> {
    fn state(&self) -> MutexGuard<'_, State> {
        lock_ignoring_poison(&self.state)
    }

    fn idle_exit(&self) -> Duration {
        lock_ignoring_poison(&self.config).idle_exit
    }

    fn configure(&self, next: SavedSettings) -> Response {
        let interval = next.settings.interval;
        if interval.is_zero() || interval > DaemonSettings::LONGEST {
            return bad_request("the interval must be more than zero and at most 24h");
        }
        let mut config = lock_ignoring_poison(&self.config);
        if next.file != config.saved.file {
            return bad_request("this daemon follows another config file");
        }
        let read_at = config.saved.read_at;
        let stale = next.read_at < read_at && read_at <= UnixMillis::now();
        if stale || self.stopping.load(Ordering::SeqCst) {
            return Response::Configured;
        }
        let changed = next.settings != config.saved.settings;
        config.adopt(next);
        if !changed {
            return Response::Configured;
        }
        self.source.configure(config.settings.clone());
        if let Err(err) = write_pid_file(&self.lock, &config) {
            eprintln!("pitwall: daemon.pid: {err}");
        }
        drop(config);
        *lock_ignoring_poison(&self.cache) = [None, None];
        Response::Configured
    }

    fn release_pid_file(&self) -> io::Result<()> {
        let _config = lock_ignoring_poison(&self.config);
        self.lock.unlock()
    }

    fn wake(&self) {
        let _ = (&self.wake).write(&[1]);
    }

    fn accept_loop(self: &Arc<Self>, listener: &UnixListener, wake: &UnixStream) -> io::Result<()> {
        loop {
            if self.stopping.load(Ordering::SeqCst) {
                return Ok(());
            }
            let timeout = {
                let state = self.state();
                if state.conns.is_empty() {
                    let left = self
                        .idle_exit()
                        .saturating_sub(state.last_activity.elapsed());
                    if left.is_zero() {
                        return Ok(());
                    }
                    Some(left)
                } else {
                    None
                }
            };
            wait_readable(&[listener.as_raw_fd(), wake.as_raw_fd()], timeout)?;
            let mut drain = [0; 64];
            while matches!((&*wake).read(&mut drain), Ok(n) if n > 0) {}
            loop {
                match listener.accept() {
                    Ok((stream, _)) => self.admit(stream),
                    Err(err) if err.kind() == io::ErrorKind::WouldBlock => break,
                    Err(err) if err.kind() == io::ErrorKind::Interrupted => {}
                    Err(err) if err.kind() == io::ErrorKind::ConnectionAborted => {}
                    Err(err) => return Err(err),
                }
            }
        }
    }

    fn admit(self: &Arc<Self>, stream: UnixStream) {
        if !same_user(&stream) {
            return;
        }
        let Ok(handle) = stream.try_clone() else {
            return;
        };
        if stream.set_nonblocking(false).is_err()
            || stream.set_read_timeout(Some(REQUEST_TIMEOUT)).is_err()
            || stream.set_write_timeout(Some(WRITE_TIMEOUT)).is_err()
        {
            return;
        }
        let id = {
            let mut state = self.state();
            let id = state.next_id;
            state.next_id += 1;
            state.conns.insert(id, handle);
            state.last_activity = Instant::now();
            self.count_clients(&state);
            id
        };
        let shared = Arc::clone(self);
        let spawned = thread::Builder::new()
            .name("pitwall-conn".into())
            .spawn(move || {
                shared.serve_conn(id, stream);
                shared.leave(id);
            });
        if spawned.is_err() {
            self.leave(id);
        }
    }

    fn count_clients(&self, state: &State) {
        let clients = u16::try_from(state.conns.len()).unwrap_or(u16::MAX);
        self.source.set_clients(clients);
    }

    fn leave(&self, id: u64) {
        let mut state = self.state();
        state.conns.remove(&id);
        state.watchers.remove(&id);
        state.last_activity = Instant::now();
        self.count_clients(&state);
        self.update_demand(&mut state);
        drop(state);
        self.wake();
    }

    fn update_demand(&self, state: &mut State) {
        let recent_get = state
            .last_get
            .filter(|(at, _)| at.elapsed() < self.idle_exit())
            .map(|(_, scope)| scope);
        let watchers = state.watchers.values();
        let attention = if watchers.clone().any(|w| w.focused) {
            Attention::Focused
        } else if !state.watchers.is_empty() {
            Attention::Unfocused
        } else if recent_get.is_some() {
            Attention::Polled
        } else {
            Attention::None
        };
        let demand = Demand {
            attention,
            processes: watchers
                .clone()
                .map(|w| w.processes)
                .chain(recent_get)
                .max()
                .unwrap_or_default(),
            usage_visible: watchers.clone().any(|w| w.usage_visible),
        };
        if demand != state.demand {
            state.demand = demand;
            self.source.set_demand(demand);
        }
    }

    fn serve_conn(self: &Arc<Self>, id: u64, stream: UnixStream) {
        let Ok(read_half) = stream.try_clone() else {
            return;
        };
        let mut reader = BufReader::new(read_half);
        let mut writer = stream;
        let req = match read_request(&mut reader) {
            Ok(Some(req)) => req,
            Ok(None) => return,
            Err(error) => {
                let _ = send(&mut writer, Response::Error { error });
                return;
            }
        };
        match req {
            Request::Get { scope } => {
                {
                    let mut state = self.state();
                    state.last_get = Some((Instant::now(), scope));
                    self.update_demand(&mut state);
                }
                let Some(snapshot) = self.first_snapshot(scope) else {
                    let _ = send(&mut writer, bad_request(NOT_READY));
                    return;
                };
                if let Ok(bytes) = self.encoded(snapshot, scope) {
                    let _ = writer.write_all(&bytes);
                }
            }
            Request::Watch { demand } => self.watch(id, writer, reader, demand),
            Request::Kill {
                targets,
                tree,
                allow_agent,
            } => {
                let Some(snapshot) = self.first_snapshot(ProcScope::All) else {
                    let _ = send(&mut writer, bad_request(NOT_READY));
                    return;
                };
                if hung_up(&writer) {
                    return;
                }
                let spare: Vec<Pid> = peer(&writer).map(|p| Pid(p.pid)).into_iter().collect();
                let body = match kill::kill(&snapshot, &targets, tree, allow_agent, &spare) {
                    Ok(kill::Signaled { killed, sigkill }) => {
                        let mut pending = lock_ignoring_poison(&self.sigkills);
                        pending.retain(|handle| !handle.is_finished());
                        pending.push(sigkill);
                        Response::Killed {
                            signaled: killed.signaled,
                            stale: killed.stale,
                        }
                    }
                    Err(error) => Response::Error { error },
                };
                let _ = send(&mut writer, body);
            }
            Request::Configure { saved } => {
                let _ = send(&mut writer, self.configure(saved));
            }
            Request::Shutdown => {
                self.stopping.store(true, Ordering::SeqCst);
                self.wake();
                let (done, cond) = &self.finished;
                let guard = lock_ignoring_poison(done);
                let _ = cond.wait_timeout_while(guard, REPLY_WAIT, |done| !*done);
            }
            Request::SetDemand { .. } => {
                let _ = send(&mut writer, bad_request("set_demand needs a watch first"));
            }
        }
    }

    fn watch(
        self: &Arc<Self>,
        id: u64,
        writer: UnixStream,
        mut reader: BufReader<UnixStream>,
        demand: ViewDemand,
    ) {
        if reader.get_ref().set_read_timeout(None).is_err() {
            return;
        }
        {
            let mut state = self.state();
            state.watchers.insert(id, demand);
            self.update_demand(&mut state);
        }
        let writer = Arc::new(Mutex::new(writer));
        let closed = Arc::new(AtomicBool::new(false));
        let publisher = {
            let shared = Arc::clone(self);
            let writer = Arc::clone(&writer);
            let closed = Arc::clone(&closed);
            thread::Builder::new()
                .name("pitwall-watch".into())
                .spawn(move || shared.publish_to(id, &writer, &closed))
        };
        let Ok(publisher) = publisher else {
            return;
        };

        loop {
            match read_request(&mut reader) {
                Ok(Some(Request::SetDemand { demand })) => {
                    let mut state = self.state();
                    state.watchers.insert(id, demand);
                    self.update_demand(&mut state);
                }
                Ok(None) => break,
                Ok(Some(_)) => {
                    let mut writer = lock_ignoring_poison(&writer);
                    let _ = send(
                        &mut *writer,
                        bad_request("only set_demand may follow watch"),
                    );
                    break;
                }
                Err(error) => {
                    let mut writer = lock_ignoring_poison(&writer);
                    let _ = send(&mut *writer, Response::Error { error });
                    break;
                }
            }
        }
        closed.store(true, Ordering::SeqCst);
        let _ = reader.get_ref().shutdown(Shutdown::Both);
        let _ = publisher.join();
    }

    fn publish_to(&self, id: u64, writer: &Mutex<UnixStream>, closed: &AtomicBool) {
        let mut seq = 0;
        while !closed.load(Ordering::SeqCst) && !self.stopping.load(Ordering::SeqCst) {
            let Some(scope) = self.state().watchers.get(&id).map(|w| w.processes) else {
                break;
            };
            let next = if seq == 0 {
                self.first_snapshot(scope)
            } else {
                self.source.wait_newer(seq, scope, WATCH_TICK)
            };
            let Some(mut snapshot) = next else {
                continue;
            };
            let Some(now) = self.state().watchers.get(&id).map(|w| w.processes) else {
                break;
            };
            if now != scope {
                snapshot = self.source.latest(now);
            }
            seq = snapshot.seq;
            let written = self
                .encoded(snapshot, now)
                .and_then(|bytes| lock_ignoring_poison(writer).write_all(&bytes));
            if written.is_err() {
                break;
            }
        }
        let _ = lock_ignoring_poison(writer).shutdown(Shutdown::Both);
    }

    fn first_snapshot(&self, scope: ProcScope) -> Option<Arc<Snapshot>> {
        let latest = self.source.latest(scope);
        if latest.seq > 0 {
            return Some(latest);
        }
        self.source.wait_newer(0, scope, FIRST_SNAPSHOT_WAIT)
    }

    fn encoded(&self, snapshot: Arc<Snapshot>, scope: ProcScope) -> io::Result<Arc<[u8]>> {
        let slot = match scope {
            ProcScope::SessionsOnly => 0,
            ProcScope::All => 1,
        };
        let mut cache = lock_ignoring_poison(&self.cache);
        if let Some(cached) = &cache[slot]
            && cached.seq == snapshot.seq
        {
            return Ok(Arc::clone(&cached.line));
        }
        let seq = snapshot.seq;
        let mut stamped = Arc::unwrap_or_clone(snapshot);
        stamped.pitwall.config_hash = lock_ignoring_poison(&self.config)
            .saved
            .settings
            .config_hash();
        let mut line = Vec::with_capacity(64 * 1024);
        send(
            &mut line,
            Response::Snapshot {
                snapshot: Box::new(stamped),
            },
        )?;
        let bytes: Arc<[u8]> = line.into();
        cache[slot] = Some(Encoded {
            seq,
            line: Arc::clone(&bytes),
        });
        Ok(bytes)
    }
}

fn bad_request(detail: impl Into<String>) -> Response {
    Response::Error {
        error: ProtoError::BadRequest {
            detail: detail.into(),
        },
    }
}

fn send(writer: &mut impl Write, body: Response) -> io::Result<()> {
    protocol::write_msg(
        writer,
        &Reply {
            daemon_version: VERSION.to_owned(),
            schema: SCHEMA,
            body,
        },
    )
}

fn read_request(reader: &mut BufReader<UnixStream>) -> Result<Option<Request>, ProtoError> {
    let line: Value = match protocol::read_msg(reader) {
        Ok(Some(line)) => line,
        Ok(None) => return Ok(None),
        Err(err) if err.kind() == io::ErrorKind::InvalidData => {
            return Err(ProtoError::BadRequest {
                detail: err.to_string(),
            });
        }
        Err(_) => return Ok(None),
    };
    if line.get("v").and_then(Value::as_u64) != Some(u64::from(PROTOCOL)) {
        return Err(ProtoError::VersionMismatch { daemon: PROTOCOL });
    }
    serde_json::from_value::<Envelope>(line)
        .map(|envelope| Some(envelope.req))
        .map_err(|err| ProtoError::BadRequest {
            detail: err.to_string(),
        })
}

fn wait_readable(fds: &[libc::c_int], timeout: Option<Duration>) -> io::Result<()> {
    let mut polls: Vec<libc::pollfd> = fds
        .iter()
        .map(|&fd| libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        })
        .collect();
    let millis = timeout.map_or(-1, |t| {
        libc::c_int::try_from(t.as_millis().saturating_add(1)).unwrap_or(libc::c_int::MAX)
    });
    let ready = unsafe { libc::poll(polls.as_mut_ptr(), polls.len() as libc::nfds_t, millis) };
    if ready < 0 {
        let err = io::Error::last_os_error();
        if err.kind() != io::ErrorKind::Interrupted {
            return Err(err);
        }
    }
    Ok(())
}

pub(crate) fn same_user(stream: &UnixStream) -> bool {
    owner(stream).is_ok_and(|uid| uid == protocol::own_uid())
}

pub(crate) fn owner(stream: &UnixStream) -> io::Result<u32> {
    Ok(peer(stream)?.uid)
}

fn hung_up(stream: &UnixStream) -> bool {
    let mut byte = 0u8;
    let flags = libc::MSG_PEEK | libc::MSG_DONTWAIT;
    unsafe { libc::recv(stream.as_raw_fd(), (&raw mut byte).cast(), 1, flags) == 0 }
}

struct Peer {
    uid: u32,
    pid: u32,
}

#[cfg(target_os = "macos")]
fn peer(stream: &UnixStream) -> io::Result<Peer> {
    let mut uid = 0;
    let mut gid = 0;
    if unsafe { libc::getpeereid(stream.as_raw_fd(), &mut uid, &mut gid) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let mut pid: libc::pid_t = 0;
    let mut len = std::mem::size_of::<libc::pid_t>() as libc::socklen_t;
    let status = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_LOCAL,
            libc::LOCAL_PEERPID,
            (&raw mut pid).cast(),
            &mut len,
        )
    };
    if status != 0 {
        return Err(io::Error::last_os_error());
    }
    let pid = u32::try_from(pid).map_err(io::Error::other)?;
    Ok(Peer { uid, pid })
}

#[cfg(target_os = "linux")]
fn peer(stream: &UnixStream) -> io::Result<Peer> {
    let mut cred: libc::ucred = unsafe { std::mem::zeroed() };
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    let status = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&raw mut cred).cast(),
            &mut len,
        )
    };
    if status != 0 {
        return Err(io::Error::last_os_error());
    }
    let pid = u32::try_from(cred.pid).map_err(io::Error::other)?;
    Ok(Peer { uid: cred.uid, pid })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_peer_is_this_user_and_process() {
        let (a, _b) = UnixStream::pair().unwrap();
        let found = peer(&a).unwrap();
        assert_eq!(found.uid, protocol::own_uid());
        assert_eq!(found.pid, std::process::id());
    }
}

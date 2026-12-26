use std::cmp::Ordering;
use std::fmt;
use std::fs::OpenOptions;
use std::io::{self, BufReader, Read};
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};
use std::thread;
use std::time::{Duration, Instant};

use crate::daemon::{self, REPLY_WAIT, VERSION};
use crate::protocol::{self, Envelope, PROTOCOL, ProtoError, Reply, Request, Response, ViewDemand};
use crate::settings::{DaemonConfig, SavedSettings};
use crate::snapshot::{ProcKey, ProcScope, Snapshot};

const START_WAIT: Duration = Duration::from_secs(2);

#[derive(Debug)]
pub enum ClientError {
    Io(io::Error),
    NoDaemon,
    Refused(ProtoError),
    BadReply(String),
}

const REFUSED: &str = "pitwall's background helper refused the request";

impl fmt::Display for ClientError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(err) => write!(f, "{err}"),
            Self::NoDaemon => f.write_str("pitwall's background helper did not start"),
            Self::Refused(err) => {
                let why = match err {
                    ProtoError::BadRequest { detail } => detail,
                    ProtoError::VersionMismatch { .. } => "it is another version of pitwall",
                    ProtoError::AgentGuard => "that would stop an agent",
                    ProtoError::NotPermitted => "that is not allowed",
                    ProtoError::Unknown => "it gave no reason",
                };
                write!(f, "{REFUSED}: {why}")
            }
            Self::BadReply(detail) => write!(
                f,
                "unexpected reply from pitwall's background helper: {detail}"
            ),
        }
    }
}

impl std::error::Error for ClientError {}

impl From<io::Error> for ClientError {
    fn from(err: io::Error) -> Self {
        Self::Io(err)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Killed {
    pub signaled: Vec<ProcKey>,
    pub stale: Vec<ProcKey>,
}

pub type Starter = Arc<dyn Fn() -> io::Result<()> + Send + Sync>;

pub struct Client {
    stream: UnixStream,
    expect: Expect,
}

struct Expect {
    path: PathBuf,
    config: DaemonConfig,
    start: Starter,
}

impl Client {
    pub fn connect(config: &DaemonConfig, file: Option<&Path>) -> Result<Client, ClientError> {
        Self::connect_at(&protocol::socket_path(), config, file)
    }

    pub fn connect_at(
        path: &Path,
        config: &DaemonConfig,
        file: Option<&Path>,
    ) -> Result<Client, ClientError> {
        Self::connect_with(path, config, starter(path, config, file))
    }

    pub fn connect_with(
        path: &Path,
        config: &DaemonConfig,
        start: Starter,
    ) -> Result<Client, ClientError> {
        let expect = Expect {
            path: path.to_path_buf(),
            config: config.clone(),
            start,
        };
        let stream = expect.stream()?;
        Ok(Client { stream, expect })
    }

    pub fn configure(path: &Path, saved: &SavedSettings) -> Result<bool, ClientError> {
        let stream = match connect(path) {
            Err(err) if daemon_absent(&err) => return Ok(false),
            stream => stream?,
        };
        let request = Request::Configure {
            saved: saved.clone(),
        };
        match exchange(stream, &request)?.map(|reply| reply.body) {
            None => Ok(false),
            Some(Response::Configured) => Ok(true),
            Some(Response::Error { error }) => Err(ClientError::Refused(error)),
            Some(other) => Err(ClientError::BadReply(format!("{other:?}"))),
        }
    }

    pub fn restart(config: &DaemonConfig, file: Option<&Path>) -> Result<(), ClientError> {
        let path = protocol::socket_path();
        let start = starter(&path, config, file);
        let expect = Expect {
            path,
            config: config.clone(),
            start,
        };
        expect.replace()?;
        expect.stream()?;
        Ok(())
    }

    pub fn get(self, scope: ProcScope) -> Result<Snapshot, ClientError> {
        let expect = self.expect;
        let request = Request::Get { scope };
        let reply = match exchange(self.stream, &request)? {
            Some(reply) => reply,
            None => exchange(expect.stream()?, &request)?.ok_or_else(closed)?,
        };
        let (version, snapshot) = into_snapshot(reply)?;
        if !expect.is_outdated(&version) {
            expect.settle(&version, &snapshot);
            return Ok(snapshot);
        }
        expect.replace()?;
        let reply = exchange(expect.stream()?, &request)?.ok_or_else(closed)?;
        Ok(into_snapshot(reply)?.1)
    }

    pub fn watch(self, demand: ViewDemand) -> Result<Watch, ClientError> {
        let expect = self.expect;
        let (mut watch, version, first) = match Watch::begin(self.stream, demand) {
            Err(ClientError::Io(err)) if was_closed(&err) => {
                Watch::begin(expect.stream()?, demand)?
            }
            begun => begun?,
        };
        if !expect.is_outdated(&version) {
            expect.settle(&version, &first);
            watch.pending = Some(first);
            return Ok(watch);
        }
        drop(watch);
        expect.replace()?;
        let (mut watch, _, first) = Watch::begin(expect.stream()?, demand)?;
        watch.pending = Some(first);
        Ok(watch)
    }

    pub fn kill(
        self,
        targets: Vec<ProcKey>,
        tree: bool,
        allow_agent: bool,
    ) -> Result<Killed, ClientError> {
        let request = Request::Kill {
            targets,
            tree,
            allow_agent,
        };
        match exchange(self.stream, &request)?.ok_or_else(closed)?.body {
            Response::Killed { signaled, stale } => Ok(Killed { signaled, stale }),
            Response::Error { error } => Err(ClientError::Refused(error)),
            other => Err(ClientError::BadReply(format!("{other:?}"))),
        }
    }
}

impl Expect {
    fn stream(&self) -> Result<UnixStream, ClientError> {
        connect_or_start(&self.path, &self.start)
    }

    fn is_outdated(&self, version: &str) -> bool {
        compare_versions(version, VERSION) == Some(Ordering::Less)
    }

    fn settle(&self, version: &str, snapshot: &Snapshot) {
        let DaemonConfig { settings, saved } = &self.config;
        let agrees = snapshot.pitwall.config_hash == saved.settings.config_hash();
        let refused = !agrees
            && compare_versions(version, VERSION) == Some(Ordering::Equal)
            && Client::configure(&self.path, saved).is_err();
        let running = self.path.parent().and_then(daemon::running_settings_hash);
        let differs = running.is_some_and(|hash| hash != settings.config_hash());
        if refused || (differs && (agrees || *settings != saved.settings)) {
            warn_flags_ignored();
        }
    }

    fn replace(&self) -> Result<(), ClientError> {
        let mut stream = match connect(&self.path) {
            Ok(stream) => stream,
            Err(err) if daemon_absent(&err) => return Ok(()),
            Err(err) => return Err(err.into()),
        };
        stream.set_read_timeout(Some(REPLY_WAIT))?;
        protocol::write_msg(
            &mut stream,
            &Envelope {
                v: PROTOCOL,
                req: Request::Shutdown,
            },
        )?;
        let mut rest = Vec::new();
        match stream.read_to_end(&mut rest) {
            Err(err) if err.kind() != io::ErrorKind::ConnectionReset => Err(err.into()),
            _ => Ok(()),
        }
    }
}

pub struct Watch {
    reader: BufReader<UnixStream>,
    writer: UnixStream,
    pending: Option<Snapshot>,
}

impl Watch {
    fn open(stream: UnixStream, demand: ViewDemand) -> Result<Watch, ClientError> {
        let mut writer = stream.try_clone()?;
        protocol::write_msg(
            &mut writer,
            &Envelope {
                v: PROTOCOL,
                req: Request::Watch { demand },
            },
        )?;
        Ok(Watch {
            reader: BufReader::new(stream),
            writer,
            pending: None,
        })
    }

    fn begin(
        stream: UnixStream,
        demand: ViewDemand,
    ) -> Result<(Watch, String, Snapshot), ClientError> {
        let mut watch = Self::open(stream, demand)?;
        let (version, first) = watch.recv_reply()?;
        Ok((watch, version, first))
    }

    pub fn recv(&mut self) -> Result<Snapshot, ClientError> {
        match self.pending.take() {
            Some(snapshot) => Ok(snapshot),
            None => Ok(self.recv_reply()?.1),
        }
    }

    pub fn set_demand(&mut self, demand: ViewDemand) -> Result<(), ClientError> {
        send_demand(&self.writer, demand)
    }

    pub fn demand_sender(&self) -> Result<DemandSender, ClientError> {
        Ok(DemandSender {
            writer: self.writer.try_clone()?,
        })
    }

    fn recv_reply(&mut self) -> Result<(String, Snapshot), ClientError> {
        loop {
            let reply: Reply = protocol::read_msg(&mut self.reader)?.ok_or_else(closed)?;
            if reply.body == Response::Unknown {
                continue;
            }
            return into_snapshot(reply);
        }
    }
}

pub struct DemandSender {
    writer: UnixStream,
}

impl DemandSender {
    pub fn set(&self, demand: ViewDemand) -> Result<(), ClientError> {
        send_demand(&self.writer, demand)
    }
}

fn send_demand(mut writer: &UnixStream, demand: ViewDemand) -> Result<(), ClientError> {
    protocol::write_msg(
        &mut writer,
        &Envelope {
            v: PROTOCOL,
            req: Request::SetDemand { demand },
        },
    )?;
    Ok(())
}

fn closed() -> ClientError {
    ClientError::Io(io::Error::new(
        io::ErrorKind::UnexpectedEof,
        "pitwall's background helper closed the connection",
    ))
}

fn was_closed(err: &io::Error) -> bool {
    matches!(
        err.kind(),
        io::ErrorKind::UnexpectedEof
            | io::ErrorKind::ConnectionReset
            | io::ErrorKind::BrokenPipe
            | io::ErrorKind::NotConnected
    )
}

fn into_snapshot(reply: Reply) -> Result<(String, Snapshot), ClientError> {
    match reply.body {
        Response::Snapshot { snapshot } => Ok((reply.daemon_version, *snapshot)),
        Response::Error { error } => Err(ClientError::Refused(error)),
        other => Err(ClientError::BadReply(format!("{other:?}"))),
    }
}

fn exchange(mut stream: UnixStream, request: &Request) -> Result<Option<Reply>, ClientError> {
    match stream.set_read_timeout(Some(REPLY_WAIT)) {
        Err(err) if err.kind() == io::ErrorKind::InvalidInput => return Ok(None),
        set => set?,
    }
    let envelope = Envelope {
        v: PROTOCOL,
        req: request.clone(),
    };
    let reply = protocol::write_msg(&mut stream, &envelope)
        .and_then(|()| protocol::read_msg(&mut BufReader::new(stream)));
    match reply {
        Err(err) if was_closed(&err) => Ok(None),
        reply => Ok(reply?),
    }
}

fn connect(path: &Path) -> io::Result<UnixStream> {
    let stream = UnixStream::connect(path)?;
    let owner = daemon::owner(&stream).map_err(|_| io::ErrorKind::ConnectionRefused)?;
    if owner != protocol::own_uid() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("{} is served by another user", path.display()),
        ));
    }
    Ok(stream)
}

fn daemon_absent(err: &io::Error) -> bool {
    matches!(
        err.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
    )
}

fn warn_flags_ignored() {
    static WARNED: AtomicBool = AtomicBool::new(false);
    if !WARNED.swap(true, AtomicOrdering::Relaxed) {
        eprintln!(
            "pitwall: its background helper already runs with other settings, so these options are ignored (to use them: pitwall daemon --restart)"
        );
    }
}

fn starter(path: &Path, config: &DaemonConfig, file: Option<&Path>) -> Starter {
    let dir = path.parent().map(Path::to_path_buf).unwrap_or_default();
    let file = file.map(Path::to_path_buf);
    let args = daemon_args(config);
    Arc::new(move || spawn_daemon(&dir, file.as_deref(), &args))
}

fn daemon_args(config: &DaemonConfig) -> Vec<String> {
    let (settings, saved) = (&config.settings, &config.saved.settings);
    let mut args = Vec::new();
    if settings.thresholds != saved.thresholds {
        let levels: Vec<String> = settings
            .thresholds
            .iter()
            .filter_map(|threshold| threshold.percent())
            .map(|percent| format!("{}", percent.get()))
            .collect();
        let levels = if levels.is_empty() {
            "none".to_owned()
        } else {
            levels.join(",")
        };
        args.push(format!("--thresholds={levels}"));
    }
    if settings.interval != saved.interval {
        args.push(format!("--interval={}s", settings.interval.as_secs_f64()));
    }
    if settings.idle_exit != saved.idle_exit {
        args.push(format!("--idle-exit={}s", settings.idle_exit.as_secs_f64()));
    }
    if settings.live_checks != saved.live_checks {
        let on = settings.live_checks;
        args.push(
            if on {
                "--live-checks"
            } else {
                "--no-live-checks"
            }
            .to_owned(),
        );
    }
    args
}

fn connect_or_start(path: &Path, start: &Starter) -> Result<UnixStream, ClientError> {
    match connect(path) {
        Ok(stream) => return Ok(stream),
        Err(err) if daemon_absent(&err) => {}
        Err(err) => return Err(err.into()),
    }
    let dir = path.parent().ok_or(ClientError::NoDaemon)?;
    daemon::ensure_private_dir(dir).map_err(|err| ClientError::Io(io::Error::other(err)))?;
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(dir.join("daemon.lock"))?;
    lock.lock()?;
    match connect(path) {
        Ok(stream) => return Ok(stream),
        Err(err) if daemon_absent(&err) => {}
        Err(err) => return Err(err.into()),
    }
    start()?;
    let deadline = Instant::now() + START_WAIT;
    let mut pause = Duration::from_millis(5);
    loop {
        thread::sleep(pause);
        match connect(path) {
            Ok(stream) => return Ok(stream),
            Err(err) if daemon_absent(&err) && Instant::now() < deadline => {
                pause = (pause * 2).min(Duration::from_millis(100));
            }
            Err(err) if daemon_absent(&err) => return Err(ClientError::NoDaemon),
            Err(err) => return Err(err.into()),
        }
    }
}

fn spawn_daemon(dir: &Path, config: Option<&Path>, args: &[String]) -> io::Result<()> {
    let log = OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(dir.join("daemon.log"))?;
    let mut command = Command::new(std::env::current_exe()?);
    if let Some(config) = config {
        command.arg("--config").arg(config);
    }
    command
        .args(args)
        .arg("daemon")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(log);
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut child = command.spawn()?;
    thread::spawn(move || child.wait());
    Ok(())
}

fn compare_versions(a: &str, b: &str) -> Option<Ordering> {
    fn parse(version: &str) -> Option<[u64; 3]> {
        let core = version.split(['-', '+']).next()?;
        let mut parts = core.split('.').map(|part| part.parse().ok());
        let parsed = [parts.next()??, parts.next()??, parts.next()??];
        parts.next().is_none().then_some(parsed)
    }
    Some(parse(a)?.cmp(&parse(b)?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::DaemonSettings;
    use crate::snapshot::Threshold;
    use crate::units::UnixMillis;

    #[test]
    fn a_started_daemon_gets_a_flag_for_each_setting_that_is_not_the_files() {
        let from_file = DaemonConfig::new(DaemonSettings::default(), None, UnixMillis(0));
        assert!(daemon_args(&from_file).is_empty());

        let with_flags = |settings| DaemonConfig {
            settings,
            ..from_file.clone()
        };
        let settings = DaemonSettings {
            thresholds: vec![Threshold::P75, Threshold::P90],
            interval: Duration::from_millis(500),
            live_checks: false,
            idle_exit: Duration::from_secs(60),
        };
        assert_eq!(
            daemon_args(&with_flags(settings)),
            [
                "--thresholds=75,90",
                "--interval=0.5s",
                "--idle-exit=60s",
                "--no-live-checks"
            ]
        );
        let none = DaemonSettings {
            thresholds: Vec::new(),
            ..DaemonSettings::default()
        };
        assert_eq!(daemon_args(&with_flags(none)), ["--thresholds=none"]);
    }

    #[test]
    fn versions_compare_by_number_not_by_text() {
        assert_eq!(compare_versions("0.10.0", "0.9.3"), Some(Ordering::Greater));
        assert_eq!(compare_versions("1.2.3", "1.2.3"), Some(Ordering::Equal));
        assert_eq!(
            compare_versions("1.2.3-rc.1", "1.2.4"),
            Some(Ordering::Less)
        );
        assert_eq!(compare_versions("1.2", "1.2.0"), None);
        assert_eq!(compare_versions("dev", "1.0.0"), None);
    }
}

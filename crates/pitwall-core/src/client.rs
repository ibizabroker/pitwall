use std::fmt;
use std::io::{self, BufReader};
use std::os::unix::net::UnixStream;
use std::path::Path;

use crate::daemon::{self, REPLY_WAIT};
use crate::protocol::{self, Envelope, PROTOCOL, ProtoError, Reply, Request, Response, ViewDemand};
use crate::snapshot::{ProcKey, ProcScope, Snapshot};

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
            Self::NoDaemon => f.write_str("pitwall's background helper is not running"),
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

pub struct Client {
    stream: UnixStream,
}

impl Client {
    pub fn connect() -> Result<Client, ClientError> {
        Self::connect_at(&protocol::socket_path())
    }

    pub fn connect_at(path: &Path) -> Result<Client, ClientError> {
        match connect(path) {
            Ok(stream) => Ok(Client { stream }),
            Err(err) if daemon_absent(&err) => Err(ClientError::NoDaemon),
            Err(err) => Err(err.into()),
        }
    }

    pub fn get(self, scope: ProcScope) -> Result<Snapshot, ClientError> {
        into_snapshot(exchange(self.stream, Request::Get { scope })?)
    }

    pub fn watch(self, demand: ViewDemand) -> Result<Watch, ClientError> {
        Watch::begin(self.stream, demand)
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
        match exchange(self.stream, request)?.body {
            Response::Killed { signaled, stale } => Ok(Killed { signaled, stale }),
            Response::Error { error } => Err(ClientError::Refused(error)),
            other => Err(ClientError::BadReply(format!("{other:?}"))),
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

    fn begin(stream: UnixStream, demand: ViewDemand) -> Result<Watch, ClientError> {
        let mut watch = Self::open(stream, demand)?;
        watch.pending = Some(watch.recv_reply()?);
        Ok(watch)
    }

    pub fn recv(&mut self) -> Result<Snapshot, ClientError> {
        match self.pending.take() {
            Some(snapshot) => Ok(snapshot),
            None => self.recv_reply(),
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

    fn recv_reply(&mut self) -> Result<Snapshot, ClientError> {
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

fn into_snapshot(reply: Reply) -> Result<Snapshot, ClientError> {
    match reply.body {
        Response::Snapshot { snapshot } => Ok(*snapshot),
        Response::Error { error } => Err(ClientError::Refused(error)),
        other => Err(ClientError::BadReply(format!("{other:?}"))),
    }
}

fn exchange(mut stream: UnixStream, request: Request) -> Result<Reply, ClientError> {
    stream.set_read_timeout(Some(REPLY_WAIT))?;
    protocol::write_msg(
        &mut stream,
        &Envelope {
            v: PROTOCOL,
            req: request,
        },
    )?;
    protocol::read_msg(&mut BufReader::new(stream))?.ok_or_else(closed)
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

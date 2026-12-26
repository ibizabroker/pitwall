use std::fs::Metadata;
use std::io::{self, BufRead, Write};
use std::os::unix::fs::MetadataExt;
use std::path::PathBuf;

use serde::de::value::MapAccessDeserializer;
use serde::de::{DeserializeOwned, Deserializer, Error, IgnoredAny, MapAccess, Visitor};
use serde::{Deserialize, Serialize};

use crate::settings::SavedSettings;
use crate::snapshot::{ProcKey, ProcScope, Snapshot};

pub const PROTOCOL: u32 = 1;
pub const MAX_LINE: usize = 8 * 1024 * 1024;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Envelope {
    pub v: u32,
    pub req: Request,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Request {
    Get {
        scope: ProcScope,
    },
    Watch {
        demand: ViewDemand,
    },
    SetDemand {
        demand: ViewDemand,
    },
    Kill {
        targets: Vec<ProcKey>,
        tree: bool,
        allow_agent: bool,
    },
    Configure {
        saved: SavedSettings,
    },
    Shutdown,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub struct ViewDemand {
    pub focused: bool,
    pub processes: ProcScope,
    pub usage_visible: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Reply {
    pub daemon_version: String,
    pub schema: u32,
    pub body: Response,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Response {
    Snapshot {
        snapshot: Box<Snapshot>,
    },
    Killed {
        signaled: Vec<ProcKey>,
        stale: Vec<ProcKey>,
    },
    Configured,
    Error {
        error: ProtoError,
    },
    Unknown,
}

impl<'de> Deserialize<'de> for Response {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_map(TypeFirst)
    }
}

struct TypeFirst;

impl<'de> Visitor<'de> for TypeFirst {
    type Value = Response;

    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("a response that starts with its type")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Response, A::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "snake_case")]
        enum Type {
            Snapshot,
            Killed,
            Configured,
            Error,
            #[serde(other)]
            Unknown,
        }
        #[derive(Deserialize)]
        struct Published {
            snapshot: Box<Snapshot>,
        }
        #[derive(Deserialize)]
        struct Killed {
            signaled: Vec<ProcKey>,
            stale: Vec<ProcKey>,
        }
        #[derive(Deserialize)]
        struct Failed {
            error: ProtoError,
        }
        if map.next_key::<String>()?.as_deref() != Some("type") {
            return Err(A::Error::custom("the type must come first"));
        }
        let kind = map.next_value()?;
        let rest = MapAccessDeserializer::new(map);
        Ok(match kind {
            Type::Snapshot => Response::Snapshot {
                snapshot: Published::deserialize(rest)?.snapshot,
            },
            Type::Killed => {
                let Killed { signaled, stale } = Killed::deserialize(rest)?;
                Response::Killed { signaled, stale }
            }
            Type::Error => Response::Error {
                error: Failed::deserialize(rest)?.error,
            },
            Type::Configured => IgnoredAny::deserialize(rest).map(|_| Response::Configured)?,
            Type::Unknown => IgnoredAny::deserialize(rest).map(|_| Response::Unknown)?,
        })
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ProtoError {
    VersionMismatch {
        daemon: u32,
    },
    BadRequest {
        detail: String,
    },
    AgentGuard,
    NotPermitted,
    #[serde(other)]
    Unknown,
}

pub fn write_msg<T: Serialize>(writer: &mut impl Write, msg: &T) -> io::Result<()> {
    let mut line = serde_json::to_vec(msg)?;
    line.push(b'\n');
    writer.write_all(&line)?;
    writer.flush()
}

pub fn read_msg<T: DeserializeOwned>(reader: &mut impl BufRead) -> io::Result<Option<T>> {
    let mut line = Vec::new();
    let limit = MAX_LINE as u64 + 1;
    io::Read::take(reader, limit).read_until(b'\n', &mut line)?;
    if line.is_empty() {
        return Ok(None);
    }
    if line.last() == Some(&b'\n') {
        line.pop();
    } else if line.len() > MAX_LINE {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("a line is longer than {MAX_LINE} bytes"),
        ));
    }
    serde_json::from_slice(&line)
        .map(Some)
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))
}

const SOCKET: &str = "daemon.sock";

pub fn socket_path() -> PathBuf {
    match std::env::var_os("PITWALL_SOCKET") {
        Some(path) if !path.is_empty() => std::path::absolute(&path).unwrap_or(path.into()),
        _ => default_socket_dir().join(SOCKET),
    }
}

#[cfg(target_os = "macos")]
fn default_socket_dir() -> PathBuf {
    user_temp_dir().map_or_else(fallback_socket_dir, |dir| dir.join("pitwall"))
}

#[cfg(target_os = "macos")]
fn user_temp_dir() -> Option<PathBuf> {
    use std::ffi::CStr;
    use std::os::unix::ffi::OsStrExt;

    let mut buf = [0 as libc::c_char; libc::PATH_MAX as usize];
    let needed =
        unsafe { libc::confstr(libc::_CS_DARWIN_USER_TEMP_DIR, buf.as_mut_ptr(), buf.len()) };
    if needed == 0 || needed > buf.len() {
        return None;
    }
    let dir = unsafe { CStr::from_ptr(buf.as_ptr()) };
    let dir = PathBuf::from(std::ffi::OsStr::from_bytes(dir.to_bytes()));
    dir.is_absolute().then_some(dir)
}

#[cfg(not(target_os = "macos"))]
fn default_socket_dir() -> PathBuf {
    let set = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from);
    runtime_dir(set, "/run/user".as_ref(), own_uid())
        .map_or_else(fallback_socket_dir, |dir| dir.join("pitwall"))
}

#[cfg(any(not(target_os = "macos"), test))]
fn runtime_dir(set: Option<PathBuf>, logins: &std::path::Path, uid: u32) -> Option<PathBuf> {
    set.filter(|dir| dir.is_absolute()).or_else(|| {
        let dir = logins.join(uid.to_string());
        let meta = std::fs::symlink_metadata(&dir).ok()?;
        let usable = is_writable(&dir) || dir.join("pitwall").join(SOCKET).exists();
        (usable && is_private_dir(&meta, uid)).then_some(dir)
    })
}

#[cfg(any(not(target_os = "macos"), test))]
fn is_writable(dir: &std::path::Path) -> bool {
    use std::os::unix::ffi::OsStrExt;

    std::ffi::CString::new(dir.as_os_str().as_bytes())
        .is_ok_and(|dir| unsafe { libc::access(dir.as_ptr(), libc::W_OK) == 0 })
}

pub(crate) fn is_private_dir(meta: &Metadata, uid: u32) -> bool {
    meta.is_dir() && meta.uid() == uid && meta.mode() & 0o077 == 0
}

fn fallback_socket_dir() -> PathBuf {
    PathBuf::from(format!("/tmp/pitwall-{}", own_uid()))
}

pub fn own_uid() -> u32 {
    unsafe { libc::getuid() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::units::Pid;

    #[test]
    fn requests_are_tagged_by_op_inside_a_versioned_envelope() {
        let get = Envelope {
            v: PROTOCOL,
            req: Request::Get {
                scope: ProcScope::All,
            },
        };
        assert_eq!(
            serde_json::to_string(&get).unwrap(),
            r#"{"v":1,"req":{"op":"get","scope":"all"}}"#
        );

        let kill: Envelope = serde_json::from_str(
            r#"{"v":1,"req":{"op":"kill","targets":[{"pid":7,"start":99}],"tree":true,"allow_agent":false}}"#,
        )
        .unwrap();
        let expected = Request::Kill {
            targets: vec![ProcKey {
                pid: Pid(7),
                start: 99,
            }],
            tree: true,
            allow_agent: false,
        };
        assert_eq!(kill.req, expected);
    }

    #[test]
    fn an_oversized_or_malformed_line_is_invalid_data() {
        let mut long = vec![b' '; MAX_LINE + 1];
        long.push(b'\n');
        let err = read_msg::<Request>(&mut io::Cursor::new(long)).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);

        let err = read_msg::<Request>(&mut io::Cursor::new(b"{\"op\":\n".to_vec())).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    }

    #[test]
    fn the_default_socket_fits_in_sun_path() {
        let path = default_socket_dir().join("daemon.sock");
        assert!(path.is_absolute());
        let dir = path
            .parent()
            .unwrap()
            .file_name()
            .unwrap()
            .to_string_lossy();
        assert!(dir.starts_with("pitwall"), "{}", path.display());
        assert!(path.as_os_str().len() < 104, "{}", path.display());
    }

    #[test]
    fn without_the_variable_a_login_folder_is_used_only_when_it_is_safe() {
        use std::fs::{Permissions, create_dir, set_permissions, write};
        use std::os::unix::fs::{PermissionsExt, symlink};

        let logins = tempfile::tempdir().unwrap();
        let uid = own_uid();
        let own = logins.path().join(uid.to_string());
        let mode = |bits| set_permissions(&own, Permissions::from_mode(bits)).unwrap();
        let found = |set: Option<&str>| runtime_dir(set.map(PathBuf::from), logins.path(), uid);
        assert_eq!(found(None), None);

        create_dir(&own).unwrap();
        mode(0o700);
        assert_eq!(found(None), Some(own.clone()));
        assert_eq!(found(Some("")), Some(own.clone()));
        assert_eq!(found(Some("not/absolute")), Some(own.clone()));
        assert_eq!(found(Some("/chosen")), Some("/chosen".into()));
        for open in [0o750, 0o701, 0o777] {
            mode(open);
            assert_eq!(found(None), None, "{open:o}");
        }
        mode(0o500);
        assert_eq!(found(None), None, "nothing can be made in it");
        mode(0o700);
        create_dir(own.join("pitwall")).unwrap();
        write(own.join("pitwall/daemon.sock"), "").unwrap();
        mode(0o500);
        assert_eq!(found(None), Some(own.clone()), "a daemon is there");
        mode(0o700);
        let other = logins.path().join((uid + 1).to_string());
        create_dir(&other).unwrap();
        set_permissions(&other, Permissions::from_mode(0o700)).unwrap();
        assert_eq!(runtime_dir(None, logins.path(), uid + 1), None);

        let link = logins.path().join("target");
        std::fs::rename(&own, &link).unwrap();
        symlink(&link, &own).unwrap();
        assert_eq!(found(None), None);
        std::fs::remove_file(&own).unwrap();
        write(&own, "").unwrap();
        mode(0o600);
        assert_eq!(found(None), None);
    }

    #[test]
    fn every_response_reads_back_as_it_was_written() {
        let text = include_str!("../tests/fixtures/snapshot-v1.json");
        let key = ProcKey {
            pid: Pid(7),
            start: 99,
        };
        for body in [
            Response::Snapshot {
                snapshot: serde_json::from_str(text).unwrap(),
            },
            Response::Killed {
                signaled: vec![key],
                stale: Vec::new(),
            },
            Response::Configured,
            Response::Error {
                error: ProtoError::AgentGuard,
            },
            Response::Unknown,
        ] {
            let line = serde_json::to_string(&body).unwrap();
            assert_eq!(serde_json::from_str::<Response>(&line).unwrap(), body);
        }
        assert!(serde_json::from_str::<Response>(r#"{"error":1,"type":"error"}"#).is_err());
        assert!(serde_json::from_str::<Response>(r#"{"type":"snapshot"}"#).is_err());
    }

    #[test]
    fn a_reply_from_a_newer_daemon_still_parses() {
        let reply: Reply = serde_json::from_str(
            r#"{"daemon_version":"9.0.0","schema":1,"extra":true,"body":{"type":"paged","cursor":3}}"#,
        )
        .unwrap();
        assert_eq!(reply.daemon_version, "9.0.0");
        assert_eq!(reply.body, Response::Unknown);

        let error: Response =
            serde_json::from_str(r#"{"type":"error","error":{"kind":"quota","n":1}}"#).unwrap();
        assert_eq!(
            error,
            Response::Error {
                error: ProtoError::Unknown
            }
        );
    }
}

use std::collections::HashMap;
use std::fs;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::procs::{parse_stat, pids, read};
use crate::collector::{CollectError, Collector, Ctx, Demand, Listener, Partial};
use crate::settings::DaemonSettings;
use crate::snapshot::ProcKey;
use crate::units::Pid;

const TCP_LISTEN: &str = "0A";

pub struct SocketsCollector {
    root: PathBuf,
    last: Option<(Vec<u64>, Vec<Listener>)>,
}

impl SocketsCollector {
    pub fn new(_settings: &DaemonSettings) -> Self {
        Self::with_root(PathBuf::from("/proc"))
    }

    fn with_root(root: PathBuf) -> Self {
        Self { root, last: None }
    }

    fn listeners(&mut self) -> Result<Vec<Listener>, CollectError> {
        let mut sockets = Vec::new();
        let mut found_table = false;
        for (table, v6) in [("net/tcp", false), ("net/tcp6", true)] {
            if let Some(text) = read(&self.root.join(table)) {
                found_table = true;
                sockets.extend(parse_listening(&text, v6));
            }
        }
        if !found_table {
            return Err(CollectError::Unsupported);
        }

        let mut inodes: Vec<u64> = sockets.iter().map(|socket| socket.inode).collect();
        inodes.sort_unstable();
        inodes.dedup();
        if let Some((last_inodes, last)) = &self.last
            && *last_inodes == inodes
            && last
                .iter()
                .all(|listener| alive(&self.root, listener.owner))
        {
            return Ok(last.clone());
        }

        let owners = owners(&self.root, &inodes)?;
        let mut listeners: Vec<Listener> = sockets
            .iter()
            .filter_map(|socket| {
                Some(Listener {
                    port: socket.port,
                    addr: socket.addr,
                    owner: *owners.get(&socket.inode)?,
                })
            })
            .collect();
        listeners.sort_by_key(|listener| (listener.port, listener.addr, listener.owner));
        listeners.dedup();
        self.last = Some((inodes, listeners.clone()));
        Ok(listeners)
    }
}

impl Collector for SocketsCollector {
    fn name(&self) -> &'static str {
        "sockets"
    }

    fn cadence(&self, demand: &Demand) -> Option<Duration> {
        demand.interval(Duration::from_secs(2), Duration::from_secs(10))
    }

    fn sample(&mut self, _ctx: &Ctx, out: &mut Vec<Partial>) -> Result<(), CollectError> {
        out.push(Partial::Listeners(self.listeners()?));
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Socket {
    port: u16,
    addr: IpAddr,
    inode: u64,
}

fn parse_listening(text: &str, v6: bool) -> Vec<Socket> {
    text.lines()
        .skip(1)
        .filter_map(|line| {
            let fields: Vec<&str> = line.split_ascii_whitespace().collect();
            if fields.get(3) != Some(&TCP_LISTEN) {
                return None;
            }
            let (addr, port) = fields.get(1)?.split_once(':')?;
            let inode = fields.get(9)?.parse().ok().filter(|inode| *inode != 0)?;
            Some(Socket {
                port: u16::from_str_radix(port, 16).ok()?,
                addr: if v6 { parse_v6(addr)? } else { parse_v4(addr)? },
                inode,
            })
        })
        .collect()
}

fn parse_v4(hex: &str) -> Option<IpAddr> {
    let word = u32::from_str_radix(hex, 16).ok()?;
    Some(IpAddr::V4(Ipv4Addr::from(word.to_ne_bytes())))
}

fn parse_v6(hex: &str) -> Option<IpAddr> {
    if hex.len() != 32 {
        return None;
    }
    let mut bytes = [0u8; 16];
    for i in 0..4 {
        let word = u32::from_str_radix(hex.get(i * 8..i * 8 + 8)?, 16).ok()?;
        bytes[i * 4..i * 4 + 4].copy_from_slice(&word.to_ne_bytes());
    }
    Some(IpAddr::V6(Ipv6Addr::from(bytes)).to_canonical())
}

fn owners(root: &Path, inodes: &[u64]) -> Result<HashMap<u64, ProcKey>, CollectError> {
    let mut owners = HashMap::new();
    if inodes.is_empty() {
        return Ok(owners);
    }
    for pid in pids(root)? {
        let dir = root.join(pid.0.to_string());
        let Ok(fds) = fs::read_dir(dir.join("fd")) else {
            continue;
        };
        let mut held = Vec::new();
        for fd in fds.flatten() {
            let Ok(target) = fs::read_link(fd.path()) else {
                continue;
            };
            if let Some(inode) = socket_inode(&target)
                && inodes.binary_search(&inode).is_ok()
                && !owners.contains_key(&inode)
            {
                held.push(inode);
            }
        }
        if held.is_empty() {
            continue;
        }
        let Some(key) = proc_key(root, pid) else {
            continue;
        };
        for inode in held {
            owners.insert(inode, key);
        }
        if owners.len() == inodes.len() {
            break;
        }
    }
    Ok(owners)
}

fn socket_inode(target: &Path) -> Option<u64> {
    target
        .to_str()?
        .strip_prefix("socket:[")?
        .strip_suffix(']')?
        .parse()
        .ok()
}

fn proc_key(root: &Path, pid: Pid) -> Option<ProcKey> {
    let stat = parse_stat(&read(&root.join(pid.0.to_string()).join("stat"))?)?;
    Some(ProcKey {
        pid,
        start: stat.starttime,
    })
}

fn alive(root: &Path, key: ProcKey) -> bool {
    proc_key(root, key.pid) == Some(key)
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;
    use std::time::Instant;

    use super::super::procs::fake::{FakePid, FakeProc, fixture};
    use super::*;
    use crate::units::UnixMillis;

    fn ip(text: &str) -> IpAddr {
        IpAddr::from_str(text).unwrap()
    }

    fn sample(collector: &mut SocketsCollector) -> Result<Vec<Listener>, CollectError> {
        let ctx = Ctx {
            now: Instant::now(),
            wall: UnixMillis(0),
            dt: None,
            agent_dirs: &[],
        };
        let mut out = Vec::new();
        collector.sample(&ctx, &mut out)?;
        match out.pop() {
            Some(Partial::Listeners(listeners)) => Ok(listeners),
            other => panic!("unexpected partial {other:?}"),
        }
    }

    const PARENT: FakePid = FakePid {
        pid: 700,
        comm: "server",
        ppid: 1,
        ticks: 0,
        start: 5000,
        argv: &["server"],
    };
    const CHILD: FakePid = FakePid {
        pid: 701,
        ppid: 700,
        start: 5100,
        ..PARENT
    };
    const OTHER: FakePid = FakePid {
        pid: 900,
        comm: "vite",
        start: 8000,
        ..PARENT
    };

    fn key(p: &FakePid) -> ProcKey {
        ProcKey {
            pid: Pid(p.pid),
            start: p.start,
        }
    }

    #[test]
    fn tcp_tables_yield_only_listening_sockets_with_an_inode() {
        let mut sockets = parse_listening(&fixture("tcp"), false);
        sockets.extend(parse_listening(&fixture("tcp6"), true));
        let got: Vec<(u16, IpAddr, u64)> = sockets
            .iter()
            .map(|socket| (socket.port, socket.addr, socket.inode))
            .collect();
        assert_eq!(
            got,
            [
                (8080, ip("127.0.0.1"), 51001),
                (3000, ip("0.0.0.0"), 51002),
                (5173, ip("::"), 52001),
                (8888, ip("::1"), 52002),
                (9000, ip("127.0.0.1"), 52003),
            ]
        );
    }

    #[test]
    fn inodes_map_to_the_lowest_pid_holding_them() {
        let fake = FakeProc::new();
        fake.write("net/tcp", &fixture("tcp"));
        for p in [&PARENT, &CHILD, &OTHER] {
            fake.spawn(p);
        }
        fake.link("700/fd/3", "socket:[51001]");
        fake.link("700/fd/0", "/dev/null");
        fake.link("701/fd/3", "socket:[51001]");
        fake.link("900/fd/7", "socket:[51002]");
        fake.link("900/fd/8", "socket:[99999]");

        let got = sample(&mut SocketsCollector::with_root(fake.root())).unwrap();
        assert_eq!(
            got,
            [
                Listener {
                    port: 3000,
                    addr: ip("0.0.0.0"),
                    owner: key(&OTHER)
                },
                Listener {
                    port: 8080,
                    addr: ip("127.0.0.1"),
                    owner: key(&PARENT)
                },
            ]
        );
    }

    #[test]
    fn a_socket_nobody_visible_holds_is_left_out() {
        let fake = FakeProc::new();
        fake.write("net/tcp", &fixture("tcp"));
        fake.spawn(&OTHER);
        fake.link("900/fd/7", "socket:[51002]");

        let got = sample(&mut SocketsCollector::with_root(fake.root())).unwrap();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].port, 3000);
    }

    #[test]
    fn an_owner_that_exits_is_replaced_by_the_process_still_holding_the_socket() {
        let fake = FakeProc::new();
        fake.write("net/tcp", &fixture("tcp"));
        fake.spawn(&PARENT);
        fake.spawn(&CHILD);
        fake.link("700/fd/3", "socket:[51001]");
        fake.link("701/fd/3", "socket:[51001]");
        let mut collector = SocketsCollector::with_root(fake.root());
        assert_eq!(sample(&mut collector).unwrap()[0].owner, key(&PARENT));

        fake.kill(PARENT.pid);
        assert_eq!(sample(&mut collector).unwrap()[0].owner, key(&CHILD));
    }

    #[test]
    fn no_tcp_tables_is_unsupported() {
        let fake = FakeProc::new();
        let result = sample(&mut SocketsCollector::with_root(fake.root()));
        assert_eq!(result, Err(CollectError::Unsupported));
    }

    #[test]
    fn finds_a_listener_this_test_opens() {
        let socket = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = socket.local_addr().unwrap().port();
        let got = sample(&mut SocketsCollector::new(&DaemonSettings::default())).unwrap();
        let mine = got.iter().find(|listener| listener.port == port).unwrap();
        assert_eq!(mine.owner.pid, Pid(std::process::id()));
    }
}

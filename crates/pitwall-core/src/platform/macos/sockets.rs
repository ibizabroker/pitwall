use std::collections::HashMap;
use std::ffi::c_int;
use std::mem::{MaybeUninit, size_of};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::time::Duration;

use super::procs::{bsd_info, list_pids, proc_key};
use crate::collector::{CollectError, Collector, Ctx, Demand, Listener, Partial};
use crate::settings::DaemonSettings;
use crate::snapshot::ProcKey;

pub struct SocketsCollector {
    focused: Duration,
    background: Duration,
    pids: Vec<c_int>,
    fds: Vec<libc::proc_fdinfo>,
}

impl SocketsCollector {
    pub fn new(settings: &DaemonSettings) -> Self {
        Self {
            focused: settings.interval * 2,
            background: settings.interval * 10,
            pids: Vec::new(),
            fds: Vec::with_capacity(256),
        }
    }
}

impl Collector for SocketsCollector {
    fn name(&self) -> &'static str {
        "sockets"
    }

    fn cadence(&self, demand: &Demand) -> Option<Duration> {
        demand.interval(self.focused, self.background)
    }

    fn set_interval(&mut self, interval: Duration) {
        self.focused = interval * 2;
        self.background = interval * 10;
    }

    fn sample(&mut self, _ctx: &Ctx, out: &mut Vec<Partial>) -> Result<(), CollectError> {
        list_pids(&mut self.pids)?;
        let mut sockets: HashMap<u64, Listener> = HashMap::new();
        for &pid in &self.pids {
            if !list_fds(pid, &mut self.fds) {
                continue;
            }
            let mut owner: Option<Option<ProcKey>> = None;
            for fd in &self.fds {
                if fd.proc_fdtype != libc::PROX_FDTYPE_SOCKET as u32 {
                    continue;
                }
                let Some(info) = socket_info(pid, fd.proc_fd) else {
                    continue;
                };
                let Some((port, addr)) = tcp_listen(&info) else {
                    continue;
                };
                let Some(key) = *owner.get_or_insert_with(|| bsd_info(pid).map(|b| proc_key(&b)))
                else {
                    break;
                };
                let listener = Listener {
                    port,
                    addr,
                    owner: key,
                };
                sockets
                    .entry(info.psi.soi_so)
                    .and_modify(|kept| {
                        if key.start < kept.owner.start {
                            *kept = listener.clone();
                        }
                    })
                    .or_insert(listener);
            }
        }
        let mut listeners: Vec<Listener> = sockets.into_values().collect();
        listeners.sort_by_key(|l| (l.port, l.owner, l.addr));
        out.push(Partial::Listeners(listeners));
        Ok(())
    }
}

fn list_fds(pid: c_int, fds: &mut Vec<libc::proc_fdinfo>) -> bool {
    loop {
        fds.clear();
        fds.reserve(64);
        let capacity = fds.capacity();
        let bytes = (capacity * size_of::<libc::proc_fdinfo>()) as c_int;
        let got = unsafe {
            libc::proc_pidinfo(
                pid,
                libc::PROC_PIDLISTFDS,
                0,
                fds.as_mut_ptr().cast(),
                bytes,
            )
        };
        if got <= 0 {
            return false;
        }
        if got < bytes {
            unsafe { fds.set_len(got as usize / size_of::<libc::proc_fdinfo>()) };
            return true;
        }
        fds.reserve(capacity * 2);
    }
}

fn socket_info(pid: c_int, fd: i32) -> Option<SocketFdInfo> {
    let mut info = MaybeUninit::<SocketFdInfo>::uninit();
    let size = size_of::<SocketFdInfo>() as c_int;
    let got = unsafe {
        libc::proc_pidfdinfo(
            pid,
            fd,
            PROC_PIDFDSOCKETINFO,
            info.as_mut_ptr().cast(),
            size,
        )
    };
    (got == size).then(|| unsafe { info.assume_init() })
}

fn tcp_listen(info: &SocketFdInfo) -> Option<(u16, IpAddr)> {
    if info.psi.soi_kind != SOCKINFO_TCP {
        return None;
    }
    let tcp = unsafe { &info.psi.soi_proto.pri_tcp };
    if tcp.tcpsi_state != TSI_S_LISTEN {
        return None;
    }
    let ini = &tcp.tcpsi_ini;
    let port = u16::from_be(ini.insi_lport as u16);
    let addr = if ini.insi_vflag & INI_IPV6 != 0 {
        IpAddr::V6(Ipv6Addr::from(ini.insi_laddr))
    } else if ini.insi_vflag & INI_IPV4 != 0 {
        let v4: [u8; 4] = ini.insi_laddr[12..].try_into().ok()?;
        IpAddr::V4(Ipv4Addr::from(v4))
    } else {
        return None;
    };
    Some((port, addr))
}

const PROC_PIDFDSOCKETINFO: c_int = 3;
const SOCKINFO_TCP: c_int = 2;
const TSI_S_LISTEN: c_int = 1;
const INI_IPV4: u8 = 0x1;
const INI_IPV6: u8 = 0x2;

#[repr(C)]
struct SocketFdInfo {
    _fileinfo: [u64; 3],
    psi: SocketInfo,
}

#[repr(C)]
struct SocketInfo {
    _stat: [u64; 17],
    soi_so: u64,
    _middle: [u8; 88],
    soi_kind: c_int,
    _rfu: u32,
    soi_proto: SoiProto,
}

#[repr(C)]
union SoiProto {
    pri_tcp: TcpSockInfo,
    _size: [u64; 66],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct TcpSockInfo {
    tcpsi_ini: InSockInfo,
    tcpsi_state: c_int,
    _rest: [u8; 36],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct InSockInfo {
    _fport: c_int,
    insi_lport: c_int,
    _gencnt_flags_flow: [u8; 16],
    insi_vflag: u8,
    _ttl_rfu_faddr: [u8; 23],
    insi_laddr: [u8; 16],
    _v4_v6: [u8; 16],
}

const _: () = {
    use std::mem::offset_of;
    assert!(size_of::<SocketFdInfo>() == 792);
    assert!(offset_of!(SocketFdInfo, psi) == 24);
    assert!(offset_of!(SocketInfo, soi_so) == 136);
    assert!(offset_of!(SocketInfo, soi_kind) == 232);
    assert!(offset_of!(SocketInfo, soi_proto) == 240);
    assert!(size_of::<TcpSockInfo>() == 120);
    assert!(offset_of!(TcpSockInfo, tcpsi_state) == 80);
    assert!(size_of::<InSockInfo>() == 80);
    assert!(offset_of!(InSockInfo, insi_lport) == 4);
    assert!(offset_of!(InSockInfo, insi_vflag) == 24);
    assert!(offset_of!(InSockInfo, insi_laddr) == 48);
};

#[cfg(test)]
mod tests {
    use std::net::TcpListener;
    use std::time::Instant;

    use super::*;
    use crate::units::{Pid, UnixMillis};

    fn tcp(state: c_int, vflag: u8, port: u16, laddr: [u8; 16]) -> SocketFdInfo {
        let mut info: SocketFdInfo = unsafe { std::mem::zeroed() };
        info.psi.soi_kind = SOCKINFO_TCP;
        let mut tcp: TcpSockInfo = unsafe { std::mem::zeroed() };
        tcp.tcpsi_state = state;
        tcp.tcpsi_ini.insi_vflag = vflag;
        tcp.tcpsi_ini.insi_lport = c_int::from(port.to_be());
        tcp.tcpsi_ini.insi_laddr = laddr;
        info.psi.soi_proto.pri_tcp = tcp;
        info
    }

    #[test]
    fn a_dual_stack_socket_reads_as_ipv6() {
        let info = tcp(TSI_S_LISTEN, INI_IPV4 | INI_IPV6, 3000, [0; 16]);

        assert_eq!(
            tcp_listen(&info),
            Some((3000, IpAddr::V6(Ipv6Addr::UNSPECIFIED)))
        );
    }

    #[test]
    fn connected_and_non_tcp_sockets_are_not_listeners() {
        let established = 4;
        assert_eq!(tcp_listen(&tcp(established, INI_IPV4, 443, [0; 16])), None);

        let mut udp = tcp(TSI_S_LISTEN, INI_IPV4, 53, [0; 16]);
        udp.psi.soi_kind = 1;
        assert_eq!(tcp_listen(&udp), None);
    }

    fn sample() -> Vec<Listener> {
        let ctx = Ctx {
            now: Instant::now(),
            wall: UnixMillis::now(),
            dt: None,
            agent_dirs: &[],
        };
        let mut out = Vec::new();
        SocketsCollector::new(&DaemonSettings::default())
            .sample(&ctx, &mut out)
            .unwrap();
        let [Partial::Listeners(listeners)] = out.as_slice() else {
            panic!("expected one listener list, got {out:?}");
        };
        listeners.clone()
    }

    #[test]
    fn finds_a_port_this_process_listens_on() {
        let socket = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = socket.local_addr().unwrap().port();

        let found: Vec<Listener> = sample().into_iter().filter(|l| l.port == port).collect();

        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].addr, IpAddr::V4(Ipv4Addr::LOCALHOST));
        assert_eq!(found[0].owner.pid, Pid(std::process::id()));
    }
}

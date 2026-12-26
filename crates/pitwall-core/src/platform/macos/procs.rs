use std::collections::HashMap;
use std::ffi::{CStr, OsStr, c_char, c_int, c_void};
use std::mem::{MaybeUninit, size_of};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::path::PathBuf;
use std::time::{Duration, Instant};
use std::{fs, io};

use crate::collector::{
    AgentProc, AllowedEnv, CollectError, Collector, Ctx, Demand, Partial, ProcessSample,
};
use crate::harness;
use crate::platform::invocation::{Comm, Invocation, invocation};
use crate::settings::DaemonSettings;
use crate::snapshot::process::join_args;
use crate::snapshot::{Harness, ProcKey, Process};
use crate::terminal;
use crate::units::{Bytes, BytesPerSec, Cores, Pid, UnixMillis, Watts};

const MAX_ANCESTORS: usize = 64;

pub struct ProcsCollector {
    focused: Duration,
    background: Duration,
    timebase: Timebase,
    pids: Vec<c_int>,
    procargs: Vec<u8>,
    names: HashMap<c_int, (c_int, KernelName)>,
    ttys: Ttys,
    last: Option<Instant>,
    seen: HashMap<ProcKey, Seen>,
}

struct Seen {
    counters: Counters,
    image: Image,
}

struct Image {
    name: KernelName,
    exe: String,
    argc: u16,
    args: Option<String>,
    args_end: Option<u16>,
    agent: Option<Box<(Harness, AllowedEnv)>>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Counters {
    cpu_ns: u64,
    energy_nj: u64,
    read: u64,
    written: u64,
}

type KernelName = [u8; 32];

impl ProcsCollector {
    pub fn new(settings: &DaemonSettings) -> Self {
        let mut timebase = Timebase { numer: 1, denom: 1 };
        unsafe { mach_timebase_info(&mut timebase) };
        Self {
            focused: settings.interval * 2,
            background: settings.interval * 10,
            timebase,
            pids: Vec::new(),
            procargs: vec![0; arg_max()],
            names: HashMap::new(),
            ttys: Ttys::default(),
            last: None,
            seen: HashMap::new(),
        }
    }

    fn ticks_to_ns(&self, ticks: u64) -> u64 {
        (u128::from(ticks) * u128::from(self.timebase.numer) / u128::from(self.timebase.denom))
            as u64
    }
}

impl Collector for ProcsCollector {
    fn name(&self) -> &'static str {
        "procs"
    }

    fn cadence(&self, demand: &Demand) -> Option<Duration> {
        demand.interval(self.focused, self.background)
    }

    fn set_interval(&mut self, interval: Duration) {
        self.focused = interval * 2;
        self.background = interval * 10;
    }

    fn sample(&mut self, ctx: &Ctx, out: &mut Vec<Partial>) -> Result<(), CollectError> {
        list_pids(&mut self.pids)?;
        let dt = self
            .last
            .map(|last| ctx.now.saturating_duration_since(last));
        self.last = Some(ctx.now);

        let mut seen = HashMap::with_capacity(self.pids.len());
        let mut rows = Vec::with_capacity(self.pids.len());
        let mut agents = Vec::new();
        self.names.clear();

        let pids = std::mem::take(&mut self.pids);
        for &pid in &pids {
            let Some(bsd) = bsd_info(pid) else { continue };
            let name = kernel_name(&bsd);
            self.names.insert(pid, (bsd.pbi_ppid as c_int, name));
            let Some(usage) = rusage(pid) else { continue };
            let key = proc_key(&bsd);

            let previous = self.seen.remove(&key);
            let (prev_counters, image) = match previous {
                Some(old) if old.image.name == name => (Some(old.counters), old.image),
                old => (
                    old.map(|o| o.counters),
                    read_image(pid, name, &mut self.procargs),
                ),
            };
            let counters = Counters {
                cpu_ns: self.ticks_to_ns(usage.v4.ri_user_time + usage.v4.ri_system_time),
                energy_nj: usage.ri_energy_nj,
                read: usage.v4.ri_diskio_bytesread,
                written: usage.v4.ri_diskio_byteswritten,
            };
            if let Some(dt) = dt {
                let rates = Rates::between(prev_counters.unwrap_or_default(), counters, dt);
                rows.push(Process {
                    key,
                    ppid: Pid(bsd.pbi_ppid),
                    pgid: Pid(bsd.pbi_pgid),
                    uid: bsd.pbi_uid,
                    started_at: UnixMillis(
                        bsd.pbi_start_tvsec * 1000 + bsd.pbi_start_tvusec / 1000,
                    ),
                    exe: image.exe.clone(),
                    argc: image.argc,
                    args: image.args.clone(),
                    args_end: image.args_end,
                    cpu: rates.cpu,
                    mem: Bytes(usage.v4.ri_phys_footprint),
                    power: rates.power,
                    disk_read: Some(rates.read),
                    disk_write: Some(rates.write),
                });
                if let Some((harness, env)) = image.agent.as_deref() {
                    agents.push((key, *harness, env.clone(), bsd.e_tdev));
                }
            }
            seen.insert(key, Seen { counters, image });
        }
        self.pids = pids;
        self.seen = seen;

        if dt.is_none() {
            return Ok(());
        }
        let agents = agents
            .into_iter()
            .filter_map(|(key, harness, env, tdev)| {
                let cwd = cwd(key.pid.0 as c_int)?;
                let tty = self.ttys.path(tdev);
                let ancestors = ancestors(key.pid.0 as c_int, |pid| {
                    self.names
                        .get(&pid)
                        .map(|(ppid, name)| (*ppid, name_string(name)))
                        .or_else(|| short_info(pid))
                });
                Some(AgentProc {
                    key,
                    harness,
                    cwd,
                    config_dir: harness::config_dir(harness, &env),
                    terminal: terminal::detect(&env, tty.as_deref(), &ancestors),
                })
            })
            .collect();
        rows.sort_by_key(|row| row.key);
        out.push(Partial::Processes(ProcessSample {
            at: ctx.wall,
            rows,
            agents,
        }));
        Ok(())
    }
}

struct Rates {
    cpu: Cores,
    power: Option<Watts>,
    read: BytesPerSec,
    write: BytesPerSec,
}

impl Rates {
    fn between(prev: Counters, next: Counters, dt: Duration) -> Self {
        let secs = dt.as_secs_f64().max(1e-3);
        let per_sec = |a: u64, b: u64| b.saturating_sub(a) as f64 / secs;
        Self {
            cpu: Cores((per_sec(prev.cpu_ns, next.cpu_ns) / 1e9) as f32),
            power: (next.energy_nj != 0)
                .then(|| Watts((per_sec(prev.energy_nj, next.energy_nj) / 1e9) as f32)),
            read: BytesPerSec(per_sec(prev.read, next.read) as u64),
            write: BytesPerSec(per_sec(prev.written, next.written) as u64),
        }
    }
}

fn read_image(pid: c_int, name: KernelName, buf: &mut [u8]) -> Image {
    let Some(args) = procargs(pid, buf).and_then(ProcArgs::parse) else {
        return Image {
            exe: name_string(&name),
            name,
            argc: 0,
            args: None,
            args_end: None,
            agent: None,
        };
    };
    let argv: Vec<String> = args
        .argv
        .iter()
        .map(|arg| String::from_utf8_lossy(arg).into_owned())
        .collect();
    let path = String::from_utf8_lossy(args.path);
    let comm = Comm {
        name: &name_string(&name),
        is_cut: false,
    };
    let Invocation { exe, argv } = invocation(&path, comm, argv);
    let agent =
        harness::identify(&exe, &argv).map(|harness| Box::new((harness, args.allowed_env())));
    let (args, args_end) = join_args(argv.get(1..).unwrap_or_default());
    Image {
        name,
        exe,
        argc: u16::try_from(argv.len().saturating_sub(1)).unwrap_or(u16::MAX),
        args,
        args_end,
        agent,
    }
}

const PATH_ALIGN: usize = 8;

#[derive(Debug, PartialEq)]
struct ProcArgs<'a> {
    path: &'a [u8],
    argv: Vec<&'a [u8]>,
    env: Vec<&'a [u8]>,
}

impl<'a> ProcArgs<'a> {
    fn parse(buf: &'a [u8]) -> Option<Self> {
        let argc = usize::try_from(i32::from_ne_bytes(buf.get(..4)?.try_into().ok()?)).ok()?;
        let rest = buf.get(4..)?;
        let path_end = rest.iter().position(|&b| b == 0)?;
        let path = &rest[..path_end];
        let start = (path_end + 1).next_multiple_of(PATH_ALIGN);
        if rest.get(path_end..start)?.iter().any(|&b| b != 0) {
            let (argv, env) = (Vec::new(), Vec::new());
            return Some(Self { path, argv, env });
        }
        let mut strings = rest[start..].split(|&b| b == 0);
        let argv: Vec<&[u8]> = strings.by_ref().take(argc).collect();
        if argv.len() != argc {
            return None;
        }
        let env = strings.take_while(|s| !s.is_empty()).collect();
        Some(Self { path, argv, env })
    }

    fn allowed_env(&self) -> AllowedEnv {
        AllowedEnv::from_vars(self.env.iter().filter_map(|entry| {
            let entry = std::str::from_utf8(entry).ok()?;
            entry.split_once('=')
        }))
    }
}

fn ancestors(pid: c_int, parent: impl Fn(c_int) -> Option<(c_int, String)>) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = parent(pid).map(|(ppid, _)| ppid);
    while let Some(pid) = current.filter(|&p| p > 0) {
        let Some((ppid, name)) = parent(pid) else {
            break;
        };
        out.push(name);
        if out.len() == MAX_ANCESTORS {
            break;
        }
        current = Some(ppid);
    }
    out
}

fn short_info(pid: c_int) -> Option<(c_int, String)> {
    let info: libc::proc_bsdshortinfo = unsafe { pid_info(pid, libc::PROC_PIDT_SHORTBSDINFO) }?;
    let comm = info.pbsi_comm.map(|c| c as u8);
    Some((info.pbsi_ppid as c_int, name_string(&comm)))
}

fn name_string(name: &[u8]) -> String {
    let end = name.iter().position(|&b| b == 0).unwrap_or(name.len());
    String::from_utf8_lossy(&name[..end]).into_owned()
}

fn kernel_name(bsd: &libc::proc_bsdinfo) -> KernelName {
    let source = if bsd.pbi_name[0] != 0 {
        &bsd.pbi_name[..]
    } else {
        &bsd.pbi_comm[..]
    };
    let mut name = [0u8; 32];
    for (dst, &src) in name.iter_mut().zip(source) {
        *dst = src as u8;
    }
    name
}

pub(super) fn proc_key(bsd: &libc::proc_bsdinfo) -> ProcKey {
    ProcKey {
        pid: Pid(bsd.pbi_pid),
        start: bsd.pbi_start_tvsec * 1_000_000 + bsd.pbi_start_tvusec,
    }
}

pub(super) fn list_pids(pids: &mut Vec<c_int>) -> Result<(), CollectError> {
    let failed =
        || CollectError::Transient(format!("proc_listpids: {}", io::Error::last_os_error()));
    loop {
        let needed = unsafe { libc::proc_listpids(PROC_ALL_PIDS, 0, std::ptr::null_mut(), 0) };
        if needed <= 0 {
            return Err(failed());
        }
        let capacity = needed as usize / size_of::<c_int>() + 64;
        pids.clear();
        pids.resize(capacity, 0);
        let bytes = (capacity * size_of::<c_int>()) as c_int;
        let got = unsafe { libc::proc_listpids(PROC_ALL_PIDS, 0, pids.as_mut_ptr().cast(), bytes) };
        if got <= 0 {
            return Err(failed());
        }
        if got < bytes {
            pids.truncate(got as usize / size_of::<c_int>());
            pids.retain(|&pid| pid > 0);
            return Ok(());
        }
    }
}

pub(super) fn bsd_info(pid: c_int) -> Option<libc::proc_bsdinfo> {
    unsafe { pid_info(pid, libc::PROC_PIDTBSDINFO) }
}

unsafe fn pid_info<T>(pid: c_int, flavor: c_int) -> Option<T> {
    let mut info = MaybeUninit::<T>::uninit();
    let size = size_of::<T>() as c_int;
    let got = unsafe { libc::proc_pidinfo(pid, flavor, 0, info.as_mut_ptr().cast(), size) };
    if got != size {
        return None;
    }
    Some(unsafe { info.assume_init() })
}

#[repr(C)]
struct RusageV6 {
    v4: libc::rusage_info_v4,
    ri_flags: u64,
    ri_user_ptime: u64,
    ri_system_ptime: u64,
    ri_pinstructions: u64,
    ri_pcycles: u64,
    ri_energy_nj: u64,
    rest: [u64; 15],
}

const _: () = assert!(size_of::<RusageV6>() == 464);
const RUSAGE_INFO_V6: c_int = 6;

fn rusage(pid: c_int) -> Option<RusageV6> {
    let mut info = MaybeUninit::<RusageV6>::uninit();
    let rc = unsafe { libc::proc_pid_rusage(pid, RUSAGE_INFO_V6, info.as_mut_ptr().cast()) };
    (rc == 0).then(|| unsafe { info.assume_init() })
}

fn arg_max() -> usize {
    let mut mib = [libc::CTL_KERN, libc::KERN_ARGMAX];
    let mut value: c_int = 0;
    let mut len = size_of::<c_int>();
    let rc = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            2,
            (&mut value as *mut c_int).cast(),
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    if rc == 0 && value > 0 {
        value as usize
    } else {
        1 << 20
    }
}

fn procargs(pid: c_int, buf: &mut [u8]) -> Option<&[u8]> {
    let mut mib = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid];
    let mut len = buf.len();
    let rc = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            3,
            buf.as_mut_ptr().cast::<c_void>(),
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    (rc == 0 && len < buf.len()).then(|| &buf[..len])
}

pub fn environment(pid: u32) -> Option<AllowedEnv> {
    let mut buf = vec![0; arg_max()];
    let args = procargs(pid as c_int, &mut buf).and_then(ProcArgs::parse)?;
    Some(args.allowed_env())
}

fn cwd(pid: c_int) -> Option<PathBuf> {
    let info: libc::proc_vnodepathinfo = unsafe { pid_info(pid, libc::PROC_PIDVNODEPATHINFO) }?;
    let raw = &info.pvi_cdir.vip_path;
    let bytes = unsafe { std::slice::from_raw_parts(raw.as_ptr().cast::<u8>(), size_of_val(raw)) };
    let path = CStr::from_bytes_until_nul(bytes).ok()?.to_bytes();
    (!path.is_empty()).then(|| PathBuf::from(OsStr::from_bytes(path)))
}

const PROC_ALL_PIDS: u32 = 1;

#[repr(C)]
struct Timebase {
    numer: u32,
    denom: u32,
}

unsafe extern "C" {
    fn mach_timebase_info(info: *mut Timebase) -> c_int;
    fn devname_r(dev: libc::dev_t, kind: libc::mode_t, buf: *mut c_char, len: c_int)
    -> *mut c_char;
}

#[derive(Default)]
struct Ttys(HashMap<u32, String>);

impl Ttys {
    fn path(&mut self, tdev: u32) -> Option<String> {
        if let Some(path) = self.0.get(&tdev)
            && is_device(path, tdev)
        {
            return Some(path.clone());
        }
        let path = tty_path(tdev);
        match &path {
            Some(path) => self.0.insert(tdev, path.clone()),
            None => self.0.remove(&tdev),
        };
        path
    }
}

fn is_device(path: &str, dev: u32) -> bool {
    fs::symlink_metadata(path)
        .is_ok_and(|meta| meta.file_type().is_char_device() && meta.rdev() as u32 == dev)
}

fn tty_path(tdev: u32) -> Option<String> {
    if tdev == u32::MAX {
        return None;
    }
    let mut buf = [0 as c_char; 64];
    let name = unsafe {
        devname_r(
            tdev as libc::dev_t,
            libc::S_IFCHR,
            buf.as_mut_ptr(),
            buf.len() as c_int,
        )
    };
    if name.is_null() {
        return None;
    }
    let name = unsafe { CStr::from_ptr(name) }.to_str().ok()?;
    (!name.is_empty() && !name.starts_with('#')).then(|| format!("/dev/{name}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROCARGS: &[u8] = include_bytes!("../../../tests/fixtures/mac-procs/procargs2.bin");

    #[test]
    fn a_remembered_terminal_is_dropped_when_its_file_is_another_device() {
        let null = fs::symlink_metadata("/dev/null").unwrap().rdev() as u32;
        let mut ttys = Ttys::default();
        assert_eq!(ttys.path(null).as_deref(), Some("/dev/null"));
        assert_eq!(ttys.0[&null], "/dev/null");

        for wrong in ["/dev/zero", "/dev/no-such-terminal", "/etc/hosts"] {
            ttys.0.insert(null, wrong.to_owned());
            assert_eq!(ttys.path(null).as_deref(), Some("/dev/null"));
        }
        assert_eq!(ttys.path(u32::MAX), None);
    }

    #[test]
    fn procargs_gives_the_arguments_and_only_allowlisted_variables() {
        let parsed = ProcArgs::parse(PROCARGS).unwrap();
        assert_eq!(parsed.argv, [&b"claude"[..], b"--resume", b"two words"]);

        let expected = AllowedEnv {
            term_program: Some("ghostty".into()),
            tmux_pane: Some("%3".into()),
            claude_config_dir: Some("/Users/u/.claude-work".into()),
            ..AllowedEnv::default()
        };
        assert_eq!(parsed.allowed_env(), expected);
    }

    #[test]
    fn procargs_rejects_a_truncated_buffer() {
        assert_eq!(ProcArgs::parse(&PROCARGS[..2]), None);
        assert_eq!(ProcArgs::parse(&PROCARGS[..30]), None);
    }

    fn laid_out(path: &str, argc: i32, strings: &[&str]) -> Vec<u8> {
        let mut buf = argc.to_ne_bytes().to_vec();
        buf.extend(path.bytes());
        buf.resize(4 + (path.len() + 1).next_multiple_of(8), 0);
        for text in strings {
            buf.extend(text.bytes().chain([0]));
        }
        buf.extend([0; 8]);
        buf
    }

    #[test]
    fn an_empty_first_argument_is_not_padding() {
        for path in ["/x", "/x/abcd", "/x/abcde", "/x/abcdef"] {
            let buf = laid_out(path, 2, &["", "hunter2", "KEY=hunter3"]);
            let parsed = ProcArgs::parse(&buf).unwrap();
            assert_eq!(parsed.path, path.as_bytes());
            assert_eq!(parsed.argv, [&b""[..], b"hunter2"], "{path}");
            assert_eq!(parsed.env, [b"KEY=hunter3"], "{path}");
        }
        let buf = laid_out("/x/a", 3, &["", "", "k", "KEY=hunter3"]);
        assert_eq!(ProcArgs::parse(&buf).unwrap().argv, [&b""[..], b"", b"k"]);
        let buf = laid_out("/x/a", 0, &["KEY=hunter3"]);
        assert!(ProcArgs::parse(&buf).unwrap().argv.is_empty());
    }

    #[test]
    fn a_layout_that_is_not_the_kernels_gives_only_the_path() {
        let mut buf = laid_out("/x/a", 1, &["a", "KEY=hunter3"]);
        buf[4 + "/x/a".len() + 1] = b'h';
        let parsed = ProcArgs::parse(&buf).unwrap();
        assert_eq!(parsed.path, b"/x/a");
        assert!(parsed.argv.is_empty() && parsed.env.is_empty());
    }

    #[test]
    fn rates_are_per_second_and_power_is_absent_without_an_energy_counter() {
        let prev = Counters {
            cpu_ns: 1_000_000_000,
            energy_nj: 0,
            read: 100,
            written: 0,
        };
        let next = Counters {
            cpu_ns: 4_000_000_000,
            energy_nj: 0,
            read: 4_100,
            written: 2_000,
        };

        let rates = Rates::between(prev, next, Duration::from_secs(2));

        assert_eq!(rates.cpu, Cores(1.5));
        assert_eq!(rates.power, None);
        assert_eq!(rates.read, BytesPerSec(2_000));
        assert_eq!(rates.write, BytesPerSec(1_000));

        let with_energy = Counters {
            energy_nj: 3_000_000_000,
            ..next
        };
        let rates = Rates::between(
            Counters {
                energy_nj: 1_000_000_000,
                ..prev
            },
            with_energy,
            Duration::from_secs(2),
        );
        assert_eq!(rates.power, Some(Watts(1.0)));
    }

    #[test]
    fn ancestors_walk_up_nearest_first_and_stop_at_launchd() {
        let parents = HashMap::from([
            (1, (0, "launchd")),
            (10, (1, "Terminal")),
            (20, (10, "login")),
            (30, (20, "zsh")),
            (40, (30, "claude")),
        ]);
        let parent = |pid| {
            parents
                .get(&pid)
                .map(|&(ppid, name)| (ppid, name.to_owned()))
        };

        assert_eq!(
            ancestors(40, parent),
            ["zsh", "login", "Terminal", "launchd"]
        );
        assert!(ancestors(99, parent).is_empty());
    }

    fn ctx(now: Instant) -> Ctx<'static> {
        Ctx {
            now,
            wall: UnixMillis::now(),
            dt: None,
            agent_dirs: &[],
        }
    }

    #[test]
    fn first_sample_primes_and_the_second_lists_this_process() {
        let mut collector = ProcsCollector::new(&DaemonSettings::default());
        let mut out = Vec::new();
        let start = Instant::now();

        collector.sample(&ctx(start), &mut out).unwrap();
        assert!(out.is_empty());

        collector
            .sample(&ctx(start + Duration::from_secs(2)), &mut out)
            .unwrap();
        let [Partial::Processes(sample)] = out.as_slice() else {
            panic!("expected one process sample, got {out:?}");
        };
        assert!(sample.rows.is_sorted_by_key(|row| row.key));
        let me = sample
            .rows
            .iter()
            .find(|row| row.key.pid == Pid(std::process::id()))
            .expect("own process listed");
        assert!(me.mem.0 > 0);
        assert_eq!(usize::from(me.argc), std::env::args().count() - 1);
        assert_eq!(me.ppid, Pid(std::os::unix::process::parent_id()));
    }

    fn row_started(program: &str, title: &str, args: &[&str]) -> Process {
        row_after(Duration::ZERO, program, title, args)
    }

    fn row_after(wait: Duration, program: &str, title: &str, args: &[&str]) -> Process {
        use std::os::unix::process::CommandExt;

        let mut child = std::process::Command::new(program)
            .arg0(title)
            .args(args)
            .env_clear()
            .env("MADE_UP", "hunter3")
            .spawn()
            .unwrap();
        std::thread::sleep(wait);
        let mut collector = ProcsCollector::new(&DaemonSettings::default());
        let mut out = Vec::new();
        let start = Instant::now();
        collector.sample(&ctx(start), &mut out).unwrap();
        collector
            .sample(&ctx(start + Duration::from_secs(1)), &mut out)
            .unwrap();
        child.kill().unwrap();
        child.wait().unwrap();
        let [Partial::Processes(sample)] = out.as_slice() else {
            panic!("expected one process sample, got {out:?}");
        };
        let row = sample.rows.iter().find(|row| row.key.pid.0 == child.id());
        row.expect("the child is listed").clone()
    }

    #[test]
    fn a_rewritten_title_puts_only_its_program_in_exe() {
        let title = "npm exec mcp-remote https://host.test/v1/hunter2";
        let row = row_started("/bin/sleep", title, &["30"]);
        assert_eq!(row.exe, "npm");
        assert_eq!(
            row.args.as_deref(),
            Some("exec mcp-remote https://host.test/v1/hunter2 30")
        );
        let row = row_started("/bin/sleep", "https://host.test/v1/hunter2", &["30"]);
        assert_eq!(row.exe, "sleep");
    }

    #[test]
    fn an_empty_argv0_leaves_the_name_to_the_kernel() {
        let row = row_started("/bin/sleep", "", &["41"]);
        assert_eq!((row.exe.as_str(), row.argc), ("sleep", 1));
        assert_eq!(row.args.as_deref(), Some("41"));

        let row = row_started("/bin/sh", "", &["-c", "sleep 41; :", "hunter2"]);
        assert!(!row.exe.contains('c') && !row.exe.is_empty(), "{}", row.exe);
        assert_eq!(row.args.as_deref(), Some("-c sleep 41; : hunter2"));
    }

    const WAIT: [&str; 3] = [
        "--ignored",
        "--exact",
        "platform::macos::procs::tests::wait_as_a_child",
    ];

    #[test]
    #[ignore = "the child of other tests"]
    fn wait_as_a_child() {
        if std::env::var_os("MADE_UP").is_none() {
            return;
        }
        if std::env::args().any(|arg| arg == "blank") {
            blank_arguments();
        }
        std::thread::sleep(Duration::from_secs(30));
    }

    fn blank_arguments() {
        unsafe extern "C" {
            fn _NSGetArgc() -> *mut c_int;
            fn _NSGetArgv() -> *mut *mut *mut c_char;
        }
        unsafe {
            let argv = std::slice::from_raw_parts(*_NSGetArgv(), *_NSGetArgc() as usize);
            let last = argv[argv.len() - 1];
            let len = last.offset_from(argv[1]) as usize + libc::strlen(last);
            std::ptr::write_bytes(argv[1], b'x', len);
        }
    }

    #[test]
    fn a_program_that_joins_its_arguments_shows_no_variable() {
        let program = std::env::current_exe().unwrap();
        let program = program.to_str().unwrap();
        let args = [&WAIT[..], &["blank"]].concat();
        let deadline = Instant::now() + Duration::from_secs(20);
        let shown = loop {
            let row = row_after(Duration::from_millis(200), program, program, &args);
            let shown = row.shown_args().unwrap();
            if shown.starts_with("xx") || Instant::now() > deadline {
                break shown;
            }
        };
        assert!(shown.starts_with("xx") && shown.ends_with(" …"), "{shown}");
        assert!(!shown.contains("MADE_UP"), "{shown}");
    }

    #[test]
    fn a_variable_in_a_shell_command_does_not_hide_what_it_runs() {
        let row = row_started("/bin/sh", "sh", &["-c", "PORT=3 sleep 61; :"]);
        let label = crate::names::describe(&row);
        assert_eq!(
            (label.title(), label.detail()),
            ("Shell command", Some("sleep"))
        );
    }

    #[test]
    fn arguments_too_long_to_read_whole_are_not_shown() {
        let program = std::env::current_exe().unwrap();
        let name = program.file_name().unwrap().to_str().unwrap();
        let long = "/hunter2 ".repeat((1 << 20) / 9 - 40);
        for cut in 0..9 {
            let args = [&WAIT[..], &[&long[cut..]]].concat();
            let row = row_started(program.to_str().unwrap(), "x", &args);
            assert_eq!((row.exe.as_str(), row.args), (name, None));
        }
    }
}

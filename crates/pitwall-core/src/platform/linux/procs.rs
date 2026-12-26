use std::collections::HashMap;
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::collector::{
    AgentProc, AllowedEnv, CollectError, Collector, Ctx, Demand, Partial, ProcessSample,
};
use crate::platform::invocation::{Comm, Invocation, invocation};
use crate::settings::DaemonSettings;
use crate::snapshot::process::join_args;
use crate::snapshot::{Harness, ProcKey, Process};
use crate::units::{Bytes, BytesPerSec, Cores, Pid, UnixMillis};

const COMM_LEN: usize = 15;
const PF_KTHREAD: u32 = 0x0020_0000;

pub struct ProcsCollector {
    root: PathBuf,
    clock: Option<Clock>,
    seen: HashMap<ProcKey, Seen>,
}

#[derive(Clone, Copy)]
struct Clock {
    ticks_per_sec: u64,
    btime_ms: u64,
}

struct Seen {
    ticks: u64,
    io: Option<IoBytes>,
    ident: Ident,
}

struct Ident {
    comm: String,
    exe: String,
    argc: u16,
    args: Option<String>,
    args_end: Option<u16>,
    agent: Option<Box<(Harness, AllowedEnv)>>,
}

impl ProcsCollector {
    pub fn new(_settings: &DaemonSettings) -> Self {
        Self::with_root(PathBuf::from("/proc"))
    }

    fn with_root(root: PathBuf) -> Self {
        Self {
            root,
            clock: None,
            seen: HashMap::new(),
        }
    }

    fn clock(&mut self) -> Result<Clock, CollectError> {
        if let Some(clock) = self.clock {
            return Ok(clock);
        }
        let stat =
            fs::read_to_string(self.root.join("stat")).map_err(|_| CollectError::Unsupported)?;
        let btime = parse_btime(&stat).ok_or(CollectError::Unsupported)?;
        let ticks = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
        let clock = Clock {
            ticks_per_sec: if ticks > 0 { ticks as u64 } else { 100 },
            btime_ms: btime * 1000,
        };
        self.clock = Some(clock);
        Ok(clock)
    }
}

impl Collector for ProcsCollector {
    fn name(&self) -> &'static str {
        "procs"
    }

    fn cadence(&self, demand: &Demand) -> Option<Duration> {
        demand.interval(Duration::from_secs(2), Duration::from_secs(10))
    }

    fn sample(&mut self, ctx: &Ctx, out: &mut Vec<Partial>) -> Result<(), CollectError> {
        let clock = self.clock()?;
        let secs = ctx.dt.map(|dt| dt.as_secs_f64()).filter(|secs| *secs > 0.0);
        let mut seen = HashMap::with_capacity(self.seen.len());
        let mut rows = Vec::with_capacity(self.seen.len());
        let mut agents = Vec::new();

        for pid in pids(&self.root)? {
            let dir = self.root.join(pid.0.to_string());
            let Some(stat) = read(&dir.join("stat")).and_then(|text| parse_stat(&text)) else {
                continue;
            };
            if stat.flags & PF_KTHREAD != 0 {
                continue;
            }
            let Some(status) = read(&dir.join("status")).and_then(|text| parse_status(&text))
            else {
                continue;
            };
            let key = ProcKey {
                pid,
                start: stat.starttime,
            };
            let (before_ticks, before_io, ident) = match self.seen.remove(&key) {
                Some(prev) if prev.ident.comm == stat.comm => (prev.ticks, prev.io, prev.ident),
                Some(prev) => (prev.ticks, prev.io, read_ident(&dir, &stat.comm)),
                None => (0, None, read_ident(&dir, &stat.comm)),
            };
            let ticks = stat.utime + stat.stime;
            let io = read(&dir.join("io")).and_then(|text| parse_io(&text));

            if let Some(secs) = secs {
                let used = ticks.saturating_sub(before_ticks) as f64 / clock.ticks_per_sec as f64;
                let rate = |now: Option<u64>, before: Option<u64>| {
                    let delta = now?.checked_sub(before?)?;
                    Some(BytesPerSec((delta as f64 / secs) as u64))
                };
                if ident.agent.is_some() {
                    agents.push((key, stat.tty_nr));
                }
                rows.push(Process {
                    key,
                    ppid: Pid(stat.ppid),
                    pgid: Pid(stat.pgrp),
                    uid: status.uid,
                    started_at: UnixMillis(
                        clock.btime_ms + stat.starttime * 1000 / clock.ticks_per_sec,
                    ),
                    exe: ident.exe.clone(),
                    argc: ident.argc,
                    args: ident.args.clone(),
                    args_end: ident.args_end,
                    cpu: Cores((used / secs) as f32),
                    mem: Bytes(status.rss_kib * 1024),
                    power: None,
                    disk_read: rate(io.map(|io| io.read), before_io.map(|io| io.read)),
                    disk_write: rate(io.map(|io| io.write), before_io.map(|io| io.write)),
                });
            }
            seen.insert(key, Seen { ticks, io, ident });
        }
        self.seen = seen;

        if secs.is_none() {
            return Ok(());
        }
        rows.sort_by_key(|row| row.key);
        let agents = agents
            .into_iter()
            .filter_map(|(key, tty_nr)| {
                let (harness, env) = self.seen.get(&key)?.ident.agent.as_deref()?;
                let dir = self.root.join(key.pid.0.to_string());
                agent_proc(&dir, key, *harness, env, tty_nr, &rows)
            })
            .collect();
        out.push(Partial::Processes(ProcessSample {
            at: ctx.wall,
            rows,
            agents,
        }));
        Ok(())
    }
}

fn agent_proc(
    dir: &Path,
    key: ProcKey,
    harness: Harness,
    env: &AllowedEnv,
    tty_nr: i32,
    rows: &[Process],
) -> Option<AgentProc> {
    let cwd = fs::read_link(dir.join("cwd")).ok()?;
    let tty = tty_name(tty_nr);
    Some(AgentProc {
        key,
        harness,
        cwd,
        config_dir: crate::harness::config_dir(harness, env),
        terminal: crate::terminal::detect(env, tty.as_deref(), &ancestors(key.pid, rows)),
    })
}

fn ancestors(pid: Pid, rows: &[Process]) -> Vec<String> {
    let by_pid: HashMap<Pid, &Process> = rows.iter().map(|row| (row.key.pid, row)).collect();
    let mut names = Vec::new();
    let mut current = by_pid.get(&pid).map(|row| row.ppid);
    while let Some(ppid) = current {
        let Some(parent) = by_pid.get(&ppid) else {
            break;
        };
        if names.len() >= 64 {
            break;
        }
        names.push(parent.exe.clone());
        current = Some(parent.ppid).filter(|next| *next != ppid);
    }
    names
}

fn read_ident(dir: &Path, comm: &str) -> Ident {
    let argv = fs::read(dir.join("cmdline"))
        .map(|bytes| split_nul(&bytes))
        .unwrap_or_default();
    let path = fs::read_link(dir.join("exe")).unwrap_or_default();
    let path = path.to_string_lossy();
    let path = path.strip_suffix(" (deleted)").unwrap_or(&path);
    let name = Comm {
        name: comm,
        is_cut: comm.len() == COMM_LEN,
    };
    let Invocation { exe, argv } = invocation(path, name, argv);
    let rest = argv.get(1..).unwrap_or_default();
    let agent = crate::harness::identify(&exe, &argv).map(|harness| {
        let env = fs::read(dir.join("environ")).map(|bytes| allowed_env(&bytes));
        Box::new((harness, env.unwrap_or_default()))
    });
    let (args, args_end) = join_args(rest);
    Ident {
        comm: comm.to_string(),
        exe,
        argc: u16::try_from(rest.len()).unwrap_or(u16::MAX),
        args,
        args_end,
        agent,
    }
}

fn split_nul(bytes: &[u8]) -> Vec<String> {
    let bytes = bytes.strip_suffix(b"\0").unwrap_or(bytes);
    if bytes.is_empty() {
        return Vec::new();
    }
    bytes
        .split(|byte| *byte == 0)
        .map(|part| String::from_utf8_lossy(part).into_owned())
        .collect()
}

pub fn environment(pid: u32) -> Option<AllowedEnv> {
    let bytes = fs::read(format!("/proc/{pid}/environ")).ok()?;
    Some(allowed_env(&bytes))
}

fn allowed_env(bytes: &[u8]) -> AllowedEnv {
    AllowedEnv::from_vars(bytes.split(|byte| *byte == 0).filter_map(|entry| {
        let eq = entry.iter().position(|byte| *byte == b'=')?;
        let key = std::str::from_utf8(&entry[..eq]).ok()?;
        let value = std::str::from_utf8(&entry[eq + 1..]).ok()?;
        Some((key, value))
    }))
}

pub(super) fn pids(root: &Path) -> Result<Vec<Pid>, CollectError> {
    let entries = fs::read_dir(root).map_err(|error| CollectError::Transient(error.to_string()))?;
    let mut pids: Vec<Pid> = entries
        .filter_map(|entry| {
            let name = entry.ok()?.file_name();
            parse_pid(&name)
        })
        .collect();
    pids.sort_unstable();
    Ok(pids)
}

fn parse_pid(name: &OsStr) -> Option<Pid> {
    name.to_str()?.parse().ok().map(Pid)
}

pub(super) fn read(path: &Path) -> Option<String> {
    fs::read_to_string(path).ok()
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Stat {
    pub comm: String,
    pub ppid: u32,
    pub pgrp: u32,
    pub tty_nr: i32,
    pub flags: u32,
    pub utime: u64,
    pub stime: u64,
    pub starttime: u64,
}

pub(super) fn parse_stat(text: &str) -> Option<Stat> {
    let open = text.find('(')?;
    let close = text.rfind(')')?;
    let comm = text.get(open + 1..close)?.to_string();
    let fields: Vec<&str> = text.get(close + 1..)?.split_ascii_whitespace().collect();
    let field = |n: usize| fields.get(n - 3).copied();
    Some(Stat {
        comm,
        ppid: field(4)?.parse().ok()?,
        pgrp: field(5)?.parse().ok()?,
        tty_nr: field(7)?.parse().ok()?,
        flags: field(9)?.parse().ok()?,
        utime: field(14)?.parse().ok()?,
        stime: field(15)?.parse().ok()?,
        starttime: field(22)?.parse().ok()?,
    })
}

#[derive(Debug, PartialEq, Eq)]
struct Status {
    uid: u32,
    rss_kib: u64,
}

fn parse_status(text: &str) -> Option<Status> {
    let mut uid = None;
    let mut rss_kib = 0;
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("Uid:") {
            uid = rest.split_ascii_whitespace().next()?.parse().ok();
        } else if let Some(rest) = line.strip_prefix("VmRSS:") {
            rss_kib = rest.split_ascii_whitespace().next()?.parse().ok()?;
        }
    }
    Some(Status { uid: uid?, rss_kib })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct IoBytes {
    read: u64,
    write: u64,
}

fn parse_io(text: &str) -> Option<IoBytes> {
    let value = |name: &str| {
        text.lines()
            .find_map(|line| line.strip_prefix(name)?.strip_prefix(':'))
            .and_then(|rest| rest.trim().parse().ok())
    };
    Some(IoBytes {
        read: value("read_bytes")?,
        write: value("write_bytes")?,
    })
}

fn parse_btime(text: &str) -> Option<u64> {
    text.lines()
        .find_map(|line| line.strip_prefix("btime "))
        .and_then(|rest| rest.trim().parse().ok())
}

fn tty_name(tty_nr: i32) -> Option<String> {
    let dev = tty_nr as u32;
    let major = (dev >> 8) & 0xfff;
    let minor = (dev & 0xff) | ((dev >> 12) & 0xfff00);
    match major {
        0 => None,
        136..=143 => Some(format!("/dev/pts/{}", (major - 136) * 256 + minor)),
        4 if minor < 64 => Some(format!("/dev/tty{minor}")),
        _ => None,
    }
}

#[cfg(test)]
pub(super) mod fake {
    use std::fs;
    use std::os::unix::fs::symlink;
    use std::path::{Path, PathBuf};

    pub const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/linux-procs");

    pub fn fixture(name: &str) -> String {
        fs::read_to_string(Path::new(FIXTURES).join(name)).unwrap()
    }

    pub struct FakeProc {
        pub dir: tempfile::TempDir,
    }

    pub struct FakePid<'a> {
        pub pid: u32,
        pub comm: &'a str,
        pub ppid: u32,
        pub ticks: u64,
        pub start: u64,
        pub argv: &'a [&'a str],
    }

    impl FakeProc {
        pub fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            fs::write(dir.path().join("stat"), "cpu  1 2 3 4\nbtime 1766000000\n").unwrap();
            fs::create_dir(dir.path().join("net")).unwrap();
            Self { dir }
        }

        pub fn root(&self) -> PathBuf {
            self.dir.path().to_path_buf()
        }

        pub fn pid_dir(&self, pid: u32) -> PathBuf {
            self.dir.path().join(pid.to_string())
        }

        pub fn spawn(&self, p: &FakePid) {
            let dir = self.pid_dir(p.pid);
            fs::create_dir_all(dir.join("fd")).unwrap();
            fs::write(
                dir.join("stat"),
                format!(
                    "{} ({}) S {} {} {} 0 -1 4194560 0 0 0 0 {} 0 0 0 20 0 1 0 {} 0 0\n",
                    p.pid, p.comm, p.ppid, p.pid, p.ppid, p.ticks, p.start
                ),
            )
            .unwrap();
            fs::write(dir.join("status"), fixture("status")).unwrap();
            let mut cmdline = p.argv.join("\0");
            if !cmdline.is_empty() {
                cmdline.push('\0');
            }
            fs::write(dir.join("cmdline"), cmdline).unwrap();
        }

        pub fn set_ticks(&self, p: &FakePid, ticks: u64) {
            self.spawn(&FakePid { ticks, ..*p });
        }

        pub fn write(&self, relative: &str, contents: &str) {
            fs::write(self.dir.path().join(relative), contents).unwrap();
        }

        pub fn link(&self, relative: &str, target: &str) {
            symlink(target, self.dir.path().join(relative)).unwrap();
        }

        pub fn kill(&self, pid: u32) {
            fs::remove_dir_all(self.pid_dir(pid)).unwrap();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::fake::{FakePid, FakeProc, fixture};
    use super::*;

    fn ctx(dt: Option<Duration>) -> Ctx<'static> {
        Ctx {
            now: Instant::now(),
            wall: UnixMillis(1_766_000_100_000),
            dt,
            agent_dirs: &[],
        }
    }

    fn sample(collector: &mut ProcsCollector, dt: Option<Duration>) -> Option<ProcessSample> {
        let mut out = Vec::new();
        collector.sample(&ctx(dt), &mut out).unwrap();
        match out.pop() {
            Some(Partial::Processes(sample)) => Some(sample),
            None => None,
            Some(other) => panic!("unexpected partial {other:?}"),
        }
    }

    const SHELL: FakePid = FakePid {
        pid: 300,
        comm: "bash",
        ppid: 1,
        ticks: 50,
        start: 9000,
        argv: &["-bash"],
    };
    const SERVER: FakePid = FakePid {
        pid: 412,
        comm: "node",
        ppid: 300,
        ticks: 100,
        start: 12_000,
        argv: &["/usr/bin/node", "server.js", "--port", "8080"],
    };

    #[test]
    fn stat_is_read_from_the_last_parenthesis() {
        let stat = parse_stat(&fixture("stat")).unwrap();
        assert_eq!(
            stat,
            Stat {
                comm: "claude (node) x".into(),
                ppid: 4100,
                pgrp: 4242,
                tty_nr: 34819,
                flags: 4_194_304,
                utime: 350,
                stime: 120,
                starttime: 987_654,
            }
        );
    }

    #[test]
    fn environ_keeps_only_allowlisted_variables() {
        let env = allowed_env(fixture("environ").as_bytes());
        assert_eq!(
            env,
            AllowedEnv {
                tmux: Some("/tmp/tmux-1000/default,3101,0".into()),
                tmux_pane: Some("%7".into()),
                claude_config_dir: Some("/home/dev/.claude-work".into()),
                ..AllowedEnv::default()
            }
        );
    }

    #[test]
    fn tty_nr_names_pseudo_terminals_and_consoles() {
        assert_eq!(tty_name(34819).as_deref(), Some("/dev/pts/3"));
        assert_eq!(tty_name((137 << 8) | 5).as_deref(), Some("/dev/pts/261"));
        assert_eq!(tty_name((4 << 8) | 2).as_deref(), Some("/dev/tty2"));
        assert_eq!(tty_name(0), None);
    }

    fn titled(exe: &str, comm: &str, title: &str) -> Ident {
        let fake = FakeProc::new();
        fake.spawn(&FakePid {
            comm,
            argv: &[title],
            ..SERVER
        });
        fake.link("412/exe", exe);
        read_ident(&fake.pid_dir(SERVER.pid), comm)
    }

    #[test]
    fn a_rewritten_title_puts_only_its_program_in_exe() {
        let title = "npm exec mcp-remote https://host.test/v1/hunter2";
        let ident = titled("/usr/bin/node", "npm exec mcp-re", title);
        assert_eq!(ident.exe, "npm");
        assert_eq!(
            ident.args.as_deref(),
            Some("exec mcp-remote https://host.test/v1/hunter2")
        );

        let chrome = "/opt/google/chrome/chrome --type=renderer --key a/hunter2";
        let ident = titled("/opt/google/chrome/chrome", "chrome", chrome);
        assert_eq!(ident.exe, "chrome");
    }

    #[test]
    fn an_empty_argv0_leaves_the_name_to_the_kernel() {
        let fake = FakeProc::new();
        fake.link("exe", "/usr/bin/yes");
        for (cmdline, args) in [("\0hunter2\0", "hunter2"), ("\0\0k\0", " k")] {
            fake.write("cmdline", cmdline);
            fake.write("environ", "KEY=hunter3\0");
            let ident = read_ident(&fake.root(), "yes");
            assert_eq!(ident.exe, "yes");
            assert_eq!(ident.args.as_deref(), Some(args));
        }
        fake.write("cmdline", "\0");
        assert_eq!(read_ident(&fake.root(), "yes").args, None);
    }

    #[test]
    fn a_process_without_argv_is_named_by_comm() {
        let fake = FakeProc::new();
        fake.spawn(&FakePid {
            argv: &[],
            ..SERVER
        });

        let ident = read_ident(&fake.pid_dir(SERVER.pid), "zombie");
        assert_eq!(
            (ident.exe.as_str(), ident.argc, ident.args),
            ("zombie", 0, None)
        );
    }

    #[test]
    fn first_sample_primes_and_the_second_reports_cpu_and_rows() {
        let fake = FakeProc::new();
        fake.spawn(&SHELL);
        fake.spawn(&SERVER);
        let mut collector = ProcsCollector::with_root(fake.root());

        assert_eq!(sample(&mut collector, None), None);

        fake.set_ticks(&SERVER, SERVER.ticks + 200);
        let ticks = collector.clock.unwrap().ticks_per_sec as f32;
        let got = sample(&mut collector, Some(Duration::from_secs(2))).unwrap();

        let keys: Vec<_> = got.rows.iter().map(|row| row.key).collect();
        assert_eq!(
            keys,
            [
                ProcKey {
                    pid: Pid(300),
                    start: 9000
                },
                ProcKey {
                    pid: Pid(412),
                    start: 12_000
                },
            ]
        );
        let server = &got.rows[1];
        assert_eq!(server.exe, "node");
        assert_eq!(server.argc, 3);
        assert_eq!(server.args.as_deref(), Some("server.js --port 8080"));
        assert_eq!(server.ppid, Pid(300));
        assert_eq!(server.uid, 1000);
        assert_eq!(server.mem, Bytes(204_800 * 1024));
        assert_eq!(server.cpu, Cores(200.0 / ticks / 2.0));
        assert_eq!(
            server.started_at,
            UnixMillis(1_766_000_000_000 + 12_000 * 1000 / ticks as u64)
        );
        assert_eq!(got.rows[0].exe, "bash");
        assert_eq!(got.rows[0].cpu, Cores(0.0));
        assert_eq!(got.at, UnixMillis(1_766_000_100_000));
    }

    #[test]
    fn disk_rates_need_two_readings_of_io() {
        let fake = FakeProc::new();
        fake.spawn(&SERVER);
        let io =
            |read: u64, write: u64| format!("rchar: 1\nread_bytes: {read}\nwrite_bytes: {write}\n");
        fake.write("412/io", &io(1000, 0));
        let mut collector = ProcsCollector::with_root(fake.root());
        sample(&mut collector, None);

        fake.write("412/io", &io(5000, 2000));
        let got = sample(&mut collector, Some(Duration::from_secs(2))).unwrap();
        assert_eq!(got.rows[0].disk_read, Some(BytesPerSec(2000)));
        assert_eq!(got.rows[0].disk_write, Some(BytesPerSec(1000)));

        fake.write("412/io", "");
        let got = sample(&mut collector, Some(Duration::from_secs(2))).unwrap();
        assert_eq!(
            (got.rows[0].disk_read, got.rows[0].disk_write),
            (None, None)
        );
    }

    #[test]
    fn a_reused_pid_is_a_new_process() {
        let fake = FakeProc::new();
        fake.spawn(&SERVER);
        let mut collector = ProcsCollector::with_root(fake.root());
        sample(&mut collector, None);

        fake.kill(SERVER.pid);
        let reused = FakePid {
            comm: "python3",
            start: 20_000,
            ticks: 7,
            argv: &["/usr/bin/python3", "app.py"],
            ..SERVER
        };
        fake.spawn(&reused);
        let got = sample(&mut collector, Some(Duration::from_secs(2))).unwrap();
        assert_eq!(got.rows.len(), 1);
        assert_eq!(got.rows[0].key.start, 20_000);
        assert_eq!(got.rows[0].exe, "python3");
        assert_eq!(collector.seen.len(), 1);
    }

    #[test]
    fn an_exec_under_the_same_key_is_read_again() {
        let fake = FakeProc::new();
        let shim = FakePid {
            comm: "bash",
            argv: &["bash", "/home/u/.local/shims/claude"],
            ..SERVER
        };
        fake.spawn(&shim);
        let mut collector = ProcsCollector::with_root(fake.root());
        sample(&mut collector, None);

        fake.spawn(&SERVER);
        let got = sample(&mut collector, Some(Duration::from_secs(2))).unwrap();
        assert_eq!(got.rows[0].exe, "node");
        assert_eq!(got.rows[0].argc, 3);
    }

    #[test]
    fn kernel_threads_and_unreadable_entries_are_skipped() {
        let fake = FakeProc::new();
        fake.spawn(&SERVER);
        fake.write(
            "412/stat",
            "412 (kworker/0:1) I 2 0 0 0 -1 69238880 0 0 0 0 0 0 0 0 20 0 1 0 50 0 0\n",
        );
        fs::create_dir(fake.pid_dir(500)).unwrap();
        fs::create_dir(fake.dir.path().join("self-ish")).unwrap();
        let mut collector = ProcsCollector::with_root(fake.root());
        sample(&mut collector, None);

        let got = sample(&mut collector, Some(Duration::from_secs(2))).unwrap();
        assert!(got.rows.is_empty());
    }

    #[test]
    fn sample_reports_an_agent_identified_from_argv() {
        let fake = FakeProc::new();
        fake.spawn(&SHELL);
        let agent = FakePid {
            pid: 500,
            comm: "node",
            ppid: SHELL.pid,
            ticks: 0,
            start: 15_000,
            argv: &["/usr/bin/node", "/home/dev/.local/bin/claude", "--resume"],
        };
        fake.spawn(&agent);
        fake.spawn(&SERVER);
        fake.link("500/cwd", "/home/dev/work/app");
        fake.write("500/environ", &fixture("environ"));
        let mut collector = ProcsCollector::with_root(fake.root());
        sample(&mut collector, None);

        let got = sample(&mut collector, Some(Duration::from_secs(2))).unwrap();
        let agents: Vec<_> = got
            .agents
            .iter()
            .map(|agent| {
                (
                    agent.key.pid,
                    agent.harness,
                    agent.cwd.clone(),
                    agent.config_dir.clone(),
                )
            })
            .collect();
        assert_eq!(
            agents,
            [(
                Pid(500),
                Harness::ClaudeCode,
                PathBuf::from("/home/dev/work/app"),
                Some(PathBuf::from("/home/dev/.claude-work")),
            )]
        );
        assert_eq!(ancestors(Pid(500), &got.rows), ["bash"]);
    }

    #[test]
    fn missing_proc_is_unsupported() {
        let fake = FakeProc::new();
        let mut collector = ProcsCollector::with_root(fake.root().join("absent"));
        let result = collector.sample(&ctx(None), &mut Vec::new());
        assert_eq!(result, Err(CollectError::Unsupported));
    }

    #[test]
    fn keys_match_the_ones_kill_rechecks() {
        let mut collector = ProcsCollector::new(&DaemonSettings::default());
        sample(&mut collector, None);
        let got = sample(&mut collector, Some(Duration::from_millis(1))).unwrap();
        let me = Pid(std::process::id());
        let row = got.rows.iter().find(|row| row.key.pid == me).unwrap();
        assert_eq!(Some(row.key), crate::kill::process_key(me));
    }
}

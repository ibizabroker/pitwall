#![cfg(target_os = "macos")]

use std::fs::{self, File};
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

const PITWALL: &str = env!("CARGO_BIN_EXE_pitwall");
const WATCH: &[u8] = br#"{"v":1,"req":{"op":"watch","demand":{"focused":true,"processes":"sessions_only","usage_visible":true}}}
"#;

struct Seen {
    starts: usize,
    by_child: String,
}

fn run_daemon(memory_mode: Option<&str>) -> Seen {
    let dir = tempfile::tempdir().unwrap();
    let path = |name: &str| dir.path().join(name);
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
    fs::create_dir(path(".claude")).unwrap();
    fs::write(path(".claude/settings.json"), "{}").unwrap();
    fs::create_dir_all(path(".config/pitwall")).unwrap();
    fs::write(path(".config/pitwall/config.toml"), "live_checks = false\n").unwrap();
    fs::write(path("config.toml"), "live_checks = true\n").unwrap();
    let report = r#"echo "${MallocSpaceEfficient-unset} ${PITWALL_RESTARTED-unset}""#;
    let claude = format!("#!/bin/sh\n{report} > \"$HOME/seen\"\n");
    fs::write(path("claude"), claude).unwrap();
    fs::set_permissions(path("claude"), fs::Permissions::from_mode(0o700)).unwrap();

    let mut daemon = Command::new(PITWALL)
        .arg("--config")
        .arg(path("config.toml"))
        .arg("daemon")
        .env_clear()
        .env("HOME", dir.path())
        .env("PATH", dir.path())
        .env("PITWALL_SOCKET", path("daemon.sock"))
        .env("PITWALL_STATE_DIR", path("state"))
        .env("DYLD_PRINT_LIBRARIES", "1")
        .envs(memory_mode.map(|mode| ("MallocSpaceEfficient", mode)))
        .stderr(File::create(path("log")).unwrap())
        .spawn()
        .unwrap();
    let by_child = wait_for(|| UnixStream::connect(path("daemon.sock")).ok()).and_then(|viewer| {
        (&viewer).write_all(WATCH).unwrap();
        wait_for(|| {
            let seen = fs::read_to_string(path("seen")).ok()?;
            Some(seen.strip_suffix('\n')?.to_owned())
        })
    });
    daemon.kill().unwrap();
    daemon.wait().unwrap();
    let by_child = by_child.expect("the daemon never started the child");
    let starts = starts(&path("log"), daemon.id());
    Seen { starts, by_child }
}

fn wait_for<T>(mut ready: impl FnMut() -> Option<T>) -> Option<T> {
    let deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < deadline {
        if let Some(value) = ready() {
            return Some(value);
        }
        thread::sleep(Duration::from_millis(20));
    }
    None
}

fn starts(log: &Path, pid: u32) -> usize {
    let log = fs::read_to_string(log).unwrap();
    let by_pid = format!("dyld[{pid}]: ");
    log.lines()
        .filter(|line| line.starts_with(&by_pid) && line.ends_with(PITWALL))
        .count()
}

#[test]
fn pitwall_restarts_once_in_place_and_hides_it_from_its_children() {
    let seen = run_daemon(None);
    assert_eq!(seen.starts, 2);
    assert_eq!(seen.by_child, "unset unset");
}

#[test]
fn a_memory_mode_the_user_chose_is_kept_and_passed_on() {
    let seen = run_daemon(Some("0"));
    assert_eq!(seen.starts, 1);
    assert_eq!(seen.by_child, "0 unset");
}

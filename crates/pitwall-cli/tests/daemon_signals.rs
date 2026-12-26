use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::process::{Child, Command};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use libc::{SIGHUP, SIGINT, SIGTERM};

const WATCH: &[u8] = br#"{"v":1,"req":{"op":"watch","demand":{"focused":true,"processes":"sessions_only","usage_visible":true}}}
"#;
const FAKE_CLAUDE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/signals");

fn watched(home: &tempfile::TempDir, shell: &str) -> (Child, BufReader<UnixStream>) {
    let path = |name: &str| home.path().join(name);
    fs::set_permissions(home.path(), fs::Permissions::from_mode(0o700)).unwrap();
    fs::create_dir(path(".claude")).unwrap();
    fs::write(path(".claude/settings.json"), "{}").unwrap();
    fs::write(path("config.toml"), "live_checks = true\n").unwrap();
    let now = SystemTime::UNIX_EPOCH.elapsed().unwrap().as_millis();
    let limit = r#""five_hour":{"utilization":40,"resets_at":"2099-01-01T00:00:00Z"}"#;
    let usage = format!(r#"{{"fetchedAtMs":{now},"utilization":{{{limit}}}}}"#);
    let account = format!(r#"{{"cachedUsageUtilization":{usage}}}"#);
    fs::write(path(".claude.json"), account).unwrap();
    let daemon = Command::new("/bin/sh")
        .args(["-c", &format!("{shell} exec \"$0\" \"$@\"")])
        .args([env!("CARGO_BIN_EXE_pitwall"), "--idle-exit=5s", "--config"])
        .args([path("config.toml").as_os_str(), "daemon".as_ref()])
        .env_clear()
        .env("HOME", home.path())
        .env("PATH", FAKE_CLAUDE)
        .env("PITWALL_SOCKET", path("daemon.sock"))
        .env("PITWALL_STATE_DIR", path("state"))
        .spawn()
        .unwrap();
    let mut viewer = BufReader::new(wait_for(|| UnixStream::connect(path("daemon.sock")).ok()));
    viewer.get_ref().write_all(WATCH).unwrap();
    assert!(viewer.read_line(&mut String::new()).unwrap() > 0);
    (daemon, viewer)
}

fn send(daemon: &Child, signal: libc::c_int) {
    assert_eq!(unsafe { libc::kill(daemon.id() as i32, signal) }, 0);
}

fn wait_for<T>(mut ready: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        if let Some(value) = ready() {
            return value;
        }
        assert!(Instant::now() < deadline, "nothing after 20 s");
        thread::sleep(Duration::from_millis(5));
    }
}

fn assert_saved_and_left(home: &tempfile::TempDir, daemon: &mut Child) {
    let status = wait_for(|| daemon.try_wait().unwrap());
    assert!(status.success(), "{status}");
    assert!(!home.path().join("daemon.sock").exists());
    let saved = fs::read_to_string(home.path().join("state/history.jsonl")).unwrap();
    assert!(saved.contains("\"reading\""), "{saved}");
}

#[test]
fn a_signal_to_stop_saves_first_and_a_program_it_started_still_ends_on_one() {
    for signal in [SIGTERM, SIGINT, SIGHUP] {
        let home = tempfile::tempdir().unwrap();
        let (mut daemon, _viewer) = watched(&home, "");
        let seen = || fs::read_to_string(home.path().join("seen")).ok();
        let status = wait_for(|| seen().filter(|status| status.ends_with('\n')));
        assert_eq!(status, "143\n");
        send(&daemon, signal);
        send(&daemon, SIGTERM);
        assert_saved_and_left(&home, &mut daemon);
    }
}

#[test]
fn a_daemon_under_nohup_outlives_its_terminal() {
    let home = tempfile::tempdir().unwrap();
    let (mut daemon, mut viewer) = watched(&home, "trap '' HUP;");
    send(&daemon, SIGHUP);
    for _ in 0..2 {
        assert!(viewer.read_line(&mut String::new()).unwrap() > 0);
    }
    send(&daemon, SIGTERM);
    assert_saved_and_left(&home, &mut daemon);
}

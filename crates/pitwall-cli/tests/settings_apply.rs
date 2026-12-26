use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

use clap::Parser;
use pitwall_cli::config::{Change, Config, ConfigArgs, ThemeChoice, load};
use pitwall_core::client::Client;
use pitwall_core::protocol::ViewDemand;
use pitwall_core::snapshot::ProcScope;

#[derive(Parser)]
struct Cli {
    #[command(flatten)]
    config: ConfigArgs,
}

#[test]
fn a_saved_setting_reaches_the_daemon_and_every_viewer_stays() {
    let dir = tempfile::tempdir().unwrap();
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let file = dir.path().join("config.toml");
    fs::write(&file, "live_checks = false\n").unwrap();
    let socket = dir.path().join("daemon.sock");
    unsafe { std::env::set_var("PITWALL_SOCKET", &socket) };
    let args = ["pitwall", "--config", file.to_str().unwrap()];
    let mut config = load(&Cli::parse_from(args).config).unwrap();
    let tell = |config: &Config| Client::configure(&socket, &config.daemon.saved).unwrap();
    assert!(!tell(&config), "there is no daemon to take it yet");

    let mut daemon = Command::new(env!("CARGO_BIN_EXE_pitwall"))
        .args([&args[1..], &["daemon"]].concat())
        .env_clear()
        .env("PITWALL_SOCKET", &socket)
        .env("PITWALL_STATE_DIR", dir.path().join("state"))
        .env("HOME", dir.path())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while UnixStream::connect(&socket).is_err() {
        assert!(Instant::now() < deadline, "the daemon never listened");
        thread::sleep(Duration::from_millis(20));
    }
    let mut viewers = [(); 2].map(|()| {
        let client = Client::connect(&config.daemon, config.path.as_deref()).unwrap();
        let demand = ViewDemand {
            focused: true,
            processes: ProcScope::SessionsOnly,
            usage_visible: false,
        };
        client.watch(demand).unwrap()
    });

    for change in [
        Change::Theme(ThemeChoice::Paper),
        Change::Interval(Duration::from_millis(200)),
        Change::Interval(Duration::from_secs(1)),
        Change::Interval(Duration::from_millis(300)),
    ] {
        config = config.change(change).unwrap();
        assert!(tell(&config));
    }
    for viewer in &mut viewers {
        let taken = (0..50).any(|_| {
            let snapshot = viewer.recv().expect("still connected");
            assert_eq!(snapshot.pitwall.pid.0, daemon.id());
            snapshot.pitwall.config_hash == config.daemon.config_hash()
        });
        assert!(taken, "the daemon never took the last save");
    }
    daemon.kill().unwrap();
    daemon.wait().unwrap();
}

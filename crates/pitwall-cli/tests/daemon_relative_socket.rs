use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

#[test]
fn a_relative_socket_path_resolves_against_the_working_directory() {
    let dir = tempfile::tempdir().unwrap();
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let mut daemon = Command::new(env!("CARGO_BIN_EXE_pitwall"))
        .args(["--idle-exit=30s", "daemon"])
        .current_dir(dir.path())
        .env_clear()
        .env("HOME", dir.path())
        .env("PITWALL_SOCKET", "daemon.sock")
        .env("PITWALL_STATE_DIR", "state")
        .spawn()
        .unwrap();
    let socket = dir.path().join("daemon.sock");
    let deadline = Instant::now() + Duration::from_secs(10);
    let stream = loop {
        if let Ok(stream) = UnixStream::connect(&socket) {
            break stream;
        }
        assert!(
            Instant::now() < deadline && daemon.try_wait().unwrap().is_none(),
            "the daemon never listened on {}",
            socket.display()
        );
        thread::sleep(Duration::from_millis(20));
    };
    (&stream)
        .write_all(b"{\"v\":1,\"req\":{\"op\":\"shutdown\"}}\n")
        .unwrap();
    let mut reply = String::new();
    BufReader::new(&stream).read_line(&mut reply).unwrap();
    assert!(daemon.wait().unwrap().success());
}

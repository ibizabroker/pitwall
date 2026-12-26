use std::process::{Command, Output};

fn pitwall(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_pitwall"))
        .args(args)
        .env("PITWALL_SOCKET", "/nonexistent/pitwall-test.sock")
        .output()
        .expect("failed to run pitwall")
}

#[test]
fn a_named_config_file_that_is_missing_fails_before_any_daemon_contact() {
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("missing.toml");
    let output = pitwall(&["--config", missing.to_str().unwrap(), "line"]);
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("missing.toml"), "{stderr}");
}

#[test]
fn a_bad_value_names_the_file_and_the_key() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    std::fs::write(&path, "interval = '5 parsecs'\n").unwrap();
    let output = pitwall(&["--config", path.to_str().unwrap(), "line"]);
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("config.toml") && stderr.contains("interval"),
        "{stderr}"
    );
}

#[test]
fn bad_flag_values_are_usage_errors() {
    for args in [
        ["--thresholds", "60"],
        ["--interval", "0"],
        ["--interval", "fast"],
        ["--interval", "4000000000000000000s"],
    ] {
        let output = pitwall(&args);
        assert_eq!(output.status.code(), Some(2), "{args:?}");
    }
}

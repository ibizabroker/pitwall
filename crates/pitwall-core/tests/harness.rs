use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write};
use std::os::unix::fs::symlink;
use std::path::Path;
use std::process::Command;

use pitwall_core::harness::day::local_midnight;
use pitwall_core::harness::{
    JsonlTail, identify, parse_timestamp, read_capped, read_changed, stamp,
};
use pitwall_core::snapshot::Harness;

fn append(path: &Path, bytes: &str) {
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .unwrap();
    file.write_all(bytes.as_bytes()).unwrap();
}

fn read(tail: &mut JsonlTail) -> std::io::Result<Vec<String>> {
    let mut lines = Vec::new();
    tail.read_lines(&mut Vec::new(), |line| lines.push(line.to_owned()))?;
    Ok(lines)
}

#[test]
fn read_capped_returns_the_bytes_under_the_cap() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    fs::write(&path, "{\"a\":1}").unwrap();
    assert_eq!(read_capped(&path, 7).unwrap(), b"{\"a\":1}");
    assert_eq!(
        read_capped(&path, 6).unwrap_err().kind(),
        ErrorKind::FileTooLarge
    );
}

#[test]
fn symlinks_and_non_files_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("target.json");
    fs::write(&target, "{}").unwrap();
    let link = dir.path().join("link.json");
    symlink(&target, &link).unwrap();
    assert!(read_capped(&link, 1024).is_err());
    assert!(stamp(&link).is_err());
    assert!(read_capped(dir.path(), 1024).is_err());
    assert!(read(&mut JsonlTail::new(link)).is_err());

    let fifo = dir.path().join("fifo.json");
    let made = Command::new("mkfifo").arg(&fifo).status().unwrap();
    assert!(made.success());
    let refused = read_capped(&fifo, 1024).unwrap_err();
    assert_eq!(refused.kind(), ErrorKind::InvalidInput, "and did not block");
}

#[test]
fn read_changed_skips_a_file_with_the_same_stamp() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.json");
    fs::write(&path, "one").unwrap();
    let (first, bytes) = read_changed(&path, 1024, None).unwrap().unwrap();
    assert_eq!(bytes, b"one");
    assert_eq!(first, stamp(&path).unwrap());
    assert!(read_changed(&path, 1024, Some(first)).unwrap().is_none());

    fs::write(&path, "three").unwrap();
    let (second, bytes) = read_changed(&path, 1024, Some(first)).unwrap().unwrap();
    assert_eq!(bytes, b"three");
    assert_ne!(second, first);
}

#[test]
fn tail_returns_only_complete_new_lines() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("rollout.jsonl");
    append(&path, "{\"n\":1}\n{\"n\":2}\r\n{\"n\":");
    let mut tail = JsonlTail::new(path.clone());
    assert_eq!(read(&mut tail).unwrap(), ["{\"n\":1}", "{\"n\":2}"]);
    assert!(read(&mut tail).unwrap().is_empty());

    append(&path, "3}\n\n{\"n\":4}\n");
    assert_eq!(read(&mut tail).unwrap(), ["{\"n\":3}", "{\"n\":4}"]);
    assert_eq!(tail.offset(), fs::metadata(&path).unwrap().len());
    assert!(!tail.behind());
}

#[test]
fn tail_starts_over_when_the_file_is_replaced_or_truncated() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("session.jsonl");
    append(&path, "{\"old\":1}\n{\"old\":2}\n");
    let mut tail = JsonlTail::new(path.clone());
    assert_eq!(read(&mut tail).unwrap().len(), 2);

    fs::write(&path, "{\"new\":1}\n").unwrap();
    assert_eq!(read(&mut tail).unwrap(), ["{\"new\":1}"]);

    let next = dir.path().join("next.jsonl");
    append(&next, "{\"swapped\":1}\n{\"swapped\":2}\n");
    fs::rename(&next, &path).unwrap();
    assert_eq!(
        read(&mut tail).unwrap(),
        ["{\"swapped\":1}", "{\"swapped\":2}"]
    );
}

#[test]
fn tail_skips_a_line_longer_than_one_read() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("huge.jsonl");
    let huge = "x".repeat(JsonlTail::MAX_READ as usize + 10);
    append(&path, &format!("{huge}\n{{\"n\":1}}\n"));
    let mut tail = JsonlTail::new(path);
    let mut lines = Vec::new();
    for _ in 0..4 {
        lines.extend(read(&mut tail).unwrap());
    }
    assert_eq!(lines, ["{\"n\":1}"]);
}

#[test]
fn tail_returns_lines_that_straddle_read_chunks_whole() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("long.jsonl");
    let lines: Vec<String> = (0..24)
        .map(|n| format!("{{\"n\":{n},\"pad\":\"{}\"}}", "p".repeat(n * 23_003)))
        .collect();
    append(&path, &(lines.join("\n") + "\n"));
    let mut tail = JsonlTail::new(path.clone());
    assert_eq!(read(&mut tail).unwrap(), lines);
    assert_eq!(tail.offset(), fs::metadata(&path).unwrap().len());
}

#[test]
fn a_line_that_is_not_utf8_is_returned_with_its_bad_bytes_replaced() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("session.jsonl");
    fs::write(&path, b"caf\xc3\xa9\nbad \xff\xc3 end\nlast\n").unwrap();
    let lines = read(&mut JsonlTail::new(&*path)).unwrap();
    assert_eq!(lines, ["caf\u{e9}", "bad \u{fffd}\u{fffd} end", "last"]);
}

fn id(name: &str, argv: &[&str]) -> Option<Harness> {
    let argv: Vec<String> = argv.iter().map(|arg| arg.to_string()).collect();
    identify(name, &argv)
}

#[test]
fn agents_are_told_from_their_program_and_arguments() {
    use Harness::{ClaudeCode, Codex, OpenCode};
    let native = "/Users/u/.local/share/claude/versions/2.1.346";
    let script = "/opt/homebrew/lib/node_modules/@anthropic-ai/claude-code/cli.js";
    let opencode = "/opt/homebrew/lib/node_modules/@opencode/cli/bin/opencode.exe";
    let cases: [(&str, &[&str], Harness); 14] = [
        (native, &["claude"], ClaudeCode),
        (native, &[], ClaudeCode),
        ("2.1.346", &["claude", "--resume", "abc"], ClaudeCode),
        (
            "2.1.346",
            &["/Users/u/.local/bin/claude", "--model", "m", "-"],
            ClaudeCode,
        ),
        ("node", &["node", script], ClaudeCode),
        ("node", &["node", "/usr/local/bin/claude", "-c"], ClaudeCode),
        ("claude", &["claude", "update the readme"], ClaudeCode),
        ("codex", &["codex"], Codex),
        ("codex", &["codex", "exec", "fix it"], Codex),
        ("codex", &["codex", "-m", "login", "resume"], Codex),
        ("codex", &["codex", "login page is broken"], Codex),
        (opencode, &["opencode"], OpenCode),
        ("opencode", &["opencode", "/repo"], OpenCode),
        ("opencode", &["opencode", "-s", "serve", "run"], OpenCode),
    ];
    for (name, argv, harness) in cases {
        assert_eq!(id(name, argv), Some(harness), "{name} {argv:?}");
    }
}

#[test]
fn helpers_wrappers_live_checks_and_other_programs_are_not_agents() {
    let live_check = [
        "claude",
        "--print",
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
        "--verbose",
        "--no-session-persistence",
        "--tools",
        "",
    ];
    let cases: [(&str, &[&str]); 16] = [
        ("claude", &live_check),
        ("claude", &["claude", "mcp", "serve"]),
        ("claude", &["claude", "doctor"]),
        ("claude", &["ugrep", "-G", "--hidden", "pattern"]),
        ("2.1.346", &["rg", "--files"]),
        (
            "codex",
            &["codex", "-c", "features.plugins=false", "app-server"],
        ),
        ("codex", &["codex", "--config", "a=b", "login"]),
        ("codex", &["codex", "mcp-server"]),
        ("codex-linux-sandbox", &["codex-linux-sandbox", "--"]),
        ("node", &["node", "/opt/homebrew/bin/codex"]),
        (
            "node",
            &["node", "/usr/lib/node_modules/opencode-ai/bin/opencode"],
        ),
        ("opencode", &["opencode", "service", "start"]),
        ("opencode", &["opencode", "serve"]),
        ("node", &["node", "/srv/app/server.js"]),
        ("zsh", &["-zsh"]),
        ("claude-helper", &[]),
    ];
    for (name, argv) in cases {
        assert_eq!(id(name, argv), None, "{name} {argv:?}");
    }
}

const NESTED: &str = "PITWALL_TEST_IN_ZONE";

const CASES: [(&str, &str, &str); 9] = [
    (
        "America/New_York",
        "2026-12-21T17:00:00-05:00",
        "2026-12-21T00:00:00-05:00",
    ),
    (
        "America/New_York",
        "2026-12-21T00:00:00-05:00",
        "2026-12-21T00:00:00-05:00",
    ),
    (
        "America/New_York",
        "2026-12-20T23:59:59.999-05:00",
        "2026-12-20T00:00:00-05:00",
    ),
    (
        "America/New_York",
        "2026-03-08T23:59:59-04:00",
        "2026-03-08T00:00:00-05:00",
    ),
    (
        "America/New_York",
        "2026-11-01T23:59:59-05:00",
        "2026-11-01T00:00:00-04:00",
    ),
    (
        "Asia/Kathmandu",
        "2026-06-10T00:10:00+05:45",
        "2026-06-10T00:00:00+05:45",
    ),
    (
        "America/Havana",
        "2026-03-08T12:00:00-04:00",
        "2026-03-08T01:00:00-04:00",
    ),
    (
        "Australia/Lord_Howe",
        "2026-04-05T20:00:00+10:30",
        "2026-04-05T00:00:00+11:00",
    ),
    ("UTC", "2026-01-01T00:00:00Z", "2026-01-01T00:00:00Z"),
];

#[test]
fn a_day_begins_at_local_midnight_in_every_zone() {
    if let Ok(case) = std::env::var(NESTED) {
        let (zone, at, midnight) = CASES[case.parse::<usize>().unwrap()];
        let at = parse_timestamp(at).unwrap();
        assert_eq!(
            Some(local_midnight(at)),
            parse_timestamp(midnight),
            "{zone}"
        );
        return;
    }
    for (index, case) in CASES.iter().enumerate() {
        let child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "a_day_begins_at_local_midnight_in_every_zone"])
            .env(NESTED, index.to_string())
            .env("TZ", case.0)
            .output()
            .unwrap();
        let output = String::from_utf8_lossy(&child.stdout);
        assert!(child.status.success(), "{case:?}\n{output}");
        assert!(output.contains("1 passed"), "{output}");
    }
}

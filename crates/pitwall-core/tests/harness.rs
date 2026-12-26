use std::fs;
use std::io::ErrorKind;
use std::os::unix::fs::symlink;
use std::process::Command;

use pitwall_core::harness::{identify, read_capped, read_changed, stamp};
use pitwall_core::snapshot::Harness;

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

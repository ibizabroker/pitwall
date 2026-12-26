use pitwall_core::harness::identify;
use pitwall_core::snapshot::Harness;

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

pub(crate) mod split;

use std::path::PathBuf;

use crate::collector::AllowedEnv;

use crate::snapshot::Harness;

pub fn identify(name: &str, argv: &[String]) -> Option<Harness> {
    let program = argv.first().map_or(name, String::as_str);
    let (harness, args) = match harness_of(program) {
        Some(harness) => (harness, argv.get(1..).unwrap_or_default()),
        None if is_script_host(program) => {
            let script = argv.iter().skip(1).position(|arg| !arg.starts_with('-'))? + 1;
            (script_harness(&argv[script])?, &argv[script + 1..])
        }
        None => return None,
    };
    (!is_helper(harness, args)).then_some(harness)
}

fn base_name(path: &str) -> &str {
    let base = path.rsplit('/').next().unwrap_or(path);
    base.strip_suffix(".exe").unwrap_or(base)
}

fn harness_of(program: &str) -> Option<Harness> {
    match base_name(program) {
        "claude" => Some(Harness::ClaudeCode),
        "codex" => Some(Harness::Codex),
        "opencode" => Some(Harness::OpenCode),
        _ if program.contains("/claude/versions/") => Some(Harness::ClaudeCode),
        _ => None,
    }
}

fn is_script_host(program: &str) -> bool {
    matches!(base_name(program), "node" | "nodejs" | "bun")
}

fn script_harness(script: &str) -> Option<Harness> {
    let claude = base_name(script) == "claude" || script.contains("/@anthropic-ai/claude-code/");
    claude.then_some(Harness::ClaudeCode)
}

const CLAUDE_HELPERS: &str = "\
    accept-program agents attach auth auto-mode config doctor gateway import install kill logs \
    mcp migrate-installer plugin plugins purge respawn rm setup-token stop ultrareview update \
    upgrade";

const CODEX_HELPERS: &str = "\
    a app app-server apply archive cloud completion debug delete doctor exec-server features \
    help login logout mcp mcp-server migrate-nfs-db migrate-rollouts plugin queue \
    remote-control sandbox unarchive update";

const CODEX_VALUE_FLAGS: &str = "\
    -c --config --enable --disable --remote --remote-auth-token-env -i --image -m --model \
    --local-provider -p --profile -s --sandbox -C --cd --add-dir -a --ask-for-approval";

const OPENCODE_HELPERS: &str = "\
    agent api auth debug export github help import mcp models plugin pr serve service session \
    stats uninstall update upgrade web";

const OPENCODE_VALUE_FLAGS: &str = "--server -s --session -p --prompt --log-level --completions";
pub(crate) const LIVE_CHECK_FLAG: &str = "--no-session-persistence";

fn is_helper(harness: Harness, args: &[String]) -> bool {
    let has = |flag: &str| args.iter().any(|arg| arg == flag);
    match harness {
        Harness::ClaudeCode => {
            has(LIVE_CHECK_FLAG) || args.first().is_some_and(|arg| listed(CLAUDE_HELPERS, arg))
        }
        Harness::Codex => {
            has("app-server")
                || has("exec-server")
                || has("mcp-server")
                || first_positional(args, CODEX_VALUE_FLAGS)
                    .is_some_and(|arg| listed(CODEX_HELPERS, arg))
        }
        Harness::OpenCode => first_positional(args, OPENCODE_VALUE_FLAGS)
            .is_some_and(|arg| listed(OPENCODE_HELPERS, arg)),
        Harness::Unknown => true,
    }
}

fn listed(list: &str, word: &str) -> bool {
    list.split_whitespace().any(|item| item == word)
}

fn first_positional<'a>(args: &'a [String], value_flags: &str) -> Option<&'a str> {
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        if !arg.starts_with('-') {
            return Some(arg);
        }
        if listed(value_flags, arg) {
            args.next();
        }
    }
    None
}

pub fn config_dir(harness: Harness, env: &AllowedEnv) -> Option<PathBuf> {
    let dir = match harness {
        Harness::ClaudeCode => env.claude_config_dir.as_ref(),
        Harness::Codex => env.codex_home.as_ref(),
        Harness::OpenCode | Harness::Unknown => None,
    };
    dir.map(PathBuf::from)
}

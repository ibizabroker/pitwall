use super::app;
use super::table::{self, Mcp, Shell};
use super::{Label, Own, ProcessKind, Text, fallback};
use crate::harness;
use crate::snapshot::Harness;

const AGENT_ABOUT: &str = "An AI coding agent.";
const MCP_ABOUT: &str = "Gives an AI agent extra abilities (MCP).";

pub(super) fn describe<'n>(name: Own<'n>, args: &[&str]) -> Label<'n> {
    let own_server = || is_mcp(name.as_str()).then(|| server().detail(Text::Own(name)));
    agent(name.as_str(), args)
        .or_else(|| app::helper(name, args))
        .or_else(|| command(name.as_str(), args))
        .or_else(own_server)
        .or_else(|| table::any(name, args))
        .unwrap_or_else(|| fallback(name))
}

fn command(name: &str, args: &[&str]) -> Option<Label<'static>> {
    shell(name, args).or_else(|| wrapper(name, args))
}

fn listed(list: &'static [&'static str], word: &str) -> Option<&'static str> {
    list.iter().copied().find(|&known| known == word)
}

fn agent(name: &str, args: &[&str]) -> Option<Label<'static>> {
    let argv: Vec<String> = [name].iter().chain(args).map(|s| s.to_string()).collect();
    let run =
        harness::identify(name, &argv).or_else(|| is_version(name).then_some(Harness::ClaudeCode));
    let (harness, helper) = match run {
        Some(harness) => (harness, false),
        None => match name {
            "claude" => (Harness::ClaudeCode, true),
            "codex" => (Harness::Codex, true),
            "opencode" => (Harness::OpenCode, true),
            _ => return None,
        },
    };
    let title = match harness {
        Harness::ClaudeCode => "Claude",
        Harness::Codex => "Codex",
        Harness::OpenCode => "OpenCode",
        Harness::Unknown => return None,
    };
    let serves_tools = helper
        && args
            .iter()
            .take(2)
            .any(|a| matches!(*a, "mcp" | "mcp-server"));
    Some(Label {
        title: title.into(),
        detail: helper.then(|| "background helper".into()),
        about: Some(if serves_tools { MCP_ABOUT } else { AGENT_ABOUT }),
        kind: if serves_tools {
            Mcp
        } else {
            ProcessKind::Agent
        },
    })
}

fn is_version(name: &str) -> bool {
    let number = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    name.split('.').count() == 3 && name.split('.').all(number)
}

fn is_mcp(package: &str) -> bool {
    let mut words = package.split(['-', '_', '.', '/', '@']);
    package.starts_with("@modelcontextprotocol/") || words.any(|word| word == "mcp")
}

fn server() -> Label<'static> {
    Label {
        about: Some(MCP_ABOUT),
        ..Label::new(Mcp, "Agent tool server")
    }
}

fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

const SHELLS: &[&str] = &[
    "sh", "bash", "zsh", "fish", "dash", "ksh", "tcsh", "csh", "pwsh",
];

fn known(word: &str) -> Option<&'static str> {
    let word = word.trim_matches(['\'', '"', ';', '(', ')']);
    if word.contains('/') && !word.split('/').rev().skip(1).any(|dir| dir == "bin") {
        return None;
    }
    let program = file_name(word);
    listed(&["npm", "pnpm", "yarn", "npx", "node", "python3"], program)
        .or_else(|| table::tool_name(program))
}

fn known_program(words: &[&str]) -> Option<&'static str> {
    let mut command = true;
    words.iter().find_map(|&word| {
        let separator = matches!(word, "&&" | "||" | "|" | ";");
        let found = (command && !separator).then(|| known(word)).flatten();
        command = separator || word.ends_with(';') || (command && word.contains('='));
        found
    })
}

const SHELL_VALUE_FLAGS: &str = "-o +o -O +O --rcfile --init-file";

fn shell(name: &str, args: &[&str]) -> Option<Label<'static>> {
    let name = listed(SHELLS, name)?;
    let (mut inline, mut from_stdin, mut at) = (false, false, 0);
    while let Some(&flag) = args.get(at).filter(|a| a.starts_with(['-', '+'])) {
        if SHELL_VALUE_FLAGS.split(' ').any(|known| known == flag) {
            at += 1;
        } else if !flag.starts_with("--") {
            inline |= flag.ends_with('c');
            from_stdin |= flag.contains('s');
        }
        at += 1;
    }
    let command = args.get(at..).unwrap_or_default();
    let (title, detail) = match command.first() {
        _ if from_stdin && !inline => ("Shell script", None),
        None => ("Command line", Some(name)),
        Some(_) if inline && command.iter().any(|a| a.contains("/shell-snapshots/")) => {
            let after = command.iter().position(|&a| a == "eval").map(|i| i + 1);
            let words = after.and_then(|i| command.get(i..));
            ("Agent's command", words.and_then(known_program))
        }
        Some(_) if inline => ("Shell command", known_program(command)),
        Some(_) => ("Shell script", None),
    };
    let detail = detail.map(Text::from);
    Some(Label {
        detail,
        ..Label::new(Shell, title)
    })
}

const WRAPPERS: &[(&str, &str, usize)] = &[
    ("lockf", "-t", 1),
    ("flock", "-w -E", 1),
    ("timeout", "-k -s --signal --kill-after", 1),
    ("gtimeout", "-k -s --signal --kill-after", 1),
    ("nice", "-n", 0),
    ("env", "-u -C", 0),
    ("sudo", "-u -g -C -h -p", 0),
    ("doas", "-u -C", 0),
    ("nohup", "", 0),
    ("xargs", "-n -P -I -L -d", 0),
    ("time", "", 0),
    ("stdbuf", "-i -o -e", 0),
    ("setsid", "", 0),
    ("caffeinate", "-t -w", 0),
];

fn wrapper(name: &str, args: &[&str]) -> Option<Label<'static>> {
    let &(name, value_flags, mut operands) = WRAPPERS.iter().find(|w| w.0 == name)?;
    let mut words = args.iter();
    let mut wrapped = None;
    while let Some(&word) = words.next() {
        if value_flags.split(' ').any(|flag| flag == word) {
            words.next();
        } else if word.starts_with('-') || word.contains('=') {
        } else if operands > 0 {
            operands -= 1;
        } else {
            wrapped = known(word);
            break;
        }
    }
    if wrapped.is_none() && name == "caffeinate" {
        return None;
    }
    Some(Label::new(Shell, "Helper command").detail(wrapped.unwrap_or(name)))
}

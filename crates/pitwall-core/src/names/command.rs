use super::app;
use super::table::{self, Build, DevServer, Mcp, Shell, TestRunner};
use super::{Label, Own, ProcessKind, Text, fallback};
use crate::harness;
use crate::snapshot::Harness;

const DEPTH: u8 = 4;
const AGENT_ABOUT: &str = "An AI coding agent.";
const MCP_ABOUT: &str = "Gives an AI agent extra abilities (MCP).";

pub(super) fn describe<'n>(name: Own<'n>, args: &[&str]) -> Label<'n> {
    let own_server = || is_mcp(name.as_str()).then(|| server().detail(Text::Own(name)));
    agent(name.as_str(), args)
        .or_else(|| app::helper(name, args))
        .or_else(|| command(name.as_str(), args, DEPTH))
        .or_else(own_server)
        .or_else(|| table::any(name, args))
        .unwrap_or_else(|| fallback(name))
}

fn command(name: &str, args: &[&str], depth: u8) -> Option<Label<'static>> {
    let depth = depth.checked_sub(1)?;
    interpreter(name, args, depth)
        .or_else(|| package_manager(name, args, depth))
        .or_else(|| runner(name, args, depth))
        .or_else(|| shell(name, args))
        .or_else(|| wrapper(name, args))
}

fn inner(name: &str, args: &[&str], depth: u8) -> Option<Label<'static>> {
    command(name, args, depth)
        .or_else(|| is_mcp(name).then(server))
        .or_else(|| table::tool(name, args))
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

const SCRIPT_EXTENSIONS: &[&str] = &[
    "py", "js", "mjs", "cjs", "ts", "mts", "tsx", "rb", "sh", "bash", "zsh", "pl", "php",
];

const VALUE_FLAGS: &str = "-r --require --import --loader --experimental-loader -W -X -I -C";

fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn extension(path: &str) -> Option<&str> {
    let (_, ext) = file_name(path).rsplit_once('.')?;
    SCRIPT_EXTENSIONS.contains(&ext).then_some(ext)
}

fn language(name: &str) -> Option<&'static str> {
    let unversioned = name.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.');
    Some(match unversioned {
        "node" | "nodejs" => "Node",
        "bun" => "Bun",
        "deno" => "Deno",
        "tsx" | "ts-node" => "TypeScript",
        "python" | "Python" => "Python",
        "ruby" => "Ruby",
        "perl" => "Perl",
        _ => return None,
    })
}

fn is_inline(language: &str, arg: &str) -> bool {
    let letters: &[char] = if language == "Python" {
        &['c']
    } else {
        &['e', 'p']
    };
    let bundled = arg.len() <= 3 && !arg.starts_with("--") && arg.starts_with('-');
    matches!(arg, "-" | "--eval" | "--print") || (bundled && arg.contains(letters))
}

fn interpreter(name: &str, args: &[&str], depth: u8) -> Option<Label<'static>> {
    let language = language(name)?;
    let unnamed = Label::new(ProcessKind::Other, language);
    let mut at = 0;
    while let Some(&arg) = args.get(at) {
        if arg == "-m" && language == "Python" {
            let (module, rest) = args.get(at + 1..)?.split_first()?;
            let known = is_mcp(module).then(server);
            let known = known.or_else(|| table::tool(module, rest));
            let known = known.or_else(|| table::tool(module.split('.').next()?, rest));
            return Some(known.unwrap_or(unnamed));
        }
        if is_inline(language, arg) {
            return Some(unnamed);
        }
        if VALUE_FLAGS.split(' ').any(|flag| flag == arg) {
            at += 2;
        } else if arg.starts_with('-') || (at == 0 && matches!(arg, "run" | "x")) {
            if language == "Bun" && !arg.starts_with('-') {
                return None;
            }
            at += 1;
        } else {
            break;
        }
    }
    let Some(&script) = args.get(at) else {
        return (language != "Bun").then_some(unnamed);
    };
    if language == "Bun" && extension(script).is_none() && !script.contains('/') {
        return None;
    }
    Some(script_run(script, &args[at + 1..], depth).unwrap_or(unnamed))
}

fn script_run(script: &str, rest: &[&str], depth: u8) -> Option<Label<'static>> {
    if let Some(tool) = script.strip_prefix('(') {
        return table::tool(tool.trim_end_matches(')'), rest);
    }
    let package = script.rsplit_once("node_modules/").map(|(_, inside)| {
        let segments = if inside.starts_with('@') { 2 } else { 1 };
        match inside.match_indices('/').nth(segments - 1) {
            Some((end, _)) if &inside[..end] != ".bin" => &inside[..end],
            Some(_) => file_name(script),
            None => inside,
        }
    });
    let file = file_name(script);
    let stem = extension(file).map_or(file, |ext| &file[..file.len() - ext.len() - 1]);
    let installed = script.split('/').rev().skip(1).any(|dir| dir == "bin");
    if package.is_none() && !installed && stem != "manage" {
        return (is_mcp(stem) && stem.contains("server")).then(server);
    }
    let program = match package {
        Some(package) if matches!(stem, "index" | "cli" | "main" | "server" | "start") => package,
        _ => stem,
    };
    if package.is_some_and(is_mcp) || is_mcp(program) {
        return Some(server());
    }
    table::tool(program, rest)
        .or_else(|| table::tool(package?, rest))
        .or_else(|| {
            let tool = match stem {
                "npm-cli" => "npm",
                "npx-cli" => "npx",
                _ => package.unwrap_or(program),
            };
            matches!(tool, "npm" | "npx" | "pnpm" | "yarn").then(|| inner(tool, rest, depth))?
        })
}

fn package_manager(name: &str, args: &[&str], depth: u8) -> Option<Label<'static>> {
    let name = listed(&["npm", "pnpm", "yarn", "bun"], name)?;
    let mut words = skip_flags(args);
    if name == "yarn" && words.first() == Some(&"workspace") {
        words = words.get(2..).unwrap_or_default();
    }
    let (verb, rest) = match words.split_first() {
        Some((&verb, rest)) => (verb, rest),
        None => ("", words),
    };
    let installing = || Label::new(Build, "Installing packages").detail(name);
    Some(match verb {
        "exec" | "dlx" | "x" => package(rest, depth)?,
        "install" | "i" | "ci" | "add" | "update" => installing(),
        "" if name == "yarn" && args.is_empty() => installing(),
        "run" | "run-script" => package_script(name, " run ", skip_flags(rest).first()?),
        "t" => package_script(name, " ", "test"),
        "test" | "start" => package_script(name, " ", verb),
        _ if name != "npm" && script_kind(verb).is_some() => package_script(name, " ", verb),
        _ => Label::new(ProcessKind::Other, "Package manager").detail(name),
    })
}

fn script_kind(script: &str) -> Option<(ProcessKind, &'static str, &'static str)> {
    const KINDS: &[(&[&str], ProcessKind, &str)] = &[
        (
            &["dev", "start", "serve", "preview"],
            DevServer,
            "Dev server",
        ),
        (&["test", "e2e"], TestRunner, "Tests"),
        (&["build", "compile"], Build, "Build"),
        (
            &["lint", "typecheck", "check", "format"],
            Build,
            "Code check",
        ),
    ];
    let script = script.split(':').next()?;
    KINDS
        .iter()
        .find_map(|&(names, kind, title)| Some((kind, title, listed(names, script)?)))
}

const MANAGER_VALUE_FLAGS: &str = "--prefix --workspace -w --filter -F -C --cwd --dir";

fn skip_flags<'a, 'b>(mut args: &'b [&'a str]) -> &'b [&'a str] {
    while let Some((&flag, rest)) = args.split_first().filter(|(a, _)| a.starts_with('-')) {
        let has_value = MANAGER_VALUE_FLAGS.split(' ').any(|known| known == flag);
        args = rest.get(usize::from(has_value)..).unwrap_or_default();
    }
    args
}

fn package_script(manager: &'static str, run: &'static str, script: &str) -> Label<'static> {
    match script_kind(script) {
        Some((kind, title, script)) => {
            Label::new(kind, title).detail(Text::Fixed([manager, run, script]))
        }
        None => Label::new(ProcessKind::Other, "Project script").detail(manager),
    }
}

fn runner(name: &str, args: &[&str], depth: u8) -> Option<Label<'static>> {
    let args = match (name, args.first().copied()) {
        ("npx" | "bunx" | "uvx", _) => args,
        ("uv" | "poetry" | "pipx", Some("run")) | ("bundle", Some("exec")) => &args[1..],
        _ => return None,
    };
    package(args, depth)
}

fn package(args: &[&str], depth: u8) -> Option<Label<'static>> {
    let mut args = args.iter();
    let spec = loop {
        match *args.next()? {
            "-y" | "--yes" | "-q" | "--quiet" | "--no" | "--no-install" | "--bun" | "--" => {}
            "-p" | "--package" | "--from" | "--with" => {
                args.next()?;
            }
            flag if flag.starts_with('-') => return None,
            spec => break spec,
        }
    };
    let unversioned = package_name(spec)?;
    if is_mcp(unversioned) {
        return Some(server());
    }
    let program = file_name(unversioned);
    let named = || Some(Label::new(ProcessKind::Other, table::listed_name(program)?));
    inner(program, args.as_slice(), depth).or_else(named)
}

fn package_name(spec: &str) -> Option<&str> {
    let spec = spec.strip_prefix("npm:").unwrap_or(spec);
    let (name, version) = match spec.rfind('@') {
        Some(at) if at > 0 => (&spec[..at], Some(&spec[at + 1..])),
        _ => (spec, None),
    };
    let tagged = version.is_none_or(|v| {
        v.starts_with(|c: char| c.is_ascii_digit() || "^~".contains(c))
            || matches!(v, "latest" | "next" | "beta" | "alpha" | "canary")
    });
    let slashes = usize::from(name.starts_with('@'));
    (tagged && !name.contains(':') && name.matches('/').count() == slashes).then_some(name)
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

use pitwall_core::Snapshot;
use pitwall_core::names::ProcessKind::{
    Agent, App, Browser, Build, DevServer, Editor, Mcp, Other, Shell, System, TestRunner,
};
use pitwall_core::names::{ProcessKind, app_name, describe, program};
use pitwall_core::settings::ViewSettings;
use pitwall_core::snapshot::{ProcKey, Process};
use pitwall_core::units::{Bytes, Cores, Pid, UnixMillis};

fn process(exe: &str, args: &str) -> Process {
    Process {
        key: ProcKey {
            pid: Pid(4242),
            start: 1,
        },
        ppid: Pid(1),
        pgid: Pid(4242),
        uid: 501,
        started_at: UnixMillis(0),
        exe: exe.to_string(),
        argc: u16::try_from(args.split_whitespace().count()).unwrap(),
        args: (!args.is_empty()).then(|| args.to_string()),
        args_end: None,
        cpu: Cores(0.0),
        mem: Bytes(0),
        power: None,
        disk_read: None,
        disk_write: None,
    }
}

fn check(cases: &[(&str, &str, ProcessKind, &str, &str)]) {
    for &(exe, args, kind, title, detail) in cases {
        let label = describe(&process(exe, args));
        assert_eq!(
            (
                label.kind(),
                label.title(),
                label.detail().unwrap_or_default()
            ),
            (kind, title, detail),
            "{exe} {args}"
        );
    }
}

const STARTS: &[(&str, &str)] = &[
    ("node", ""),
    ("node", "-r"),
    ("node", "-e"),
    ("node", "--max-old-space-size=1"),
    ("deno", "run"),
    ("bun", ""),
    ("bun", "run"),
    ("bun", "x"),
    ("tsx", "watch"),
    ("python3", ""),
    ("python3", "-m"),
    ("python3", "-c"),
    ("python3.12", "-X"),
    ("ruby", "bin/rails"),
    ("perl", "-pi -e"),
    ("npm", ""),
    ("npm", "run"),
    ("npm", "exec"),
    ("npm", "--prefix"),
    ("npx", ""),
    ("npx", "-y"),
    ("npx", "--package"),
    ("pnpm", "--filter"),
    ("pnpm", "dlx"),
    ("yarn", "workspace"),
    ("bunx", ""),
    ("uv", "run"),
    ("uv", "run --directory"),
    ("uvx", "--from"),
    ("poetry", "run"),
    ("pipx", "run"),
    ("bundle", "exec"),
    ("sh", ""),
    ("bash", "-c"),
    ("bash", "-s"),
    ("zsh", "-lc"),
    ("fish", "--command"),
    ("pwsh", "-File"),
    ("sudo", "-u"),
    ("env", ""),
    ("timeout", "60"),
    ("caffeinate", "-t"),
    ("xargs", ""),
    ("claude", "mcp"),
    ("codex", ""),
    ("cargo", "run"),
    ("docker", "run"),
    ("git", "commit -m"),
    ("chrome", "--type=renderer"),
    ("Slack Helper", ""),
    ("weather-mcp", ""),
    ("qemu-system-arm", ""),
    ("unknown", ""),
];

const SECRETS: &[&str] = &[
    "swordfish",
    "swordfish.js",
    "a/swordfish.py",
    "/x/bin/swordfish",
    "mcp-swordfish",
    "@h/swordfish-mcp",
    "@modelcontextprotocol/swordfish",
    "mcp-server-swordfish.js",
    "/x/node_modules/swordfish/cli.js",
    "/x/node_modules/@mcp/swordfish",
    "/x/node_modules/.bin/swordfish",
    "test:swordfish",
    "dev:swordfish",
    "http.swordfish",
    "KEY=swordfish",
    "--key=swordfish",
    "--type=swordfish",
    "https://bob:swordfish@h/mcp",
    "swordfish@1.0.0",
    "npm:swordfish@latest",
    "qemu-swordfish",
    "gitstatusd-swordfish",
    "docker-swordfish",
    "/x/bin/com.docker.swordfish",
    "(swordfish 1)",
    "'swordfish'",
    "\u{e9}/swordfish",
];

const BETWEEN: &[&str] = &[
    "",
    "my",
    "--",
    "-",
    "--unknown",
    "run",
    "exec",
    "/x/my mcp",
    "vite",
    "npx -y",
    "node",
    "bash -c",
    "sudo",
    "&&",
    "eval",
    "/shell-snapshots/ eval",
    "-m",
    "dev",
    "\u{a0}",
];

#[test]
fn no_text_from_an_argument_is_in_a_label_or_in_the_json() {
    let fixture = include_str!("fixtures/snapshot-v1.json");
    let mut snapshot: Snapshot = serde_json::from_str(fixture).unwrap();
    snapshot.processes.rows.clear();
    for (exe, start) in STARTS {
        for (before, secret) in BETWEEN
            .iter()
            .flat_map(|b| SECRETS.iter().map(move |s| (b, s)))
        {
            let row = process(exe, &format!("{start} {before} {secret} x.js"));
            let label = describe(&row);
            let app = app_name(&row).unwrap_or_default();
            let shown = format!(
                "{} {:?} {:?} {app}",
                label.title(),
                label.detail(),
                label.about()
            );
            assert!(
                !shown.contains("swordfish"),
                "{exe} {:?}: {shown}",
                row.args
            );
            snapshot.processes.rows.push(row);
        }
    }
    snapshot.redact(&ViewSettings::default());
    let json = serde_json::to_string(&snapshot).unwrap();
    assert!(json.contains("weather-mcp") && !json.contains("swordfish"));
}

#[test]
fn a_program_that_rewrites_its_name_does_not_leak_through_it() {
    check(&[
        ("worker --token=hunter2", "", Other, "worker", ""),
        ("worker password=hunter2", "", Other, "worker", ""),
        ("worker: hunter2@db", "", Other, "worker", ""),
    ]);
}

#[test]
fn a_program_that_renamed_itself_is_called_by_its_own_name() {
    for (exe, called) in [
        ("npm run deploy --token swordfish", "npm run deploy"),
        ("postgres: swordfish mydb", "postgres"),
        ("worker --token swordfish", "worker"),
        ("--token swordfish", "Unnamed process"),
        (
            "Google Chrome Helper (Renderer)",
            "Google Chrome Helper (Renderer)",
        ),
    ] {
        assert_eq!(program(&process(exe, "")), called);
    }
}

#[test]
fn hostile_names_and_cut_paths_are_cleaned_and_bounded() {
    let long = "x".repeat(10_000);
    for exe in [
        "\u{1b}[31mred\u{7}\n",
        "a\u{202e}gpj.exe",
        long.as_str(),
        "",
        "   ",
        "-",
        "/",
        "é".repeat(200).as_str(),
    ] {
        let label = describe(&process(exe, ""));
        let title = label.title();
        assert!(!title.is_empty(), "{exe:?}");
        assert!(title.chars().count() <= 48, "{exe:?}");
        assert!(
            !title.chars().any(|c| c.is_control() || c == '\u{202e}'),
            "{exe:?}"
        );
        app_name(&process(exe, ""));
    }
    for args in [
        "/x/node_modules/@scope",
        "/x/node_modules/@",
        "/x/node_modules/",
    ] {
        describe(&process("node", args));
    }
    check(&[("", "", Other, "Unnamed process", "")]);
}

#[test]
fn the_three_agents_are_named_however_they_were_started() {
    check(&[
        ("claude", "--resume 1234", Agent, "Claude", ""),
        ("2.1.353", "", Agent, "Claude", ""),
        (
            "node",
            "/opt/x/node_modules/@anthropic-ai/claude-code/cli.js",
            Agent,
            "Claude",
            "",
        ),
        ("codex", "-m some-model", Agent, "Codex", ""),
        ("opencode", "", Agent, "OpenCode", ""),
        ("codex", "app-server", Agent, "Codex", "background helper"),
        ("claude", "mcp serve", Mcp, "Claude", "background helper"),
    ]);
}

#[test]
fn tool_servers_are_told_apart_from_other_programs() {
    check(&[
        (
            "npx",
            "-y @modelcontextprotocol/server-github",
            Mcp,
            "Agent tool server",
            "",
        ),
        (
            "node",
            "/x/node_modules/@playwright/mcp/cli.js",
            Mcp,
            "Agent tool server",
            "",
        ),
        (
            "uvx",
            "mcp-server-git --repository /tmp/demo",
            Mcp,
            "Agent tool server",
            "",
        ),
        (
            "python3.12",
            "-m mcp_server_time",
            Mcp,
            "Agent tool server",
            "",
        ),
        (
            "node",
            "mcp-server.js --stdio",
            Mcp,
            "Agent tool server",
            "",
        ),
        ("node", "test-mcp-client.js", Other, "Node", ""),
        ("weather-mcp", "", Mcp, "Agent tool server", "weather-mcp"),
    ]);
}

#[test]
fn shells_and_wrappers_are_helpers_named_by_what_they_run() {
    let snapshot = "-c source /home/a/.claude/shell-snapshots/snapshot-zsh-1.sh && \
                    eval 'npm run dev' && pwd";
    check(&[
        ("zsh", snapshot, Shell, "Agent's command", "npm"),
        ("zsh", "", Shell, "Command line", "zsh"),
        ("bash", "-lc git status", Shell, "Shell command", "git"),
        ("sh", "/tmp/demo/build.sh --fast", Shell, "Shell script", ""),
        (
            "lockf",
            "-k /tmp/demo.lock blender -b",
            Shell,
            "Helper command",
            "lockf",
        ),
        ("timeout", "60 cargo test", Shell, "Helper command", "cargo"),
        (
            "sudo",
            "qemu-system-x86_64 -m 2G",
            Shell,
            "Helper command",
            "qemu-system-x86_64",
        ),
        (
            "sudo",
            "containerd --config /x",
            Shell,
            "Helper command",
            "containerd",
        ),
        ("sudo", "qemu-hunter2", Shell, "Helper command", "sudo"),
        ("npx", "qemu-system-arm", App, "Virtual machine", ""),
        ("ugrep", "-rn needle .", Shell, "Searching files", "ugrep"),
    ]);
}

#[test]
fn dev_servers_are_recognised_through_node_python_and_ruby() {
    check(&[
        (
            "node",
            "/p/demo/node_modules/.bin/next dev",
            DevServer,
            "Dev server",
            "Next.js",
        ),
        (
            "next-server",
            "(v15.0.0)",
            DevServer,
            "Dev server",
            "Next.js",
        ),
        (
            "node",
            "/p/demo/node_modules/vite/bin/vite.js --port 5173",
            DevServer,
            "Dev server",
            "Vite",
        ),
        (
            "node",
            "/p/demo/node_modules/astro/astro.js dev",
            DevServer,
            "Dev server",
            "Astro",
        ),
        (
            "node",
            "/p/node_modules/.bin/remix vite:dev",
            DevServer,
            "Dev server",
            "Remix",
        ),
        (
            "node",
            "/p/node_modules/.bin/react-native start",
            DevServer,
            "App server",
            "Metro",
        ),
        (
            "node",
            "/p/node_modules/webpack/bin/webpack.js serve",
            DevServer,
            "Dev server",
            "Webpack",
        ),
        ("ruby", "bin/rails server", DevServer, "Dev server", "Rails"),
        (
            "Python",
            "manage.py runserver 8000",
            DevServer,
            "Dev server",
            "Django",
        ),
        (
            "python3",
            "-m uvicorn app:main --reload",
            DevServer,
            "Web server",
            "uvicorn",
        ),
        ("python", "-m flask run", DevServer, "Dev server", "Flask"),
        (
            "python3",
            "-m http.server 9000",
            DevServer,
            "Web server",
            "http.server",
        ),
    ]);
}

#[test]
fn package_managers_are_named_by_the_script_they_run() {
    check(&[
        ("npm", "run dev", DevServer, "Dev server", "npm run dev"),
        ("node", "(vitest 1)", TestRunner, "Tests", "vitest"),
        ("pnpm", "dev", DevServer, "Dev server", "pnpm dev"),
        (
            "yarn",
            "test:unit --watch",
            TestRunner,
            "Tests",
            "yarn test",
        ),
        ("bun", "run build", Build, "Build", "bun run build"),
        ("npm", "run seed", Other, "Project script", "npm"),
        ("npm", "ci", Build, "Installing packages", "npm"),
        (
            "node",
            "/usr/lib/node_modules/npm/bin/npm-cli.js run lint",
            Build,
            "Code check",
            "npm run lint",
        ),
        ("npx", "--yes vitest@2 run", TestRunner, "Tests", "vitest"),
        ("uv", "run pytest -q", TestRunner, "Tests", "pytest"),
        ("npx", "some-package", Other, "npx", ""),
        ("pipx", "run black", Build, "Code check", "black"),
        ("yarn", "--version", Other, "Package manager", "yarn"),
    ]);
}

#[test]
fn tests_and_builds_are_recognised() {
    check(&[
        (
            "node",
            "/p/node_modules/jest/bin/jest.js",
            TestRunner,
            "Tests",
            "jest",
        ),
        ("python", "-m pytest tests", TestRunner, "Tests", "pytest"),
        (
            "cargo",
            "test --workspace",
            TestRunner,
            "Tests",
            "cargo test",
        ),
        ("go", "test ./...", TestRunner, "Tests", "go test"),
        (
            "node",
            "/p/node_modules/.bin/playwright test",
            TestRunner,
            "Browser tests",
            "Playwright",
        ),
        (
            "cargo",
            "build --release",
            Build,
            "Rust build",
            "cargo build",
        ),
        (
            "rustc",
            "--crate-name demo",
            Build,
            "Rust compiler",
            "rustc",
        ),
        (
            "node",
            "/p/node_modules/typescript/bin/tsc -p .",
            Build,
            "Type check",
            "tsc",
        ),
        ("esbuild", "--service=0.25.0", Build, "Build", "esbuild"),
        ("make", "all", Build, "Build", "make"),
        (
            "xcodebuild",
            "-scheme Demo",
            Build,
            "Xcode build",
            "xcodebuild",
        ),
        ("java", "", Other, "java", ""),
        ("rust-analyzer", "", Editor, "Code helper", "rust-analyzer"),
    ]);
}

#[test]
fn databases_containers_and_git_are_named() {
    check(&[
        ("postgres", "-D /var/lib/demo", App, "Database", "Postgres"),
        ("postgres", "writer process", App, "Database", "Postgres"),
        ("redis-server", "*:6379", App, "Database", "Redis"),
        ("docker", "compose up -d", App, "Docker", "compose"),
        ("com.docker.backend", "", App, "Docker", ""),
        ("git", "-C /p/demo status", App, "Git", "status"),
    ]);
}

#[test]
fn a_runner_names_a_known_tool_whatever_it_does() {
    check(&[
        ("npx", "ng build", Other, "ng", ""),
        ("npm", "exec ng build", Other, "ng", ""),
        ("uv", "run flask --app x", Other, "flask", ""),
        ("uv", "run hunter2 --app x", Other, "uv", ""),
        ("npx", "ng* build", Other, "npx", ""),
    ]);
}

#[test]
fn a_users_own_script_is_not_taken_for_the_tool_it_is_named_after() {
    check(&[
        ("node", "/srv/sort.js", Other, "Node", ""),
        ("node", "/srv/screen.js", Other, "Node", ""),
        ("node", "/srv/build/serve.js", Other, "Node", ""),
        ("python3", "scripts/make.py", Other, "Python", ""),
        ("python3", "-c print(1)", Other, "Python", ""),
        ("python3", "-ic secret.py", Other, "Python", ""),
        ("node", "-pe secret.js", Other, "Node", ""),
        ("node", "", Other, "Node", ""),
    ]);
}

#[test]
fn monorepo_flags_do_not_hide_the_script() {
    check(&[
        (
            "npm",
            "run --workspace web dev",
            DevServer,
            "Dev server",
            "npm run dev",
        ),
        (
            "npm",
            "--prefix web run dev",
            DevServer,
            "Dev server",
            "npm run dev",
        ),
        (
            "pnpm",
            "--filter web dev",
            DevServer,
            "Dev server",
            "pnpm dev",
        ),
        (
            "yarn",
            "workspace web dev",
            DevServer,
            "Dev server",
            "yarn dev",
        ),
        (
            "bun",
            "run --cwd web dev",
            DevServer,
            "Dev server",
            "bun run dev",
        ),
        (
            "node",
            "/opt/x/bin/npx -y @modelcontextprotocol/server-github",
            Mcp,
            "Agent tool server",
            "",
        ),
        (
            "node",
            "/x/node_modules/npm/bin/npx-cli.js vite",
            DevServer,
            "Dev server",
            "Vite",
        ),
    ]);
}

#[test]
fn the_first_subcommand_decides() {
    check(&[
        ("cargo", "run -- test", Build, "Rust build", "cargo run"),
        ("go", "run ./cmd test", Build, "Go build", "go run"),
        (
            "next",
            "dev --dir build",
            DevServer,
            "Dev server",
            "Next.js",
        ),
        ("vite", "dev --base build", DevServer, "Dev server", "Vite"),
    ]);
}

#[test]
fn a_shell_names_only_what_it_runs() {
    check(&[
        (
            "bash",
            "-c cd /srv/go && ./serve",
            Shell,
            "Shell command",
            "",
        ),
        (
            "bash",
            "-c echo \"do not use git here\"",
            Shell,
            "Shell command",
            "",
        ),
        (
            "bash",
            "-c ./deploy.sh next week",
            Shell,
            "Shell command",
            "",
        ),
        (
            "bash",
            "-c cd /srv && git pull",
            Shell,
            "Shell command",
            "git",
        ),
        (
            "bash",
            "-o pipefail /srv/build.sh",
            Shell,
            "Shell script",
            "",
        ),
        ("bash", "--rcfile /tmp/rc -i", Shell, "Command line", "bash"),
        ("sudo", "-u postgres psql", Shell, "Helper command", "psql"),
        ("sudo", "-u git /srv/run", Shell, "Helper command", "sudo"),
    ]);
}

#[test]
fn macos_services_are_in_plain_words() {
    check(&[
        ("WindowServer", "", System, "Window drawing", "WindowServer"),
        (
            "mdworker_shared",
            "",
            System,
            "Spotlight indexing",
            "mdworker_shared",
        ),
        ("kernel_task", "", System, "macOS core", "kernel_task"),
        (
            "com.apple.example.Agent",
            "",
            System,
            "macOS service",
            "com.apple.example.Agent",
        ),
        ("StocksWidget", "", App, "Widget", "StocksWidget"),
    ]);
}

#[test]
fn linux_services_are_in_plain_words() {
    check(&[
        ("kworker/0:1", "", System, "Linux core", "kworker/0:1"),
        ("migration/3", "", System, "Linux core", "migration/3"),
        (
            "migrationhelper",
            "",
            System,
            "macOS service",
            "migrationhelper",
        ),
        ("systemd", "--user", System, "System starter", "systemd"),
        ("Xwayland", ":0", System, "Window drawing", "Xwayland"),
        ("(sd-pam)", "", System, "Sign-in", "(sd-pam)"),
    ]);
}

#[test]
fn browsers_editors_and_terminals_are_named() {
    check(&[
        ("Google Chrome", "", Browser, "Chrome", ""),
        (
            "Google Chrome Helper (Renderer)",
            "",
            Browser,
            "Chrome",
            "web page",
        ),
        (
            "chrome",
            "--type=gpu-process",
            Browser,
            "Chrome",
            "graphics",
        ),
        ("firefox", "", Browser, "Firefox", ""),
        ("Code Helper (Plugin)", "", Editor, "VS Code", "extensions"),
        ("nvim", "notes.txt", Editor, "Vim", "nvim"),
        ("Code - Insiders", "", Editor, "VS Code", ""),
        ("goland", "", Editor, "goland", "code editor"),
        ("spotify", "", App, "Spotify", ""),
        ("foot", "", App, "foot", "terminal"),
        ("Ghostty", "", App, "Ghostty", "terminal"),
        ("Acme Sync Helper", "", App, "Acme Sync", "helper"),
        ("frobnicator-linux-x64", "--serve", Other, "frobnicator", ""),
    ]);
}

#[test]
fn helpers_are_grouped_under_their_app() {
    let cases = [
        ("Google Chrome", Some("Chrome")),
        ("Google Chrome Helper (Renderer)", Some("Chrome")),
        ("Google Chrome Canary", Some("Chrome")),
        ("Code Helper (Plugin)", Some("VS Code")),
        ("idea", Some("idea")),
        ("nano", Some("nano")),
        ("Acme Sync Helper (GPU)", Some("Acme Sync")),
        ("Acme Sync", None),
        ("cargo", None),
        ("WindowServer", None),
    ];
    for (exe, expected) in cases {
        assert_eq!(app_name(&process(exe, "")).as_deref(), expected, "{exe}");
    }
}

#[test]
fn a_process_with_unreadable_arguments_is_still_named() {
    let mut hidden = process("node", "");
    hidden.args = None;
    hidden.argc = 3;
    assert_eq!(describe(&hidden).title(), "Node");
}

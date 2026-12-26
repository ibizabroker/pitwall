use pitwall_core::names::ProcessKind::{App, Browser, Build, DevServer, Editor, Other, System};
use pitwall_core::names::{ProcessKind, app_name, describe, program};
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

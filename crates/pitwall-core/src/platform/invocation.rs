use std::ops::Range;

#[derive(Debug, PartialEq)]
pub(super) struct Invocation {
    pub exe: String,
    pub argv: Vec<String>,
}

#[derive(Clone, Copy)]
pub(super) struct Comm<'a> {
    pub name: &'a str,
    pub is_cut: bool,
}

pub(super) fn invocation(path: &str, comm: Comm, argv: Vec<String>) -> Invocation {
    let (comm, comm_is_cut) = (comm.name, comm.is_cut);
    let spaced = Some(comm.trim()).filter(|name| is_spaced_name(name));
    let is_cut = |name: &str| comm_is_cut && name == comm;
    let word = match program_word(comm) {
        (word, rest) if is_name(word, rest) => word,
        _ => "",
    };
    let file = path.rsplit('/').next().unwrap_or_default();
    let kernel = match spaced {
        _ if !file.is_empty() => file,
        Some(name) if name.split(' ').all(is_capital) => name,
        _ => word,
    };

    let argv0 = argv.first().map_or("", String::as_str);
    let is_login = |name: &&str| !name.is_empty() && [file, word, "sh"].contains(name);
    let title = argv0.strip_prefix('-').filter(is_login).unwrap_or(argv0);
    if title.is_empty() {
        return Invocation {
            exe: kernel.to_owned(),
            argv,
        };
    }
    let filled = argv.iter().rposition(|arg| !arg.is_empty()).unwrap_or(0);
    let names = [(path, false), (file, false), (word, is_cut(word))];
    let known =
        spaced.filter(|name| (path.is_empty() && *name == kernel) || is_windows_path(title));
    let known = known.or(is_windows_path(title).then_some(word));
    let known = known.and_then(|name| Some((name, find_known(title, name, is_cut(name))?)));
    let mut names = names.into_iter();
    let mut found = || names.find_map(|(name, cut)| find_program(title, name, cut));
    let (exe, program) = if let Some((name, end)) = known {
        let cut_file = is_cut(name) && is_windows_path(title);
        let name = if cut_file {
            without_cut_extension(name)
        } else {
            name
        };
        (name, &title[..end])
    } else if let Some(at) = found() {
        (base_name(&title[at.clone()]), &title[..at.end])
    } else if is_rooted(title) && is_plain_path(title) && !title.ends_with('/') {
        (base_name(title), title)
    } else {
        match program_word(title) {
            (word, rest) if is_name(word, rest) => (word, word),
            _ => {
                let old = argv[1..].iter().cloned();
                let program = if path.is_empty() { kernel } else { path };
                return Invocation {
                    exe: kernel.to_owned(),
                    argv: [program.to_owned()].into_iter().chain(old).collect(),
                };
            }
        }
    };
    let rest = title[program.len()..].trim_start_matches(':').trim();
    let old = match rest.is_empty() {
        true => &argv[1..],
        false => &argv[1..=filled],
    };
    let words = [program].into_iter().chain(rest.split_whitespace());
    let words = words.chain(old.iter().map(String::as_str));
    Invocation {
        exe: exe.to_owned(),
        argv: words.map(str::to_owned).collect(),
    }
}

fn base_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or_default()
}

fn is_spaced_name(comm: &str) -> bool {
    comm.contains(' ') && !comm.contains(['/', '\\', '=', ':', '@', '?']) && !comm.contains(" -")
}

fn is_capital(word: &str) -> bool {
    word.starts_with(|c: char| c.is_uppercase() || c.is_ascii_digit())
}

fn after_drive(title: &str) -> Option<&str> {
    let path = title.strip_prefix(|drive: char| drive.is_ascii_alphabetic())?;
    let path = path.strip_prefix(':')?;
    (path.starts_with(['/', '\\']) && !path.starts_with("//")).then_some(path)
}

fn is_windows_path(title: &str) -> bool {
    after_drive(title).is_some()
}

fn is_plain_path(path: &str) -> bool {
    plain_len(path) == path.len()
}

fn plain_len(path: &str) -> usize {
    let rest = after_drive(path).unwrap_or(path);
    let is_plain = |c: char| c.is_alphanumeric() || r"/\._-+~,".contains(c);
    let plain = rest.find(|c| !is_plain(c)).unwrap_or(rest.len());
    path.len() - rest.len() + plain
}

fn find_known(title: &str, name: &str, cut: bool) -> Option<usize> {
    let after_separator = title.match_indices(['/', '\\']).map(|(at, _)| at + 1);
    let mut starts = [0].into_iter().chain(after_separator);
    starts.find_map(|start| {
        let rest = title[start..]
            .strip_prefix(name)
            .filter(|_| !name.is_empty())?;
        if !cut && !rest.is_empty() && !rest.starts_with(char::is_whitespace) {
            return None;
        }
        let tail = rest.find(char::is_whitespace).unwrap_or(rest.len());
        Some(title.len() - rest.len() + tail)
    })
}

fn without_cut_extension(name: &str) -> &str {
    let ends = [".ex", ".e", "."];
    ends.iter()
        .find_map(|end| name.strip_suffix(end))
        .unwrap_or(name)
}

fn is_rooted(path: &str) -> bool {
    ["/", "./", "../"].iter().any(|root| path.starts_with(root))
}

fn is_name(word: &str, rest: &str) -> bool {
    !word.is_empty()
        && !word.starts_with('-')
        && !rest.starts_with(['/', '\\', '=', '@', '?'])
        && ![":/", ":\\"]
            .iter()
            .any(|address| rest.starts_with(address))
}

fn program_word(title: &str) -> (&str, &str) {
    title.split_at(title.find(ends_name).unwrap_or(title.len()))
}

fn ends_name(c: char) -> bool {
    c.is_whitespace() || matches!(c, '/' | '\\' | '=' | '@' | ':' | '?')
}

fn find_program(title: &str, name: &str, cut: bool) -> Option<Range<usize>> {
    if name.is_empty() {
        return None;
    }
    let first_word = title.split_whitespace().next().unwrap_or_default();
    let (has_path, plain) = (first_word.contains('/'), plain_len(title));
    let in_path = title
        .match_indices('/')
        .map(|(at, _)| at + 1)
        .filter(|_| has_path);
    [0].into_iter().chain(in_path).find_map(|start| {
        let mut end = start + title[start..].strip_prefix(name).map(|_| name.len())?;
        if cut {
            end += title[end..].find(ends_name).unwrap_or(title.len() - end);
        }
        let after = title[end..].chars().next();
        if after.is_some_and(|c| !c.is_whitespace() && c != ':') {
            return None;
        }
        let own = if start < first_word.len() {
            !cut || start <= plain
        } else {
            !cut && end == title.len()
        };
        own.then_some(start..end)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const COMM_LEN: usize = 15;

    fn run(path: &str, comm: &str, argv: &[&str]) -> (String, String) {
        let is_cut = comm.len() == COMM_LEN;
        run_as(path, Comm { name: comm, is_cut }, argv)
    }

    fn run_as(path: &str, comm: Comm, argv: &[&str]) -> (String, String) {
        let argv = argv.iter().map(|arg| arg.to_string()).collect();
        let got = invocation(path, comm, argv);
        (got.exe, got.argv.get(1..).unwrap_or_default().join(" "))
    }

    #[track_caller]
    fn check(path: &str, comm: &str, title: &str, exe: &str, args: &str) {
        assert_eq!(
            run(path, comm, &[title, "", ""]),
            (exe.to_owned(), args.to_owned()),
            "{title}"
        );
    }

    #[test]
    fn a_title_is_its_program_word_and_arguments() {
        let node = "/opt/homebrew/bin/node";
        check(
            node,
            "node",
            "npm exec @scope/server-x",
            "npm",
            "exec @scope/server-x",
        );
        check(
            node,
            "npm exec mcp-re",
            "npm exec mcp-remote https://h/v1/k",
            "npm",
            "exec mcp-remote https://h/v1/k",
        );
        check(
            node,
            "node",
            "next-server (v15.1.0)",
            "next-server",
            "(v15.1.0)",
        );
        check(node, "node", "node (vitest 1)", "node", "(vitest 1)");
        check(
            "/usr/sbin/nginx",
            "nginx",
            "nginx: master process /usr/sbin/nginx -c k",
            "nginx",
            "master process /usr/sbin/nginx -c k",
        );
        check("", "sshd", "sshd: user@pts/0", "sshd", "user@pts/0");
        check(
            "",
            "tmux: server",
            "tmux: server (/tmp/k)",
            "tmux",
            "server (/tmp/k)",
        );
    }

    #[test]
    fn no_argument_in_a_title_is_in_the_name() {
        let secrets = [
            "hunter2",
            "a/hunter2",
            "/x/hunter2.js",
            "https://h/hunter2",
            "KEY=hunter2",
            "a/nodehunter2",
            "k/mcp-server-demohunter2",
            r"k\hunter2.exe",
            "Node Hunter2/hunter2",
        ];
        let programs = [
            "node",
            "/x/bin/node",
            "/x/My App/node",
            "-node",
            "npm",
            "node:",
            "./node",
            r"C:\My App\node.exe",
            "C:/a/node.exe",
            "https://h/node",
            "/x/mcp-server-demo-long",
        ];
        for (program, secret) in programs.iter().flat_map(|p| secrets.map(|s| (p, s))) {
            for between in ["", "--key ", "exec a/node ", "- ", "  "] {
                let title = format!("{program} {between}{secret}");
                let cut: String = title.chars().take(COMM_LEN).collect();
                for comm in ["node", "node.exe", "mcp-server-demo", "", &cut] {
                    for path in ["/x/bin/node", "/x/My App/node", "/x/wine64", ""] {
                        let exe = run(path, comm, &[&title, "hunter2"]).0;
                        assert!(!exe.contains("hunter2"), "{path} {comm} {title}: {exe}");
                    }
                }
            }
        }
    }

    #[test]
    fn text_that_names_no_program_falls_back_to_the_kernel() {
        let node = "/opt/homebrew/bin/node";
        for title in [
            "https://h/v1/hunter2",
            "https://h/v1/hunter2 up",
            "queue/hunter2",
            "KEY=hunter2",
            "KEY=hunter2 up",
            "hunter2@db up",
            "--key hunter2",
            "/",
            "./",
            "/srv/a b/hunter2",
            "/cb?code=hunter2",
            "/srv/run:hunter2",
            " ",
        ] {
            assert_eq!(run(node, title, &[title]).0, "node", "{title}");
            assert_eq!(run("", title, &[title]).0, "", "{title}");
        }
    }

    #[test]
    fn untouched_arguments_are_kept_as_they_are() {
        let argv = ["/Users/u/.local/bin/claude", "--tools", "", "two words"];
        let argv: Vec<String> = argv.map(str::to_owned).to_vec();
        let got = invocation(
            "/Users/u/.local/bin/claude",
            Comm {
                name: "2.1.349",
                is_cut: false,
            },
            argv.clone(),
        );
        assert_eq!((got.exe.as_str(), got.argv), ("claude", argv));
    }

    #[test]
    fn the_invoked_name_wins_over_the_file_behind_it() {
        let versioned = "/Users/u/.local/share/claude/versions/2.1.349";
        check(versioned, "2.1.349", "claude", "claude", " ");
        check(versioned, "2.1.349", "", "2.1.349", " ");
        check("/usr/bin/bash", "sh", "/bin/sh", "sh", " ");
        check("/bin/zsh", "zsh", "-zsh", "zsh", " ");
        check(
            "/x/lib/cli.mjs",
            "typescript-lang",
            "node_modules/.bin/typescript-language-server",
            "typescript-language-server",
            " ",
        );
        check(
            "/x/target/debug/pitwall",
            "pitwall",
            "target/debug/pitwall",
            "pitwall",
            " ",
        );
    }

    #[test]
    fn a_program_named_in_an_argument_is_not_the_one_that_runs() {
        for title in [
            "./run --key a/python3 hunter2.py",
            "/x/y --k https://h/python3 hunter2.py",
        ] {
            let got = run("/usr/bin/python3", "python3", &[title, "-u"]);
            assert_eq!(got, ("python3".to_owned(), "-u".to_owned()), "{title}");
        }
    }

    #[test]
    fn a_name_with_spaces_is_read_from_comm_when_the_path_is_hidden() {
        for (comm, title, exe, args) in [
            (
                "Plex Media Serv",
                "/usr/lib/plex/Plex Media Server",
                "Plex Media Serv",
                "",
            ),
            (
                "My App",
                "/opt/x/My App --type=renderer",
                "My App",
                "--type=renderer",
            ),
            (
                "npm exec mcp-re",
                "npm exec mcp-remote k",
                "npm",
                "exec mcp-remote k",
            ),
        ] {
            let got = run("", comm, &[title]);
            assert_eq!(got, (exe.to_owned(), args.to_owned()), "{title}");
        }
        assert_eq!(run("", "Web Content", &[]).0, "Web Content");
    }

    #[test]
    fn an_argument_never_becomes_part_of_the_name() {
        for (path, comm, title, exe) in [
            (
                "",
                "Worker 3 Queue ",
                "Worker 3 Queue hunter2",
                "Worker 3 Queue",
            ),
            (
                "",
                "Job Runner For ",
                "Job Runner For hunter2 up",
                "Job Runner For",
            ),
            (
                "",
                "Long App Title ",
                "/x/Long App Title hunter2",
                "Long App Title",
            ),
            (
                "",
                "Plex Media Serv",
                "/x/Plex Media Servhunter2",
                "Plex Media Serv",
            ),
            (
                "",
                "Plex Media Serv",
                "/x/Plex Media Serv/hunter2",
                "Plex Media Serv",
            ),
            (
                "",
                "mcp-server-demo",
                "/x/y --k https://h/mcp-server-demohunter2 z",
                "mcp-server-demo",
            ),
            (
                "",
                "mcp-server-demo",
                "/x/y --k a/mcp-server-demohunter2",
                "mcp-server-demo",
            ),
            ("", "foo --k hunter2", "/x/foo --k hunter2", "foo"),
            ("", "foo hunter2", "/x/foo hunter2", "foo"),
            ("", "foo k/hunter2", "/x/foo k/hunter2", "foo"),
            ("", "Foo KEY=hunter2", "/x/Foo KEY=hunter2", "Foo"),
            ("", "Foo Bob:hunter2", "/x/Foo Bob:hunter2", "Foo"),
        ] {
            assert_eq!(run(path, comm, &[title]).0, exe, "{title}");
        }
        let whole = Comm {
            name: "mcp-server-demo",
            is_cut: false,
        };
        let title = "q/mcp-server-demo-hunter2";
        assert_eq!(run_as("/x/mcp-server-demo", whole, &[title]).0, whole.name);

        for (path, comm, title) in [
            ("/x/wine", "node: k/hunter2", "C:/node: k/hunter2.js"),
            ("/x/wine", "node: k/hunter2", r"C:\node: k/hunter2.js"),
            ("/x/wine", "node           ", "C:/nodeapp k/hunter2.js"),
            (
                "/x/wine",
                "python.exe",
                r"C:\a b\L.exe /k q\python.exe hunter2.py",
            ),
            (
                "/x/wine",
                "mcp-server-demo",
                r"C:\app\x.exe /key https://h/mcp-server-demohunter2",
            ),
            (
                "/x/wine",
                "mcp-server-demo",
                r"C:\app\x.exe run k\mcp-server-demohunter2",
            ),
            (
                "/x/wine",
                "mcp-server-demo",
                r"C:\app\x run k\mcp-server-demohunter2",
            ),
            (
                "/x/wine",
                "mcp-server-demo",
                r"C:\app\x https://h\mcp-server-demohunter2.exe",
            ),
            (
                "/x/wine",
                "mcp-server-demo",
                "https://h/mcp-server-demohunter2",
            ),
            ("/x/node", "node", "s://h/a q/node k/hunter2.js"),
            ("/x/node", "node", "bob:hunter2@h/node k"),
            ("/x/node", "", "/cb?u=a/hunter2"),
        ] {
            let exe = run(path, comm, &[title]).0;
            assert!(!exe.contains("hunter2"), "{title}: {exe}");
        }
    }

    #[test]
    fn a_long_title_that_repeats_the_name_is_read_quickly() {
        let started = std::time::Instant::now();
        let repeated = |name: &str| format!("{name}/").repeat((1 << 20) / name.len());
        let title = repeated("mcp-server-demo");
        run("", "mcp-server-demo", &[&title]);
        let title = format!("C:/{}", repeated("python.exe"));
        run("/x/wine", "python.exe", &[&title]);
        let plain = "a".repeat(1 << 19);
        let names = "/mcp-server-demo:".repeat((1 << 19) / 17);
        run("", "mcp-server-demo", &[&format!("{plain}@{names}")]);
        run("", "mcp-server-demo", &[&format!("{plain}{names}")]);
        assert!(started.elapsed() < std::time::Duration::from_secs(10));
    }

    #[test]
    fn a_windows_program_is_named_by_its_file() {
        let wine = "/usr/lib/wine/wine64-preloader";
        let title = r"C:\windows\system32\services.exe";
        assert_eq!(run(wine, "services.exe", &[title]).0, "services.exe");
        let title = r"S:\common\Cyberpunk 2077\bin\Cyberpunk2077.exe";
        assert_eq!(run(wine, "Cyberpunk2077.e", &[title]).0, "Cyberpunk2077");
        let title = r"S:\common\Among Us\Among Us.exe";
        assert_eq!(run(wine, "Among Us.exe", &[title]).0, "Among Us.exe");
        let title = r"S:\common\Stardew Valley\Stardew Valley.exe";
        assert_eq!(run(wine, "Stardew Valley.", &[title]).0, "Stardew Valley");
        let title = r"S:\My - Games\Slay the Spire.exe";
        assert_eq!(run(wine, "Slay the Spire.", &[title]).0, "Slay the Spire");
        let title = r"S:\B\LongGameName_v12(x64).exe";
        assert_eq!(run(wine, "LongGameName_v1", &[title]).0, "LongGameName_v1");
        let title = r"C:\a\game --key k\game-hunter2.exe";
        assert_eq!(run(wine, "game", &[title]).0, "game");
        let title = r"C:\a\App KEY=hunter2 Game.exe :";
        assert_eq!(run(wine, "App", &[title]).0, "App");
        let title = "C:/Program Files/Epic Games/EpicGamesLauncher.exe";
        assert_eq!(run(wine, "EpicGamesLaunch", &[title]).0, "EpicGamesLaunch");
        let title = "C:/My Games/Game.exe -k hunter2";
        assert_eq!(run(wine, "GameThread", &[title]).0, "wine64-preloader");
        let title = r"Z:\My Games\Game.exe -key a\hunter2";
        assert_eq!(run(wine, "Game.exe", &[title]).0, "Game.exe");
    }

    #[test]
    fn only_a_login_shell_starts_with_a_dash() {
        for (path, title, exe) in [
            ("/bin/zsh", "-zsh", "zsh"),
            ("/bin/bash", "-sh", "sh"),
            ("/x/worker", "-phunter2 up", "worker"),
            ("/x/worker", "-hunter2", "worker"),
            ("", "-hunter2", ""),
        ] {
            assert_eq!(run(path, "", &[title]).0, exe, "{title}");
        }
        assert_eq!(run("", "bash", &["-bash"]).0, "bash");
    }

    #[test]
    fn an_app_name_keeps_its_spaces() {
        let helper = "/Applications/A B.app/Contents/MacOS/A B Helper (Plugin)";
        check(helper, "", helper, "A B Helper (Plugin)", " ");
        check(
            helper,
            "",
            &format!("{helper} --type=x /k"),
            "A B Helper (Plugin)",
            "--type=x /k",
        );
        check(
            helper,
            "",
            "A B Helper (Plugin): host /k",
            "A B Helper (Plugin)",
            "host /k",
        );
        check(
            "/opt/node files/bin/node",
            "",
            "/opt/node files/bin/node",
            "node",
            " ",
        );
    }
}

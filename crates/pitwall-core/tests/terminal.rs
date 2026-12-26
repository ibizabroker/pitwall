use pitwall_core::collector::AllowedEnv;
use pitwall_core::snapshot::{Mux, TerminalApp, TerminalRef};
use pitwall_core::terminal::{Attempt, JumpOutcome, detect, jump};

fn env(vars: &[(&str, &str)]) -> AllowedEnv {
    AllowedEnv::from_vars(vars.iter().map(|(k, v)| (*k, *v)))
}

fn names(list: &[&str]) -> Vec<String> {
    list.iter().map(|n| (*n).to_owned()).collect()
}

const TMUX: (&str, &str) = ("TMUX", "/tmp/tmux-501/default,4242,0");

#[test]
fn the_app_and_the_multiplexer_are_found_from_ancestors_and_variables() {
    let tmux = |pane: &str| {
        Some(Mux::Tmux {
            socket: "/tmp/tmux-501/default".into(),
            pane: pane.into(),
        })
    };
    let rex = || TerminalApp::Rex {
        block: "block:01ab".into(),
    };
    let editor = |fork: &str| TerminalApp::VsCode { fork: fork.into() };
    let rex_block = ("REX_BLOCK", "block:01ab");
    let vscode = ("TERM_PROGRAM", "vscode");
    type Case<'a> = (
        &'a str,
        &'a [(&'a str, &'a str)],
        &'a [&'a str],
        TerminalApp,
        Option<Mux>,
    );
    let cases: [Case; 14] = [
        (
            "rex through its server",
            &[rex_block, ("TERM_PROGRAM", "rex")],
            &[
                "zsh",
                "login",
                "/Applications/Rex Server.app/Contents/MacOS/rex",
            ],
            rex(),
            None,
        ),
        (
            "tmux variables leaked into a rex block",
            &[rex_block, TMUX, ("TMUX_PANE", "%1")],
            &["zsh", "rex"],
            rex(),
            None,
        ),
        (
            "tmux inside rex",
            &[
                rex_block,
                TMUX,
                ("TMUX_PANE", "%3"),
                ("TERM_PROGRAM", "tmux"),
            ],
            &["zsh", "tmux"],
            rex(),
            tmux("%3"),
        ),
        (
            "the innermost multiplexer",
            &[
                TMUX,
                ("TMUX_PANE", "%3"),
                ("STY", "77.pts-1.host"),
                ("WINDOW", "2"),
            ],
            &["bash", "screen", "bash", "tmux"],
            TerminalApp::Unknown,
            Some(Mux::Screen {
                sty: "77.pts-1.host".into(),
                window: 2,
            }),
        ),
        (
            "no ancestors, only variables",
            &[
                TMUX,
                ("TMUX_PANE", "%9"),
                ("ZELLIJ_SESSION_NAME", "w"),
                ("ZELLIJ_PANE_ID", "1"),
            ],
            &[],
            TerminalApp::Unknown,
            tmux("%9"),
        ),
        (
            "the nearest app, not the one whose variables were inherited",
            &[
                ("TERM_PROGRAM", "iTerm.app"),
                ("ITERM_SESSION_ID", "w0t0p0:AAAA"),
                ("KITTY_WINDOW_ID", "2"),
                ("KITTY_LISTEN_ON", "unix:/tmp/kitty-9"),
            ],
            &["zsh", "kitty", "zsh", "login", "iTerm2"],
            TerminalApp::Kitty {
                window: 2,
                listen_on: Some("unix:/tmp/kitty-9".into()),
            },
            None,
        ),
        (
            "under tmux, a kitty window id and not an inherited TERM_PROGRAM",
            &[
                TMUX,
                ("TMUX_PANE", "%2"),
                ("TERM_PROGRAM", "iTerm.app"),
                ("ITERM_SESSION_ID", "w0t0p0:AAAA"),
                ("KITTY_WINDOW_ID", "5"),
            ],
            &["zsh", "tmux"],
            TerminalApp::Kitty {
                window: 5,
                listen_on: None,
            },
            tmux("%2"),
        ),
        (
            "iterm2 through its session server",
            &[("ITERM_SESSION_ID", "w0t1p0:BBBB")],
            &["zsh", "login", "iTermServer-3.5.4"],
            TerminalApp::Iterm2 {
                session_id: "w0t1p0:BBBB".into(),
            },
            None,
        ),
        (
            "a fork of vs code",
            &[vscode],
            &["zsh", "Cursor Helper (Plugin)", "Cursor"],
            editor("cursor"),
            None,
        ),
        (
            "insiders on macos",
            &[vscode],
            &["zsh", "Code - Insiders Helper (Plugin)", "Code - Insiders"],
            editor("code-insiders"),
            None,
        ),
        (
            "insiders on linux",
            &[vscode],
            &["zsh", "code-insiders", "code-insiders"],
            editor("code-insiders"),
            None,
        ),
        (
            "jetbrains",
            &[("TERMINAL_EMULATOR", "JetBrains-JediTerm")],
            &[],
            TerminalApp::JetBrains,
            None,
        ),
        (
            "konsole",
            &[
                ("KONSOLE_DBUS_SERVICE", ":1.42"),
                ("KONSOLE_DBUS_SESSION", "/Sessions/3"),
                ("KONSOLE_DBUS_WINDOW", "/Windows/2"),
            ],
            &["bash", "konsole"],
            TerminalApp::Konsole {
                service: ":1.42".into(),
                session: "/Sessions/3".into(),
                window: Some("/Windows/2".into()),
            },
            None,
        ),
        (
            "gnome terminal, whose name the kernel cuts",
            &[],
            &["bash", "gnome-terminal-"],
            TerminalApp::GnomeTerminal,
            None,
        ),
    ];
    for (name, vars, ancestors, app, mux) in cases {
        let expected = TerminalRef {
            app,
            mux,
            tty: Some("/dev/ttys004".into()),
        };
        let found = detect(&env(vars), Some("ttys004"), &names(ancestors));
        assert_eq!(found, Some(expected), "{name}");
    }
    let service = detect(
        &env(&[("CODEX_HOME", "/x")]),
        Some("ttys1"),
        &names(&["launchd"]),
    );
    assert_eq!(service, None, "nothing like a terminal");
}

#[test]
fn an_unreachable_terminal_falls_back_to_text() {
    let target = TerminalRef {
        app: TerminalApp::Unknown,
        mux: Some(Mux::Unknown),
        tty: Some("/dev/ttys007".into()),
    };
    assert_eq!(
        jump(&target, &Attempt::default()),
        JumpOutcome::TextOnly {
            location: "an unknown terminal (/dev/ttys007)".into(),
        }
    );
}

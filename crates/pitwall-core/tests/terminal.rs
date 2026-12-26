use std::fs::Permissions;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::Command;

use pitwall_core::collector::AllowedEnv;
use pitwall_core::snapshot::{Mux, TerminalApp, TerminalRef};
use pitwall_core::terminal::{Attempt, JumpLevel, JumpOutcome, ViewerEnv, detect, jump};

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
        jump(&target, &ViewerEnv::default(), &Attempt::default()),
        JumpOutcome::TextOnly {
            location: "an unknown terminal (/dev/ttys007)".into(),
            hint: None,
        }
    );
}

fn alone_with(test: &str, programs: &[(&str, &str)], display: Option<&str>) -> Option<PathBuf> {
    const MARK: &str = "PITWALL_TEST_STAND_INS";
    if let Some(dir) = std::env::var_os(MARK) {
        return Some(dir.into());
    }
    let dir = tempfile::tempdir().unwrap();
    for (name, body) in programs {
        let path = dir.path().join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, Permissions::from_mode(0o755)).unwrap();
    }
    let mut again = Command::new(std::env::current_exe().unwrap());
    again.args(["--exact", test]).env(MARK, dir.path());
    again.env("PATH", dir.path());
    for name in ["DISPLAY", "WAYLAND_DISPLAY", "SWAYSOCK"] {
        again.env_remove(name);
    }
    again.env_remove("HYPRLAND_INSTANCE_SIGNATURE");
    again.envs(display.map(|display| ("DISPLAY", display)));
    assert!(again.status().unwrap().success());
    None
}

fn go_to(app: TerminalApp) -> JumpOutcome {
    let target = TerminalRef {
        app,
        mux: None,
        tty: Some("/dev/ttys004".into()),
    };
    jump(&target, &ViewerEnv::default(), &Attempt::default())
}

#[test]
fn kitty_without_a_socket_is_not_asked() {
    let test = "kitty_without_a_socket_is_not_asked";
    let kitten = r#"echo asked >> "${0%/*}/asked""#;
    let programs = [("kitten", kitten), ("osascript", "echo found")];
    let Some(dir) = alone_with(test, &programs, None) else {
        return;
    };
    let kitty = |listen_on| TerminalApp::Kitty {
        window: 3,
        listen_on,
    };
    let (JumpOutcome::Focused { hint, .. } | JumpOutcome::TextOnly { hint, .. }) =
        go_to(kitty(None));
    assert!(hint.unwrap().contains("listen_on"));
    assert!(!dir.join("asked").exists());
    go_to(kitty(Some("unix:/tmp/none".into())));
    assert!(dir.join("asked").exists(), "the stand-in does get called");
}

#[test]
fn the_exact_window_in_front_leaves_nothing_to_say() {
    let test = "the_exact_window_in_front_leaves_nothing_to_say";
    if !cfg!(target_os = "linux") || alone_with(test, &[("wmctrl", "exit 0")], Some(":9")).is_none()
    {
        return;
    }
    let alacritty = TerminalApp::Alacritty {
        window_id: Some(0x0420_0003),
    };
    let there = JumpOutcome::Focused {
        level: JumpLevel::Window,
        hint: None,
    };
    assert_eq!(go_to(alacritty), there);
}

#[test]
fn a_rex_pane_in_another_rex_session_is_found() {
    let test = "a_rex_pane_in_another_rex_session_is_found";
    let rex = r#"case "$*" in *"-s there"*) ;; *) exit 1 ;; esac"#;
    let programs = [("rex", rex), ("osascript", "echo found")];
    if alone_with(test, &programs, None).is_none() {
        return;
    }
    let outcome = go_to(TerminalApp::Rex {
        block: "there".into(),
    });
    let JumpOutcome::Focused { level, .. } = outcome else {
        panic!("{outcome:?}");
    };
    assert_eq!(level, JumpLevel::Pane);
}

#[test]
fn rex_is_told_to_show_the_session_that_holds_the_pane() {
    let test = "rex_is_told_to_show_the_session_that_holds_the_pane";
    let rex = r#"case "$1" in session) echo '{"session_id":"session:0a1b"}' ;; esac"#;
    let shows = r#"case "$*" in *"show s"*"-- 0a1b") echo found ;; *) exit 1 ;; esac"#;
    let programs = [("rex", rex), ("osascript", shows)];
    if !cfg!(target_os = "macos") || alone_with(test, &programs, None).is_none() {
        return;
    }
    let there = JumpOutcome::Focused {
        level: JumpLevel::Pane,
        hint: None,
    };
    assert_eq!(go_to(TerminalApp::Rex { block: "b".into() }), there);
}

#[test]
fn rex_in_front_of_an_unknown_session_says_so() {
    let test = "rex_in_front_of_an_unknown_session_says_so";
    let programs = [("rex", "exit 0"), ("osascript", "echo found")];
    if !cfg!(target_os = "macos") || alone_with(test, &programs, None).is_none() {
        return;
    }
    let outcome = go_to(TerminalApp::Rex { block: "b".into() });
    let JumpOutcome::Focused { hint, .. } = outcome else {
        panic!("{outcome:?}");
    };
    assert!(hint.unwrap().contains("another session"));
}

#[test]
fn a_refused_app_behind_its_chosen_pane_names_the_setting() {
    let test = "a_refused_app_behind_its_chosen_pane_names_the_setting";
    let programs = [("rex", "exit 0"), ("osascript", "exit 1")];
    if !cfg!(target_os = "macos") || alone_with(test, &programs, None).is_none() {
        return;
    }
    let JumpOutcome::Focused { level, hint } = go_to(TerminalApp::Rex { block: "b".into() }) else {
        panic!("rex chose the pane");
    };
    assert_eq!(level, JumpLevel::Pane);
    let hint = hint.unwrap();
    assert!(
        hint.contains("behind") && hint.contains("Automation"),
        "{hint}"
    );
}

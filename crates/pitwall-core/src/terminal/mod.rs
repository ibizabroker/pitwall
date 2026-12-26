pub mod applescript;
pub mod cli;
pub mod cmd;
pub mod mux;
pub mod wm;

use std::path::PathBuf;
use std::time::Duration;

pub use cmd::{Attempt, Cmd, Patience};

use crate::collector::AllowedEnv;
use crate::platform::process_env;
use crate::snapshot::{Mux, TerminalApp, TerminalRef};

pub fn detect(env: &AllowedEnv, tty: Option<&str>, ancestors: &[String]) -> Option<TerminalRef> {
    let names: Vec<&str> = ancestors.iter().map(|a| exe_name(a)).collect();
    let innermost = names
        .iter()
        .enumerate()
        .find_map(|(i, n)| Some((i, pane_server(n)?)));
    let (mux, inside) = match innermost {
        Some((i, PaneServer::Mux(kind))) => (mux_from_env(kind, env), &names[..i]),
        Some((i, PaneServer::Rex)) => (None, &names[..=i]),
        None if names.is_empty() => (
            [MuxKind::Tmux, MuxKind::Zellij, MuxKind::Screen]
                .into_iter()
                .find_map(|kind| mux_from_env(kind, env)),
            &names[..],
        ),
        None => (None, &names[..]),
    };
    let app = inside
        .iter()
        .find_map(|n| app_kind(n))
        .or_else(|| env_kind(env))
        .and_then(|kind| build_app(kind, env, &names));
    if app.is_none() && mux.is_none() {
        return None;
    }
    Some(TerminalRef {
        app: app.unwrap_or(TerminalApp::Unknown),
        mux,
        tty: tty.filter(|t| !t.is_empty()).map(|t| {
            if t.starts_with('/') {
                t.to_owned()
            } else {
                format!("/dev/{t}")
            }
        }),
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MuxKind {
    Tmux,
    Zellij,
    Screen,
}

enum PaneServer {
    Mux(MuxKind),
    Rex,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AppKind {
    Rex,
    Iterm2,
    Ghostty,
    WezTerm,
    Kitty,
    AppleTerminal,
    Konsole,
    Alacritty,
    Warp,
    VsCode(&'static str),
    JetBrains,
    GnomeTerminal,
}

fn exe_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn pane_server(name: &str) -> Option<PaneServer> {
    let name = name.to_ascii_lowercase();
    Some(match name.as_str() {
        "tmux" | "tmux: server" => PaneServer::Mux(MuxKind::Tmux),
        "zellij" => PaneServer::Mux(MuxKind::Zellij),
        "screen" => PaneServer::Mux(MuxKind::Screen),
        "rex" => PaneServer::Rex,
        _ => return None,
    })
}

fn mux_from_env(kind: MuxKind, env: &AllowedEnv) -> Option<Mux> {
    match kind {
        MuxKind::Tmux => {
            let socket = env.tmux.as_deref()?.split(',').next()?;
            Some(Mux::Tmux {
                socket: PathBuf::from(socket),
                pane: env.tmux_pane.clone()?,
            })
        }
        MuxKind::Zellij => Some(Mux::Zellij {
            session: env.zellij_session_name.clone()?,
            pane: env.zellij_pane_id.as_deref()?.parse().ok()?,
        }),
        MuxKind::Screen => Some(Mux::Screen {
            sty: env.sty.clone()?,
            window: env.window.as_deref()?.parse().ok()?,
        }),
    }
}

const JETBRAINS: &[&str] = &[
    "idea",
    "pycharm",
    "webstorm",
    "goland",
    "clion",
    "rustrover",
    "rider",
    "phpstorm",
    "rubymine",
    "datagrip",
    "studio",
];

fn app_kind(name: &str) -> Option<AppKind> {
    let name = name.to_ascii_lowercase();
    let starts = |prefix: &str| name.starts_with(prefix);
    Some(match name.as_str() {
        "rex" => AppKind::Rex,
        "iterm2" => AppKind::Iterm2,
        _ if starts("itermserver") => AppKind::Iterm2,
        "ghostty" => AppKind::Ghostty,
        "wezterm-gui" | "wezterm" | "wezterm-mux-server" => AppKind::WezTerm,
        "kitty" => AppKind::Kitty,
        "terminal" => AppKind::AppleTerminal,
        "konsole" => AppKind::Konsole,
        "alacritty" => AppKind::Alacritty,
        "warp" | "warp-terminal" => AppKind::Warp,
        _ if starts("gnome-terminal") => AppKind::GnomeTerminal,
        _ if starts("cursor") => AppKind::VsCode("cursor"),
        _ if starts("windsurf") => AppKind::VsCode("windsurf"),
        "code-insiders" | "code - insiders" => AppKind::VsCode("code-insiders"),
        _ if starts("code - insiders helper") => AppKind::VsCode("code-insiders"),
        "code" => AppKind::VsCode("code"),
        _ if starts("code helper") => AppKind::VsCode("code"),
        _ if JETBRAINS.contains(&name.as_str()) => AppKind::JetBrains,
        _ => return None,
    })
}

fn env_kind(env: &AllowedEnv) -> Option<AppKind> {
    let silent = [
        (env.kitty_window_id.is_some(), AppKind::Kitty),
        (env.konsole_dbus_session.is_some(), AppKind::Konsole),
        (env.alacritty_window_id.is_some(), AppKind::Alacritty),
        (env.gnome_terminal_screen.is_some(), AppKind::GnomeTerminal),
    ];
    let by_program = env.term_program.as_deref().and_then(|p| {
        Some(match p {
            "rex" => AppKind::Rex,
            "iTerm.app" => AppKind::Iterm2,
            "ghostty" => AppKind::Ghostty,
            "WezTerm" => AppKind::WezTerm,
            "Apple_Terminal" => AppKind::AppleTerminal,
            "WarpTerminal" => AppKind::Warp,
            "vscode" => AppKind::VsCode("code"),
            _ => return None,
        })
    });
    let by_emulator = env
        .terminal_emulator
        .as_deref()
        .filter(|e| e.starts_with("JetBrains"))
        .map(|_| AppKind::JetBrains);
    let first_set = |pairs: &[(bool, AppKind)]| pairs.iter().find_map(|(set, k)| set.then_some(*k));
    first_set(&silent)
        .or(by_program)
        .or(by_emulator)
        .or_else(|| {
            first_set(&[
                (env.rex_block.is_some(), AppKind::Rex),
                (env.iterm_session_id.is_some(), AppKind::Iterm2),
                (env.wezterm_pane.is_some(), AppKind::WezTerm),
            ])
        })
}

fn build_app(kind: AppKind, env: &AllowedEnv, ancestors: &[&str]) -> Option<TerminalApp> {
    Some(match kind {
        AppKind::Rex => TerminalApp::Rex {
            block: env.rex_block.clone()?,
        },
        AppKind::Iterm2 => TerminalApp::Iterm2 {
            session_id: env.iterm_session_id.clone().unwrap_or_default(),
        },
        AppKind::Ghostty => TerminalApp::Ghostty,
        AppKind::WezTerm => TerminalApp::WezTerm {
            pane: env.wezterm_pane.as_deref()?.parse().ok()?,
        },
        AppKind::Kitty => TerminalApp::Kitty {
            window: env.kitty_window_id.as_deref()?.parse().ok()?,
            listen_on: env.kitty_listen_on.clone(),
        },
        AppKind::AppleTerminal => TerminalApp::AppleTerminal,
        AppKind::Konsole => TerminalApp::Konsole {
            service: env.konsole_dbus_service.clone()?,
            session: env.konsole_dbus_session.clone()?,
            window: env.konsole_dbus_window.clone(),
        },
        AppKind::Alacritty => TerminalApp::Alacritty {
            window_id: env
                .alacritty_window_id
                .as_deref()
                .and_then(|w| w.parse().ok()),
        },
        AppKind::Warp => TerminalApp::Warp,
        AppKind::VsCode(fork) => {
            let fork = ancestors
                .iter()
                .find_map(|n| match app_kind(n) {
                    Some(AppKind::VsCode(f)) => Some(f),
                    _ => None,
                })
                .unwrap_or(fork);
            TerminalApp::VsCode { fork: fork.into() }
        }
        AppKind::JetBrains => TerminalApp::JetBrains,
        AppKind::GnomeTerminal => TerminalApp::GnomeTerminal,
    })
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ViewerEnv {
    pub env: AllowedEnv,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JumpOutcome {
    Focused {
        level: JumpLevel,
        hint: Option<String>,
    },
    TextOnly {
        location: String,
        hint: Option<String>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum JumpLevel {
    App,
    Window,
    Tab,
    Pane,
}

const MAX_NESTING: usize = 3;
const APP_BEHIND: &str = "its app may still be behind other windows";
const RAISE_TIME: Duration = Duration::from_secs(1);

pub fn jump(target: &TerminalRef, viewer: &ViewerEnv, attempt: &Attempt) -> JumpOutcome {
    let mut current = target.clone();
    let mut through_mux = false;
    for _ in 0..MAX_NESTING {
        let Some(m) = current.mux.take() else { break };
        match mux::focus(&m, viewer, attempt) {
            mux::MuxFocus::Viewer(level) => return focused(level, None),
            mux::MuxFocus::Selected {
                client: Some(client),
            } => {
                through_mux = true;
                match terminal_of(client.pid, &client.tty, attempt) {
                    Some(outer) => current = outer,
                    None => current.tty = Some(client.tty),
                }
            }
            mux::MuxFocus::Selected { client: None }
                if matches!(m, Mux::Tmux { .. }) && !attempt.ran_out() =>
            {
                return text_only(target, Some(mux::attach_hint(&m)));
            }
            mux::MuxFocus::Selected { client: None } => {
                through_mux = true;
                current.tty = None;
            }
            mux::MuxFocus::Failed => current.tty = None,
        }
    }
    let (level, stopped) = focus_app(&current, attempt);
    let why = stopped.unwrap_or(Why::NotFound);
    let behind = || {
        stopped.map(|why| match why {
            Why::Denied if cfg!(target_os = "macos") => {
                "its app may be behind; check Automation in System Settings > Privacy & Security"
                    .to_owned()
            }
            Why::NotShown => "Rex may still show another session".to_owned(),
            _ => APP_BEHIND.to_owned(),
        })
    };
    match level {
        Some(level) if through_mux && level >= JumpLevel::Tab => focused(JumpLevel::Pane, behind()),
        Some(JumpLevel::App) => focused(JumpLevel::App, app_hint(&current.app, why)),
        Some(level) => focused(level, behind()),
        None => text_only(
            target,
            hint(&current.app, why, || raiser_hint(&current.app)),
        ),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    ToolMissing,
    Denied,
    NotFound,
    NoAnswer,
    NotShown,
}

fn focus_app(target: &TerminalRef, attempt: &Attempt) -> (Option<JumpLevel>, Option<Why>) {
    if let Some(level) = cli::jump(target, attempt) {
        return (Some(level), show_pane(target, attempt).err());
    }
    if let Some(level) = applescript::jump(target, attempt) {
        return (Some(level), None);
    }
    let raised = raise(target, attempt);
    if let Ok(level) = raised
        && level > JumpLevel::App
    {
        return (Some(level), None);
    }
    let why = if attempt.ran_out() {
        Why::NoAnswer
    } else {
        why_stopped(&target.app, raised.err(), on_path)
    };
    (raised.ok(), Some(why))
}

fn why_stopped(app: &TerminalApp, raise_failure: Option<Why>, has: impl Fn(&str) -> bool) -> Why {
    let tools: &[&str] = match app {
        TerminalApp::Konsole { .. } => &["qdbus", "qdbus6"],
        TerminalApp::Rex { .. } => &["rex"],
        TerminalApp::WezTerm { .. } => &["wezterm"],
        TerminalApp::Kitty {
            listen_on: None, ..
        } => return Why::Denied,
        TerminalApp::Kitty { .. } => &["kitten"],
        _ => return raise_failure.unwrap_or(Why::NotFound),
    };
    if !tools.iter().any(|tool| has(tool)) {
        Why::ToolMissing
    } else if matches!(app, TerminalApp::Kitty { .. }) {
        Why::Denied
    } else {
        Why::NotFound
    }
}

fn on_path(tool: &str) -> bool {
    std::env::var_os("PATH")
        .is_some_and(|path| std::env::split_paths(&path).any(|dir| dir.join(tool).is_file()))
}

fn focused(level: JumpLevel, hint: Option<String>) -> JumpOutcome {
    JumpOutcome::Focused { level, hint }
}

fn raise(target: &TerminalRef, attempt: &Attempt) -> Result<JumpLevel, Why> {
    if cfg!(target_os = "macos") {
        applescript::activate(&target.app, attempt)
    } else {
        attempt.leave(RAISE_TIME);
        wm::jump(target, attempt).ok_or(Why::NotFound)
    }
}

fn show_pane(target: &TerminalRef, attempt: &Attempt) -> Result<JumpLevel, Why> {
    let TerminalApp::Rex { block } = &target.app else {
        return raise(target, attempt);
    };
    if !cfg!(target_os = "macos") {
        return raise(target, attempt);
    }
    let session = cli::rex_session(block, attempt);
    if session.is_some_and(|s| applescript::show_rex_session(&s, attempt)) {
        return Ok(JumpLevel::Pane);
    }
    raise(target, attempt)?;
    Err(Why::NotShown)
}

fn text_only(target: &TerminalRef, hint: Option<String>) -> JumpOutcome {
    JumpOutcome::TextOnly {
        location: location(target),
        hint,
    }
}

fn terminal_of(pid: u32, tty: &str, attempt: &Attempt) -> Option<TerminalRef> {
    let env = process_env(pid)?;
    let ancestors = ancestors(pid, attempt);
    detect(&env, Some(tty), &ancestors)
}

fn ancestors(pid: u32, attempt: &Attempt) -> Vec<String> {
    let parent_and_name = |pid: u32| {
        let line = Cmd::new("ps", ["-o", "ppid=,comm=", "-p", &pid.to_string()]).run(attempt)?;
        let (parent, name) = line.trim().split_once(char::is_whitespace)?;
        Some((parent.parse::<u32>().ok()?, name.trim().to_owned()))
    };
    let mut names = Vec::new();
    let mut next = parent_and_name(pid).map(|(parent, _)| parent);
    while let Some(pid) = next.filter(|p| *p > 1 && names.len() < 32) {
        let Some((parent, name)) = parent_and_name(pid) else {
            break;
        };
        names.push(name);
        next = Some(parent);
    }
    names
}

pub fn location(target: &TerminalRef) -> String {
    let app = match &target.app {
        TerminalApp::Rex { block } => format!("Rex block {block}"),
        TerminalApp::Iterm2 { session_id } if !session_id.is_empty() => {
            format!("iTerm2 session {session_id}")
        }
        TerminalApp::Iterm2 { .. } => "iTerm2".into(),
        TerminalApp::Ghostty => "Ghostty".into(),
        TerminalApp::WezTerm { pane } => format!("WezTerm pane {pane}"),
        TerminalApp::Kitty { window, .. } => format!("kitty window {window}"),
        TerminalApp::AppleTerminal => "Terminal".into(),
        TerminalApp::Konsole { session, .. } => format!("Konsole session {session}"),
        TerminalApp::Alacritty { .. } => "Alacritty".into(),
        TerminalApp::Warp => "Warp".into(),
        TerminalApp::VsCode { fork } => format!("{fork} terminal"),
        TerminalApp::JetBrains => "JetBrains IDE terminal".into(),
        TerminalApp::GnomeTerminal => "GNOME Terminal".into(),
        TerminalApp::Unknown => "an unknown terminal".into(),
    };
    let mut text = match &target.mux {
        Some(Mux::Tmux { socket, pane }) => {
            format!("tmux pane {pane} ({}) in {app}", socket.display())
        }
        Some(Mux::Zellij { session, pane }) => {
            format!("Zellij session {session} pane {pane} in {app}")
        }
        Some(Mux::Screen { sty, window }) => format!("screen {sty} window {window} in {app}"),
        Some(Mux::Unknown) | None => app,
    };
    if let Some(tty) = &target.tty {
        text.push_str(&format!(" ({tty})"));
    }
    text
}

fn hint(app: &TerminalApp, why: Why, raiser: impl FnOnce() -> Option<String>) -> Option<String> {
    setup_hint(app, why).or_else(|| {
        if cfg!(target_os = "linux") {
            raiser()
        } else {
            None
        }
    })
}

fn raiser_hint(app: &TerminalApp) -> Option<String> {
    wm::hint(app, wm::Display::current(), on_path)
}

fn app_hint(app: &TerminalApp, why: Why) -> Option<String> {
    let window = |name: &str| format!("pitwall can't tell which {name} window holds the Session");
    match app {
        TerminalApp::VsCode { fork } => Some(window(fork)),
        TerminalApp::JetBrains => Some(window("JetBrains IDE")),
        _ => setup_hint(app, why),
    }
}

fn setup_hint(app: &TerminalApp, why: Why) -> Option<String> {
    let automation = |name: &str| {
        format!(
            "allow your terminal to control {name} in System Settings > Privacy & Security > Automation"
        )
    };
    let silent = "it did not answer in time";
    let gone = |name: &str| format!("pitwall couldn't match this Session to a {name} session");
    let scripted = matches!(
        app,
        TerminalApp::Iterm2 { .. } | TerminalApp::AppleTerminal | TerminalApp::Ghostty
    );
    match (app, why) {
        (_, Why::NoAnswer) if cfg!(target_os = "macos") && scripted => {
            let allow = setup_hint(app, Why::Denied)?;
            Some(format!("{silent}. If macOS asked you, {allow}"))
        }
        (_, Why::NoAnswer) => Some(silent.into()),
        (TerminalApp::Kitty { .. }, Why::ToolMissing) => Some("put `kitten` on your PATH".into()),
        (TerminalApp::Kitty { listen_on: Some(_), .. }, _) => Some(
            "kitty refused the request; check `allow_remote_control yes` and that the window still exists"
                .into(),
        ),
        (TerminalApp::Kitty { .. }, _) => Some(
            "set `allow_remote_control yes` and `listen_on unix:/tmp/kitty` in kitty.conf, then restart kitty".into(),
        ),
        (TerminalApp::Iterm2 { .. }, Why::Denied) => Some(automation("iTerm2")),
        (TerminalApp::Iterm2 { .. }, _) => Some(gone("iTerm2")),
        (TerminalApp::AppleTerminal, Why::Denied) => Some(automation("Terminal")),
        (TerminalApp::AppleTerminal, _) => Some(gone("Terminal")),
        (TerminalApp::Ghostty, Why::Denied) if cfg!(target_os = "macos") => {
            Some(automation("Ghostty"))
        }
        (TerminalApp::WezTerm { .. }, Why::ToolMissing) => {
            Some("put `wezterm` on your PATH".into())
        }
        (TerminalApp::WezTerm { .. }, _) => Some(gone("WezTerm")),
        (TerminalApp::Rex { .. }, Why::ToolMissing) => Some("put `rex` on your PATH".into()),
        (TerminalApp::Rex { .. }, _) => Some(gone("Rex")),
        (TerminalApp::Konsole { .. }, Why::ToolMissing) => Some("install `qdbus`".into()),
        (TerminalApp::Konsole { .. }, _) => Some(
            "Konsole did not answer over D-Bus for this Session; its service may be stale".into(),
        ),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    #[test]
    fn an_editor_brought_forward_says_its_window_is_unknown() {
        let cursor = TerminalApp::VsCode {
            fork: "cursor".into(),
        };
        let editor = app_hint(&cursor, Why::NotFound).expect("an editor hint");
        assert!(editor.contains("which cursor window"), "{editor}");
        let ide = app_hint(&TerminalApp::JetBrains, Why::NotFound).expect("a JetBrains hint");
        assert!(ide.contains("JetBrains IDE window"), "{ide}");
        assert!(!hint(&cursor, Why::NotFound, || None).is_some_and(|h| h.contains("window holds")));
        let rex = TerminalApp::Rex { block: "b1".into() };
        assert_eq!(
            app_hint(&rex, Why::NotFound),
            setup_hint(&rex, Why::NotFound)
        );
    }

    #[test]
    fn a_jump_that_failed_says_only_what_would_help() {
        let iterm2 = TerminalApp::Iterm2 {
            session_id: "w0t0p0:ABC".into(),
        };
        let konsole = TerminalApp::Konsole {
            service: "org.kde.konsole-1".into(),
            session: "/Sessions/1".into(),
            window: None,
        };
        let rex = TerminalApp::Rex { block: "b1".into() };
        let kitty = |listen_on: Option<&str>| TerminalApp::Kitty {
            window: 1,
            listen_on: listen_on.map(str::to_owned),
        };
        let (shut, open) = (kitty(None), kitty(Some("unix:/tmp/kitty-1")));
        for (app, raise_failure, installed, why) in [
            (&konsole, None, "", Why::ToolMissing),
            (&konsole, None, "qdbus6", Why::NotFound),
            (&iterm2, Some(Why::Denied), "osascript", Why::Denied),
            (&iterm2, None, "osascript", Why::NotFound),
            (&shut, None, "", Why::Denied),
            (&open, None, "", Why::ToolMissing),
            (&open, None, "kitten", Why::Denied),
            (&rex, None, "rex", Why::NotFound),
        ] {
            let found = why_stopped(app, raise_failure, |tool| tool == installed);
            assert_eq!(found, why, "{app:?}");
        }
        for (app, why, says, never) in [
            (&konsole, Why::ToolMissing, "install `qdbus`", "stale"),
            (&konsole, Why::NotFound, "did not answer", "install"),
            (&iterm2, Why::Denied, "Automation", "couldn't match"),
            (&iterm2, Why::NotFound, "couldn't match", "Automation"),
            (&shut, Why::Denied, "listen_on", "refused"),
            (&open, Why::ToolMissing, "kitten", "listen_on"),
            (&open, Why::Denied, "refused", "listen_on"),
            (&rex, Why::NotFound, "couldn't match", "PATH"),
        ] {
            let hint = setup_hint(app, why).unwrap();
            assert!(hint.contains(says) && !hint.contains(never), "{hint}");
        }
        for app in [&rex, &TerminalApp::Ghostty] {
            let hint = setup_hint(app, Why::NoAnswer).unwrap();
            assert!(hint.contains("did not answer in time"), "{hint}");
        }
    }

    #[test]
    fn the_raiser_hint_is_a_last_resort_on_linux_only() {
        let out = hint(&TerminalApp::Warp, Why::NotFound, || Some("x".into()));
        assert_eq!(out.is_some(), cfg!(target_os = "linux"));
        let kitty = TerminalApp::Kitty {
            window: 1,
            listen_on: None,
        };
        assert_eq!(
            hint(&kitty, Why::Denied, || None),
            setup_hint(&kitty, Why::Denied)
        );
    }

    #[test]
    fn location_names_the_mux_pane_app_and_tty() {
        let target = TerminalRef {
            app: TerminalApp::Ghostty,
            mux: Some(Mux::Tmux {
                socket: PathBuf::from("/tmp/tmux-501/default"),
                pane: "%3".into(),
            }),
            tty: Some("/dev/ttys004".into()),
        };
        assert_eq!(
            location(&target),
            "tmux pane %3 (/tmp/tmux-501/default) in Ghostty (/dev/ttys004)"
        );
    }
}

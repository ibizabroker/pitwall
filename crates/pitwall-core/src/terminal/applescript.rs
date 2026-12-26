use super::{Attempt, Cmd, JumpLevel, Why};
use crate::snapshot::{TerminalApp, TerminalRef};

pub fn jump(target: &TerminalRef, attempt: &Attempt) -> Option<JumpLevel> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    let tty = target.tty.as_deref().unwrap_or_default();
    let (cmd, level) = match &target.app {
        TerminalApp::Iterm2 { session_id } => (iterm2(session_id, tty), JumpLevel::Pane),
        TerminalApp::Ghostty if !tty.is_empty() => (ghostty(tty), JumpLevel::Pane),
        TerminalApp::AppleTerminal if !tty.is_empty() => (apple_terminal(tty), JumpLevel::Tab),
        _ => return None,
    };
    (cmd.run(attempt)? == FOUND).then_some(level)
}

pub fn activate(app: &TerminalApp, attempt: &Attempt) -> Result<JumpLevel, Why> {
    let cmd = activate_cmd(bundle_id(app).ok_or(Why::NotFound)?);
    match cmd.run(attempt) {
        Some(out) if out == FOUND => Ok(JumpLevel::App),
        Some(_) => Err(Why::NotFound),
        None => Err(Why::Denied),
    }
}

pub fn show_rex_session(session: &str, attempt: &Attempt) -> bool {
    rex_show(session).run(attempt).as_deref() == Some(FOUND)
}

const FOUND: &str = "found";

pub fn bundle_id(app: &TerminalApp) -> Option<&'static str> {
    Some(match app {
        TerminalApp::Rex { .. } => "com.superlogical.rex",
        TerminalApp::Iterm2 { .. } => "com.googlecode.iterm2",
        TerminalApp::Ghostty => "com.mitchellh.ghostty",
        TerminalApp::WezTerm { .. } => "com.github.wez.wezterm",
        TerminalApp::Kitty { .. } => "net.kovidgoyal.kitty",
        TerminalApp::AppleTerminal => "com.apple.Terminal",
        TerminalApp::Alacritty { .. } => "org.alacritty",
        TerminalApp::Warp => "dev.warp.Warp-Stable",
        TerminalApp::VsCode { fork } => match fork.as_str() {
            "code" => "com.microsoft.VSCode",
            "code-insiders" => "com.microsoft.VSCodeInsiders",
            "cursor" => "com.todesktop.230313mzl4w4u92",
            "windsurf" => "com.exafunction.windsurf",
            _ => return None,
        },
        _ => return None,
    })
}

fn osascript(lines: &[&str], argv: &[&str]) -> Cmd {
    let mut args = Vec::new();
    for line in lines {
        args.extend(["-e".to_owned(), (*line).to_owned()]);
    }
    args.push("--".to_owned());
    args.extend(argv.iter().map(|a| (*a).to_owned()));
    Cmd {
        asks_user: true,
        ..Cmd::new("osascript", args)
    }
}

pub fn activate_cmd(bundle: &str) -> Cmd {
    osascript(
        &[
            "on run argv",
            "set bundleId to item 1 of argv",
            "if application id bundleId is not running then return \"missing\"",
            "tell application id bundleId to activate",
            "return \"found\"",
            "end run",
        ],
        &[bundle],
    )
}

pub fn iterm2(session_id: &str, tty: &str) -> Cmd {
    let unique = session_id.rsplit(':').next().unwrap_or_default();
    osascript(
        &[
            "on run argv",
            "set wantedId to item 1 of argv",
            "set wantedTty to item 2 of argv",
            "if application id \"com.googlecode.iterm2\" is not running then return \"missing\"",
            "tell application id \"com.googlecode.iterm2\"",
            "repeat with w in windows",
            "repeat with t in tabs of w",
            "repeat with s in sessions of t",
            "if (wantedId is not \"\" and unique id of s is wantedId) or (wantedTty is not \"\" and tty of s is wantedTty) then",
            "select w",
            "tell t to select",
            "tell s to select",
            "activate",
            "return \"found\"",
            "end if",
            "end repeat",
            "end repeat",
            "end repeat",
            "end tell",
            "return \"missing\"",
            "end run",
        ],
        &[unique, tty],
    )
}

pub fn ghostty(tty: &str) -> Cmd {
    osascript(
        &[
            "on run argv",
            "set wantedTty to item 1 of argv",
            "if application id \"com.mitchellh.ghostty\" is not running then return \"missing\"",
            "tell application id \"com.mitchellh.ghostty\"",
            "repeat with t in terminals",
            "if tty of t is wantedTty then",
            "focus t",
            "activate",
            "return \"found\"",
            "end if",
            "end repeat",
            "end tell",
            "return \"missing\"",
            "end run",
        ],
        &[tty],
    )
}

pub fn rex_show(session: &str) -> Cmd {
    let uuid = session.rsplit(':').next().unwrap_or_default();
    osascript(
        &[
            "on run argv",
            "set wantedId to item 1 of argv",
            "if wantedId is \"\" then return \"missing\"",
            "if application id \"com.superlogical.rex\" is not running then return \"missing\"",
            "tell application id \"com.superlogical.rex\"",
            "repeat with s in sessions",
            "if id of s contains wantedId then",
            "show s",
            "return \"found\"",
            "end if",
            "end repeat",
            "end tell",
            "return \"missing\"",
            "end run",
        ],
        &[uuid],
    )
}

pub fn apple_terminal(tty: &str) -> Cmd {
    osascript(
        &[
            "on run argv",
            "set wantedTty to item 1 of argv",
            "if application id \"com.apple.Terminal\" is not running then return \"missing\"",
            "tell application id \"com.apple.Terminal\"",
            "repeat with w in windows",
            "repeat with t in tabs of w",
            "if tty of t is wantedTty then",
            "set selected of t to true",
            "set index of w to 1",
            "activate",
            "return \"found\"",
            "end if",
            "end repeat",
            "end repeat",
            "end tell",
            "return \"missing\"",
            "end run",
        ],
        &[tty],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn argv(cmd: &Cmd) -> Vec<&str> {
        let script_args = cmd.args.iter().filter(|a| *a == "-e").count() * 2;
        assert_eq!(cmd.args[script_args], "--");
        cmd.args[script_args + 1..]
            .iter()
            .map(String::as_str)
            .collect()
    }

    fn script(cmd: &Cmd) -> String {
        cmd.args
            .chunks(2)
            .filter(|pair| pair[0] == "-e")
            .map(|pair| pair[1].as_str())
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn values_are_passed_as_arguments_not_spliced_into_the_script() {
        let hostile = "\" & (do shell script \"id\") & \"";
        assert_eq!(argv(&iterm2("w0t0p0:-ereturn 5", "")), ["-ereturn 5", ""]);
        for cmd in [
            ghostty(hostile),
            apple_terminal(hostile),
            iterm2(hostile, hostile),
        ] {
            assert!(!script(&cmd).contains(hostile));
            assert!(argv(&cmd).contains(&hostile));
        }
    }

    #[test]
    fn scripts_never_launch_a_closed_app() {
        for cmd in [
            ghostty("/dev/ttys1"),
            apple_terminal("/dev/ttys1"),
            iterm2("", "/dev/ttys1"),
            rex_show("session:0a1b"),
            activate_cmd("com.apple.Terminal"),
        ] {
            assert!(script(&cmd).contains("is not running then return"));
        }
    }
}

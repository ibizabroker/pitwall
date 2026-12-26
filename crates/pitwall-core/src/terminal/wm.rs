use super::{Attempt, Cmd, JumpLevel};
use crate::snapshot::{TerminalApp, TerminalRef};

pub fn jump(target: &TerminalRef, attempt: &Attempt) -> Option<JumpLevel> {
    if !cfg!(target_os = "linux") {
        return None;
    }
    let display = Display::current()?;
    let (attempts, level) = raise(display, &target.app)?;
    let mut attempts = attempts.iter();
    attempts.find_map(|cmd| cmd.run(attempt)).map(|_| level)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Display {
    Sway,
    Hyprland,
    X11,
}

impl Display {
    pub fn current() -> Option<Self> {
        let set = |name| std::env::var_os(name).is_some_and(|v| !v.is_empty());
        if set("SWAYSOCK") {
            Some(Self::Sway)
        } else if set("HYPRLAND_INSTANCE_SIGNATURE") {
            Some(Self::Hyprland)
        } else if set("DISPLAY") && !set("WAYLAND_DISPLAY") {
            Some(Self::X11)
        } else {
            None
        }
    }
}

enum Class {
    Contains(&'static str),
    Exact {
        regexes: &'static [&'static str],
        wmctrl: &'static [&'static str],
    },
}

impl Class {
    fn regex(&self) -> String {
        match self {
            Self::Contains(name) => format!("(?i).*{name}.*"),
            Self::Exact { regexes, .. } => format!("(?i)^(?:{})$", regexes.join("|")),
        }
    }

    fn wmctrl(&self) -> Vec<&'static str> {
        match self {
            Self::Contains(name) => vec![name],
            Self::Exact { wmctrl, .. } => wmctrl.to_vec(),
        }
    }
}

const STABLE: Class = Class::Exact {
    regexes: &[
        "com[.]microsoft[.]vscode",
        "code(?:-url-handler)?",
        "code_code",
        "code-oss",
    ],
    wmctrl: &["vscode.com.microsoft", "code.Code", "code_code", "code-oss"],
};

const INSIDERS: Class = Class::Exact {
    regexes: &[
        "com[.]microsoft[.]vscodeinsiders",
        "code(?: - |-)insiders(?:-url-handler)?",
        "code-insiders_code-insiders",
    ],
    wmctrl: &["vscodeinsiders", "code-insiders", "Code - Insiders"],
};

fn window_class(app: &TerminalApp) -> Option<Class> {
    use Class::Contains;
    Some(match app {
        TerminalApp::Ghostty => Contains("ghostty"),
        TerminalApp::WezTerm { .. } => Contains("wezterm"),
        TerminalApp::Kitty { .. } => Contains("kitty"),
        TerminalApp::Konsole { .. } => Contains("konsole"),
        TerminalApp::Alacritty { .. } => Contains("alacritty"),
        TerminalApp::Warp => Contains("warp"),
        TerminalApp::GnomeTerminal => Contains("gnome-terminal"),
        TerminalApp::JetBrains => Contains("jetbrains"),
        TerminalApp::VsCode { fork } => match fork.as_str() {
            "code" => STABLE,
            "code-insiders" => INSIDERS,
            "cursor" => Contains("cursor"),
            "windsurf" => Contains("windsurf"),
            _ => return None,
        },
        _ => return None,
    })
}

pub fn hint(
    app: &TerminalApp,
    display: Option<Display>,
    has: impl Fn(&str) -> bool,
) -> Option<String> {
    window_class(app)?;
    let tool = match display {
        Some(Display::Sway) => "swaymsg",
        Some(Display::Hyprland) => "hyprctl",
        Some(Display::X11) => "wmctrl",
        None => {
            return Some("only X11 with `wmctrl`, sway and Hyprland can raise windows".into());
        }
    };
    (!has(tool)).then(|| format!("install `{tool}` so pitwall can raise windows"))
}

pub fn raise(display: Display, app: &TerminalApp) -> Option<(Vec<Cmd>, JumpLevel)> {
    if let (
        Display::X11,
        TerminalApp::Alacritty {
            window_id: Some(id),
        },
    ) = (display, app)
    {
        let cmd = Cmd::new("wmctrl", ["-i".into(), "-a".into(), format!("0x{id:08x}")]);
        return Some((vec![cmd], JumpLevel::Window));
    }
    let class = window_class(app)?;
    let attempts = match display {
        Display::Sway => ["app_id", "class"]
            .map(|key| Cmd::new("swaymsg", [format!("[{key}=\"{}\"] focus", class.regex())]))
            .to_vec(),
        Display::Hyprland => vec![Cmd::new(
            "hyprctl",
            [
                "dispatch".into(),
                "focuswindow".into(),
                format!("class:{}", class.regex()),
            ],
        )],
        Display::X11 => class
            .wmctrl()
            .into_iter()
            .map(|name| Cmd::new("wmctrl", ["-x", "-a", name]))
            .collect(),
    };
    Some((attempts, JumpLevel::App))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(cmd: &Cmd) -> Vec<&str> {
        cmd.args.iter().map(String::as_str).collect()
    }

    #[test]
    fn alacritty_on_x11_raises_its_own_window() {
        let app = TerminalApp::Alacritty {
            window_id: Some(94_371_842),
        };
        let (cmds, level) = raise(Display::X11, &app).unwrap();
        assert_eq!(cmds[0].program, "wmctrl");
        assert_eq!(args(&cmds[0]), ["-i", "-a", "0x05a00002"]);
        assert_eq!(level, JumpLevel::Window);
    }

    #[test]
    fn compositors_raise_by_app_class() {
        let kitty = TerminalApp::Kitty {
            window: 1,
            listen_on: None,
        };
        let (sway, _) = raise(Display::Sway, &kitty).unwrap();
        assert_eq!(args(&sway[0]), ["[app_id=\"(?i).*kitty.*\"] focus"]);
        assert_eq!(args(&sway[1]), ["[class=\"(?i).*kitty.*\"] focus"]);
        let (hypr, level) = raise(Display::Hyprland, &kitty).unwrap();
        assert_eq!(
            args(&hypr[0]),
            ["dispatch", "focuswindow", "class:(?i).*kitty.*"]
        );
        assert_eq!(level, JumpLevel::App);
        let (x11, _) = raise(Display::X11, &TerminalApp::GnomeTerminal).unwrap();
        assert_eq!(args(&x11[0]), ["-x", "-a", "gnome-terminal"]);
    }

    fn editor(fork: &str) -> TerminalApp {
        TerminalApp::VsCode { fork: fork.into() }
    }

    fn wmctrl_picks(app: &TerminalApp, class: &str) -> bool {
        let (cmds, _) = raise(Display::X11, app).unwrap();
        cmds.iter()
            .any(|c| class.to_lowercase().contains(&c.args[2].to_lowercase()))
    }

    #[test]
    fn wmctrl_finds_each_editor_by_its_real_x11_class_only() {
        let insiders = [
            "com.microsoft.vscodeinsiders.com.microsoft.VSCodeInsiders",
            "code-insiders.code-insiders",
            "code - insiders.Code - Insiders",
        ];
        let stable = [
            "com.microsoft.vscode.com.microsoft.VSCode",
            "code.Code",
            "code_code.code_code",
        ];
        for class in insiders {
            assert!(wmctrl_picks(&editor("code-insiders"), class), "{class}");
            assert!(!wmctrl_picks(&editor("code"), class), "{class}");
        }
        for class in stable {
            assert!(wmctrl_picks(&editor("code"), class), "{class}");
            assert!(!wmctrl_picks(&editor("code-insiders"), class), "{class}");
        }
        let (cmds, _) = raise(Display::X11, &editor("code-insiders")).unwrap();
        assert_eq!(cmds[0].program, "wmctrl");
        assert_eq!(args(&cmds[0])[..2], ["-x", "-a"]);
    }

    #[test]
    fn the_raiser_hint_names_the_tool_for_the_display_in_use() {
        let kitty = TerminalApp::Kitty {
            window: 1,
            listen_on: None,
        };
        let none = |_: &str| false;
        let x11 = hint(&kitty, Some(Display::X11), none).unwrap();
        assert!(x11.contains("install `wmctrl`"), "{x11}");
        let sway = hint(&kitty, Some(Display::Sway), none).unwrap();
        assert!(sway.contains("swaymsg"), "{sway}");
        assert_eq!(hint(&kitty, Some(Display::X11), |t| t == "wmctrl"), None);
        assert!(hint(&kitty, Some(Display::X11), |t| t == "swaymsg").is_some());
        assert!(hint(&kitty, None, none).is_some());
        assert_eq!(hint(&TerminalApp::Unknown, None, none), None);
    }
}

use pitwall_core::snapshot::{Mux, Os, Session, TerminalApp, TerminalRef};
use pitwall_core::terminal::{applescript, wm};

use crate::tui::screens::words;
use crate::tui::ui::text;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reach {
    Pane,
    Tab,
    App,
    Nowhere,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Way {
    pub button: Option<String>,
    pub note: String,
}

pub struct Viewer {
    os: Os,
    display: Option<wm::Display>,
    zellij: Option<String>,
    screen: Option<String>,
    has: fn(&str) -> bool,
}

impl Viewer {
    pub fn current(os: Os) -> Self {
        Self {
            os,
            display: wm::Display::current(),
            zellij: std::env::var("ZELLIJ_SESSION_NAME").ok(),
            screen: std::env::var("STY").ok(),
            has: |tool| {
                let path = std::env::var_os("PATH").unwrap_or_default();
                std::env::split_paths(&path).any(|dir| dir.join(tool).is_file())
            },
        }
    }

    fn reach(&self, target: &TerminalRef) -> Reach {
        match &target.mux {
            Some(Mux::Zellij { session, .. }) if self.zellij.as_ref() == Some(session) => {
                return Reach::Pane;
            }
            Some(Mux::Screen { sty, .. }) if self.screen.as_ref() == Some(sty) => {
                return Reach::Tab;
            }
            _ => {}
        }
        let mac = self.os == Os::Macos;
        let tmux = matches!(target.mux, Some(Mux::Tmux { .. }));
        let tty = target.tty.is_some() && (tmux || target.mux.is_none());
        match &target.app {
            TerminalApp::Unknown if tmux => Reach::Pane,
            TerminalApp::Rex { .. } if (self.has)("rex") => Reach::Pane,
            TerminalApp::WezTerm { .. } if (self.has)("wezterm") => Reach::Pane,
            TerminalApp::Kitty {
                listen_on: Some(_), ..
            } if (self.has)("kitten") => Reach::Pane,
            TerminalApp::Konsole { .. } if (self.has)("qdbus") || (self.has)("qdbus6") => {
                Reach::Tab
            }
            TerminalApp::Iterm2 { session_id } if mac && (tty || !session_id.is_empty()) => {
                Reach::Pane
            }
            TerminalApp::Ghostty if mac && tty => Reach::Pane,
            TerminalApp::AppleTerminal if mac && tty => Reach::Tab,
            app if self.raises(app) => Reach::App,
            _ => Reach::Nowhere,
        }
    }

    fn raises(&self, app: &TerminalApp) -> bool {
        if self.os == Os::Macos {
            return applescript::bundle_id(app).is_some();
        }
        self.display.is_some_and(|display| {
            wm::raise(display, app).is_some() && wm::hint(app, self.display, self.has).is_none()
        })
    }
}

pub fn way(session: &Session, viewer: &Viewer, waiting: bool) -> Way {
    let Some(target) = &session.terminal else {
        return Way {
            button: None,
            note: format!(
                "pitwall can't tell which terminal it runs in. Look for the one open in the {} folder.",
                short_folder(session)
            ),
        };
    };
    let name = words::terminal_name(target).unwrap_or("its terminal");
    let answer = if waiting { " You answer there." } else { "" };
    let note = match viewer.reach(target) {
        Reach::Pane => format!("Opens the terminal pane it runs in.{answer}"),
        Reach::Tab => format!("Opens the terminal tab it runs in.{answer}"),
        Reach::App => format!(
            "Brings {name} to the front. Then look for the tab open in the {} folder.",
            short_folder(session)
        ),
        Reach::Nowhere => {
            return Way {
                button: Some("Show where it is".into()),
                note: format!(
                    "pitwall can't bring {name} to the front, but it can say where to look."
                ),
            };
        }
    };
    Way {
        button: Some(format!("Go to it in {name}")),
        note,
    }
}

fn short_folder(session: &Session) -> String {
    let name = session.cwd.file_name().unwrap_or(session.cwd.as_os_str());
    text::fit(&name.to_string_lossy(), 40).into_owned()
}

pub fn folder(session: &Session) -> String {
    let path = session.cwd.display().to_string();
    let home = std::env::var("HOME").unwrap_or_default();
    match path.strip_prefix(&home) {
        Some("") if !home.is_empty() => "your home folder".into(),
        Some(rest) if !home.is_empty() && rest.starts_with('/') => format!("~{rest}"),
        _ => path,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::screens::testing::fixture;

    fn viewer(os: Os) -> Viewer {
        Viewer {
            os,
            display: None,
            zellij: None,
            screen: None,
            has: |tool| tool != "wmctrl",
        }
    }

    fn way_to(app: TerminalApp, mux: Option<Mux>, os: Os) -> Way {
        let mut session = fixture().sessions[0].clone();
        session.terminal = Some(TerminalRef {
            app,
            mux,
            tty: Some("/dev/ttys004".into()),
        });
        way(&session, &viewer(os), true)
    }

    #[test]
    fn the_button_and_the_note_promise_only_what_a_click_can_reach() {
        let rex = || TerminalApp::Rex { block: "b".into() };
        let kitty = |listen_on| TerminalApp::Kitty {
            window: 3,
            listen_on,
        };
        let open_kitty = || kitty(Some("unix:/tmp/kitty".into()));
        let tmux = Mux::Tmux {
            socket: "/tmp/t".into(),
            pane: "%4".into(),
        };
        let screen = Mux::Screen {
            sty: "9.main".into(),
            window: 1,
        };
        let (pane, front, no) = (
            "Opens the terminal pane it runs in. You answer there.",
            "to the front. Then look for the tab open in the shop folder.",
            "pitwall can't bring ",
        );
        let lost = "Show where it is";
        for (app, mux, os, button, says) in [
            (rex(), None, Os::Macos, "Go to it in Rex", pane),
            (
                TerminalApp::Warp,
                None,
                Os::Macos,
                "Go to it in Warp",
                front,
            ),
            (
                TerminalApp::Unknown,
                Some(tmux),
                Os::Linux,
                "Go to it in tmux",
                pane,
            ),
            (
                TerminalApp::Ghostty,
                Some(screen),
                Os::Macos,
                "Go to it in Ghostty",
                front,
            ),
            (open_kitty(), None, Os::Linux, "Go to it in kitty", pane),
            (kitty(None), None, Os::Linux, lost, no),
            (TerminalApp::JetBrains, None, Os::Macos, lost, no),
            (TerminalApp::GnomeTerminal, None, Os::Linux, lost, no),
            (TerminalApp::Ghostty, None, Os::Linux, lost, no),
        ] {
            let way = way_to(app.clone(), mux, os);
            assert_eq!(way.button.as_deref(), Some(button), "{app:?}");
            assert!(way.note.contains(says), "{app:?}: {}", way.note);
        }
    }

    #[test]
    fn a_tool_or_a_shared_multiplexer_brings_the_terminal_closer() {
        let mut session = fixture().sessions[0].clone();
        session.terminal.as_mut().unwrap().app = TerminalApp::Kitty {
            window: 3,
            listen_on: None,
        };
        let mut x11 = viewer(Os::Linux);
        x11.display = Some(wm::Display::X11);
        let without = way(&session, &x11, false);
        assert!(without.note.starts_with("pitwall can't bring"));
        x11.has = |_| true;
        let with = way(&session, &x11, false);
        assert!(with.note.starts_with("Brings kitty to the front."));
        session.terminal.as_mut().unwrap().mux = Some(Mux::Zellij {
            session: "main".into(),
            pane: 2,
        });
        x11.zellij = Some("main".into());
        let beside = way(&session, &x11, false);
        assert!(beside.note.starts_with("Opens the terminal pane"));
    }

    #[test]
    fn an_unknown_terminal_gets_no_button_but_a_folder_to_look_for() {
        let mut session = fixture().sessions[0].clone();
        session.terminal = None;
        let way = way(&session, &viewer(Os::Macos), true);
        assert_eq!(way.button, None);
        assert!(way.note.contains("the shop folder"), "{}", way.note);
    }
}

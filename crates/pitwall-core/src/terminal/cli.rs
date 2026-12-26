use super::{Attempt, Cmd, JumpLevel};
use crate::snapshot::{TerminalApp, TerminalRef};

pub fn jump(target: &TerminalRef, attempt: &Attempt) -> Option<JumpLevel> {
    match &target.app {
        TerminalApp::Rex { block } => rex_focus(block).run(attempt).map(|_| JumpLevel::Pane),
        TerminalApp::WezTerm { pane } => wezterm_activate(*pane)
            .run(attempt)
            .map(|_| JumpLevel::Pane),
        TerminalApp::Kitty { window, listen_on } => kitty_focus(*window, listen_on.as_deref()?)
            .run(attempt)
            .map(|_| JumpLevel::Pane),
        TerminalApp::Konsole {
            service,
            session,
            window,
        } => konsole(service, session, window.as_deref(), attempt),
        _ => None,
    }
}

pub fn rex_focus(block: &str) -> Cmd {
    Cmd::new("rex", ["block", "focus", "-s", block, block])
}

pub fn rex_session(block: &str, attempt: &Attempt) -> Option<String> {
    let session = Cmd::new("rex", ["session", "inspect", block, "--json"]).run(attempt)?;
    let session: serde_json::Value = serde_json::from_str(&session).ok()?;
    Some(session["session_id"].as_str()?.to_owned())
}

pub fn wezterm_activate(pane: u64) -> Cmd {
    Cmd::new(
        "wezterm",
        [
            "cli".into(),
            "activate-pane".into(),
            "--pane-id".into(),
            pane.to_string(),
        ],
    )
}

pub fn kitty_focus(window: u64, socket: &str) -> Cmd {
    let window = format!("id:{window}");
    let args = ["@", "--to", socket, "focus-window", "--match", &window];
    Cmd::new("kitten", args)
}

const QDBUS: [&str; 2] = ["qdbus", "qdbus6"];

fn konsole(
    service: &str,
    session: &str,
    window: Option<&str>,
    attempt: &Attempt,
) -> Option<JumpLevel> {
    let id = konsole_session_id(session)?;
    if !is_dbus_name(service) {
        return None;
    }
    QDBUS.iter().find_map(|qdbus| {
        let list = || Cmd::new(qdbus, [service]).run(attempt);
        let select = |window: &str| {
            konsole_select(qdbus, service, window, id)
                .run(attempt)
                .is_some()
        };
        konsole_switch(window, list, select).then_some(JumpLevel::Tab)
    })
}

fn konsole_switch(
    window: Option<&str>,
    list_objects: impl FnOnce() -> Option<String>,
    select: impl Fn(&str) -> bool,
) -> bool {
    let named = window.filter(|w| is_konsole_window(w));
    let first = named.is_some_and(&select);
    let objects = list_objects().unwrap_or_default();
    let others = konsole_windows(&objects).filter(|w| Some(*w) != named);
    others.filter(|w| select(w)).count() > 0 || first
}

fn is_konsole_window(path: &str) -> bool {
    path.strip_prefix("/Windows/")
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

fn is_dbus_name(name: &str) -> bool {
    let unique = name.strip_prefix(':');
    let elements: Vec<&str> = unique.unwrap_or(name).split('.').collect();
    let valid = |e: &&str| {
        let first = e.bytes().next();
        first.is_some_and(|b| unique.is_some() || !b.is_ascii_digit() && b != b'-')
            && e.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    };
    name.len() <= 255 && elements.len() >= 2 && elements.iter().all(valid)
}

fn konsole_session_id(session: &str) -> Option<u32> {
    session.rsplit('/').next()?.parse().ok()
}

fn konsole_windows(objects: &str) -> impl Iterator<Item = &str> {
    objects
        .lines()
        .map(str::trim)
        .filter(|path| is_konsole_window(path))
}

pub fn konsole_select(qdbus: &str, service: &str, window: &str, session: u32) -> Cmd {
    Cmd::new(
        qdbus,
        [
            service.into(),
            window.into(),
            "setCurrentSession".into(),
            session.to_string(),
        ],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(cmd: &Cmd) -> Vec<&str> {
        cmd.args.iter().map(String::as_str).collect()
    }

    #[test]
    fn each_tool_is_asked_for_the_pane_by_its_id() {
        let rex = rex_focus("block:01ab");
        assert_eq!(rex.program, "rex");
        assert_eq!(
            args(&rex),
            ["block", "focus", "-s", "block:01ab", "block:01ab"]
        );
        assert_eq!(
            args(&wezterm_activate(12)),
            ["cli", "activate-pane", "--pane-id", "12"]
        );
        let socket = "unix:/tmp/kitty-77";
        assert_eq!(
            args(&kitty_focus(3, socket)),
            ["@", "--to", socket, "focus-window", "--match", "id:3"]
        );
    }

    #[test]
    fn konsole_targets_each_window_with_the_session_number() {
        assert_eq!(konsole_session_id("/Sessions/7"), Some(7));
        let objects =
            "/\n/MainApplication\n/Sessions/7\n/Windows\n/Windows/1\n/Windows/2\n/Windows/1/x\n";
        assert_eq!(
            konsole_windows(objects).collect::<Vec<_>>(),
            ["/Windows/1", "/Windows/2"]
        );
        assert_eq!(
            args(&konsole_select(
                "qdbus",
                "org.kde.konsole-4242",
                "/Windows/2",
                7
            )),
            [
                "org.kde.konsole-4242",
                "/Windows/2",
                "setCurrentSession",
                "7"
            ]
        );
    }

    #[test]
    fn konsole_selects_the_named_window_first_then_every_other() {
        let list = || Some("/Windows/4\n/Windows/2\n/Windows/5".into());
        let picked = std::cell::RefCell::new(Vec::new());
        let select = |w: &str| {
            picked.borrow_mut().push(w.to_owned());
            w == "/Windows/2"
        };
        assert!(konsole_switch(Some("/Windows/2"), list, select));
        assert!(konsole_switch(Some("/Windows/2\n/Windows/9"), list, select));
        let tried = ["/Windows/2", "/Windows/4", "/Windows/5"];
        let listed = ["/Windows/4", "/Windows/2", "/Windows/5"];
        assert_eq!(*picked.borrow(), [&tried[..], &listed[..]].concat());
        assert!(!konsole_switch(Some("/Windows/2"), || None, |_| false));
    }

    #[test]
    fn konsole_service_must_be_a_dbus_name() {
        for good in [":1.42", "org.kde.konsole-4242", "org.kde.konsole"] {
            assert!(is_dbus_name(good), "{good}");
        }
        for bad in [
            "", "konsole", "-h.x", ":1.", "org..kde", "9org.kde", "a.b c", "a.b\nc",
        ] {
            assert!(!is_dbus_name(bad), "{bad}");
        }
    }
}

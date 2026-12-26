use std::path::Path;

use super::{Attempt, Cmd, JumpLevel, ViewerEnv};
use crate::snapshot::Mux;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Client {
    pub pid: u32,
    pub tty: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MuxFocus {
    Viewer(JumpLevel),
    Selected { client: Option<Client> },
    Failed,
}

pub fn focus(mux: &Mux, viewer: &ViewerEnv, attempt: &Attempt) -> MuxFocus {
    match mux {
        Mux::Tmux { socket, pane } => tmux(socket, pane, viewer, attempt),
        Mux::Zellij { session, pane } => {
            if zellij_focus(session, *pane).run(attempt).is_none() {
                MuxFocus::Failed
            } else if viewer.env.zellij_session_name.as_deref() == Some(session) {
                MuxFocus::Viewer(JumpLevel::Pane)
            } else {
                MuxFocus::Selected { client: None }
            }
        }
        Mux::Screen { sty, window } => {
            if screen_select(sty, *window).run(attempt).is_none() {
                MuxFocus::Failed
            } else if viewer.env.sty.as_deref() == Some(sty) {
                MuxFocus::Viewer(JumpLevel::Tab)
            } else {
                MuxFocus::Selected { client: None }
            }
        }
        Mux::Unknown => MuxFocus::Failed,
    }
}

pub fn attach_hint(mux: &Mux) -> String {
    match mux {
        Mux::Tmux { socket, pane } => {
            format!(
                "attach with `tmux -S {} attach -t {pane}`",
                socket.display()
            )
        }
        Mux::Zellij { session, .. } => format!("attach with `zellij attach {session}`"),
        Mux::Screen { sty, .. } => format!("attach with `screen -r {sty}`"),
        Mux::Unknown => "attach to its multiplexer session".into(),
    }
}

fn tmux(socket: &Path, pane: &str, viewer: &ViewerEnv, attempt: &Attempt) -> MuxFocus {
    if let Some(viewer_pane) = viewer_tmux_pane(socket, viewer) {
        let clients = tmux_clients(socket, None).run(attempt).unwrap_or_default();
        let own = parse_clients(&clients)
            .into_iter()
            .find(|c| c.pane == viewer_pane);
        if let Some(own) = own {
            return match tmux_switch(socket, &own.client.tty, pane).run(attempt) {
                Some(_) => MuxFocus::Viewer(JumpLevel::Pane),
                None => MuxFocus::Failed,
            };
        }
    }
    if tmux_select(socket, pane).run(attempt).is_none() {
        return MuxFocus::Failed;
    }
    let clients = tmux_clients(socket, Some(pane))
        .run(attempt)
        .unwrap_or_default();
    let client = parse_clients(&clients)
        .into_iter()
        .max_by_key(|c| c.activity)
        .map(|c| c.client);
    MuxFocus::Selected { client }
}

fn viewer_tmux_pane<'a>(socket: &Path, viewer: &'a ViewerEnv) -> Option<&'a str> {
    let viewer_socket = viewer.env.tmux.as_deref()?.split(',').next()?;
    (Path::new(viewer_socket) == socket)
        .then_some(viewer.env.tmux_pane.as_deref())
        .flatten()
}

fn tmux_base(socket: &Path) -> Vec<String> {
    vec!["-S".into(), socket.to_string_lossy().into_owned()]
}

const CLIENT_FORMAT: &str = "#{client_activity} #{client_pid} #{pane_id} #{client_tty}";

pub fn tmux_clients(socket: &Path, pane: Option<&str>) -> Cmd {
    let mut args = tmux_base(socket);
    args.extend(["list-clients".into(), "-F".into(), CLIENT_FORMAT.into()]);
    if let Some(pane) = pane {
        args.extend(["-t".into(), pane.into()]);
    }
    Cmd::new("tmux", args)
}

pub fn tmux_switch(socket: &Path, client_tty: &str, pane: &str) -> Cmd {
    let mut args = tmux_base(socket);
    args.extend(
        [
            "switch-client",
            "-c",
            client_tty,
            "-t",
            pane,
            ";",
            "select-window",
            "-t",
            pane,
            ";",
            "select-pane",
            "-t",
            pane,
        ]
        .map(String::from),
    );
    Cmd::new("tmux", args)
}

pub fn tmux_select(socket: &Path, pane: &str) -> Cmd {
    let mut args = tmux_base(socket);
    args.extend(["select-window", "-t", pane, ";", "select-pane", "-t", pane].map(String::from));
    Cmd::new("tmux", args)
}

pub fn zellij_focus(session: &str, pane: u32) -> Cmd {
    Cmd::new(
        "zellij",
        [
            "--session".into(),
            session.into(),
            "action".into(),
            "focus-pane-id".into(),
            format!("terminal_{pane}"),
        ],
    )
}

pub fn screen_select(sty: &str, window: u32) -> Cmd {
    Cmd::new(
        "screen",
        [
            "-S".into(),
            sty.into(),
            "-X".into(),
            "select".into(),
            window.to_string(),
        ],
    )
}

#[derive(Debug, PartialEq, Eq)]
struct ClientRow {
    activity: u64,
    pane: String,
    client: Client,
}

fn parse_clients(out: &str) -> Vec<ClientRow> {
    out.lines()
        .filter_map(|line| {
            let mut fields = line.splitn(4, ' ');
            let activity = fields.next()?.parse().ok()?;
            let pid = fields.next()?.parse().ok()?;
            let pane = fields.next()?.to_owned();
            let tty = fields.next()?.to_owned();
            Some(ClientRow {
                activity,
                pane,
                client: Client { pid, tty },
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(cmd: &Cmd) -> Vec<&str> {
        cmd.args.iter().map(String::as_str).collect()
    }

    #[test]
    fn tmux_switch_moves_the_viewer_client_then_selects_window_and_pane() {
        let cmd = tmux_switch(Path::new("/tmp/tmux-501/default"), "/dev/ttys002", "%7");
        assert_eq!(cmd.program, "tmux");
        assert_eq!(
            args(&cmd),
            [
                "-S",
                "/tmp/tmux-501/default",
                "switch-client",
                "-c",
                "/dev/ttys002",
                "-t",
                "%7",
                ";",
                "select-window",
                "-t",
                "%7",
                ";",
                "select-pane",
                "-t",
                "%7",
            ]
        );
    }

    #[test]
    fn zellij_and_screen_commands_name_the_session_and_pane() {
        assert_eq!(
            args(&zellij_focus("work", 4)),
            ["--session", "work", "action", "focus-pane-id", "terminal_4"]
        );
        assert_eq!(
            args(&screen_select("1234.pts-0.host", 2)),
            ["-S", "1234.pts-0.host", "-X", "select", "2"]
        );
    }

    #[test]
    fn client_rows_parse_and_skip_garbage() {
        let rows = parse_clients(
            "1700000000 4242 %1 /dev/ttys003\nnot a row\n1700000100 99 %4 /dev/pts/1\n",
        );
        assert_eq!(rows.len(), 2);
        assert_eq!(
            rows[1],
            ClientRow {
                activity: 1_700_000_100,
                pane: "%4".into(),
                client: Client {
                    pid: 99,
                    tty: "/dev/pts/1".into()
                },
            }
        );
    }
}

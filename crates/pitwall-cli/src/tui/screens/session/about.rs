use pitwall_core::snapshot::{Activity, EventKind, Session, SessionState, WaitReason};
use ratatui::layout::Rect;

use super::place;
use crate::tui::screens::{World, words};
use crate::tui::ui::{Surface, Tone, Ui, layout, text};

fn facts(session: &Session, world: &World) -> Vec<(&'static str, String)> {
    let ago = |at: u64| words::duration(world.now().0.saturating_sub(at));
    let mut facts = Vec::new();
    let transcript = session.transcript.as_ref();
    if let Some(model) = transcript.and_then(|t| t.model.clone()) {
        facts.push(("Model", model));
    }
    if let Some(agent) = world.snapshot.processes.get(session.agent) {
        facts.push(("Open for", ago(agent.started_at.0)));
    }
    if let Some(terminal) = session.terminal.as_ref().and_then(words::terminal_name) {
        facts.push(("Terminal", terminal.into()));
    }
    if let Some(branch) = session.repo.as_ref().and_then(|repo| repo.branch.clone()) {
        facts.push(("Branch", branch));
    }
    facts.push(("Folder", place::folder(session)));
    let waiting = matches!(
        session.state,
        SessionState::Live {
            activity: Activity::Waiting { .. }
        }
    );
    if let Some(transcript) = transcript.filter(|_| !waiting) {
        facts.push((
            "Last wrote",
            format!("{} ago", ago(transcript.last_write.0)),
        ));
    }
    facts
}

pub fn height(session: &Session, world: &World) -> u16 {
    4 + rows(facts(session, world).len())
}

fn rows(count: usize) -> u16 {
    u16::try_from(count).unwrap_or(u16::MAX)
}

pub fn draw(ui: &mut Ui, area: Rect, session: &Session, world: &World) {
    let inner = ui.card(area, Surface::Card);
    let head = layout::row(inner, 0);
    ui.text(head, "About this session", Tone::Ink.bold());
    for ((name, value), i) in facts(session, world).iter().zip(2..) {
        let (key, at) = layout::left(layout::row(inner, i), 12);
        ui.text(key, name, Tone::Mute);
        let value = if *name == "Folder" {
            keep_end(value, at.width)
        } else {
            value.clone()
        };
        ui.text(at, &value, Tone::Ink);
    }
}

fn keep_end(path: &str, width: u16) -> String {
    let path = text::clean(path);
    if text::width(&path) <= width {
        return path.into_owned();
    }
    let mut tail = path.chars();
    while text::width(tail.as_str()) >= width && tail.next().is_some() {}
    format!("…{}", tail.as_str())
}

fn events(session: &Session, world: &World) -> Vec<(String, String)> {
    let said = |kind: &EventKind| match kind {
        EventKind::SessionWaiting { agent, reason } if *agent == session.agent => {
            let what = match reason {
                WaitReason::Permission => "Asked for permission",
                WaitReason::TurnDone => "Finished its turn",
                WaitReason::Unknown => "Started waiting for you",
            };
            Some(what.to_owned())
        }
        EventKind::PortExposed { agent, port } if *agent == session.agent => {
            Some(format!("Opened :{port} to your network"))
        }
        EventKind::SessionEnded { agent, .. } if *agent == session.agent => Some("Closed".into()),
        _ => None,
    };
    let events = world.snapshot.events.iter().rev();
    let events = events.filter_map(|event| {
        let ago = words::duration(world.now().0.saturating_sub(event.at.0));
        Some((said(&event.kind)?, format!("{ago} ago")))
    });
    events.take(8).collect()
}

pub fn events_height(session: &Session, world: &World) -> u16 {
    match events(session, world).len() {
        0 => 0,
        count => 4 + rows(count),
    }
}

pub fn draw_events(ui: &mut Ui, area: Rect, session: &Session, world: &World) {
    let inner = ui.card(area, Surface::Card);
    let head = layout::row(inner, 0);
    ui.text(head, "Lately", Tone::Ink.bold());
    for ((what, ago), i) in events(session, world).iter().zip(2..) {
        let (what_at, ago_at) = layout::right(layout::row(inner, i), text::width(ago) + 1);
        ui.text(what_at, what, Tone::Ink);
        ui.right(ago_at, ago, Tone::Mute);
    }
}

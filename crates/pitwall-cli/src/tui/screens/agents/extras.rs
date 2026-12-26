use pitwall_core::names;
use pitwall_core::snapshot::{EventKind, ProcKey, Process, WaitReason};
use ratatui::layout::Rect;

use super::super::{View, World, words};
use super::table::{one_line, outset};
use super::who::{Agents, Who};
use super::{Msg, plural};
use crate::tui::actions::Action;
use crate::tui::ui::{Kind, List, Surface, Tone, Ui, layout};

const LATELY: usize = 12;

pub fn programs(ui: &mut Ui, area: Rect, agents: &Agents, world: &World) {
    let mut all: Vec<(&Who, &Process)> = Vec::new();
    for who in agents.all() {
        all.extend(
            who.programs(world)
                .into_iter()
                .map(|process| (who, process)),
        );
    }
    all.sort_by_key(|(_, process)| std::cmp::Reverse(process.mem.0));
    let rows = u16::try_from(all.len()).unwrap_or(u16::MAX);
    if all.is_empty() || area.height < 4 + rows.min(3) || area.width < 70 {
        return;
    }
    let spaced = !ui.theme.outlined();
    let pitch = if spaced && area.height >= rows.saturating_mul(2).saturating_add(3) {
        2
    } else {
        1
    };
    let used = rows.saturating_mul(pitch).saturating_add(5 - pitch);
    let inner = ui.card(layout::top(area, used).0, Surface::Card);
    let list = List {
        id: "agents-programs",
        row_height: pitch,
        rows: all
            .iter()
            .map(|(who, process)| {
                Action::Agents(Msg::Program {
                    program: process.key,
                    agent: who.session.agent,
                })
            })
            .collect(),
        selected: None,
    };
    let mut body = layout::top(inner, 2).1;
    body.height += pitch - 1;
    let cut = usize::from(body.height / pitch) < all.len();
    let head = layout::right(layout::row(inner, 0), u16::from(cut)).0;
    let titles = [
        "What they started",
        "By",
        "On for",
        "Port",
        "Processor",
        "Memory",
    ];
    for (i, (slot, title)) in slots(head).into_iter().zip(titles).enumerate() {
        match i {
            0 => ui.text(slot, title, Tone::Ink.bold()),
            1 | 2 => ui.text(slot, title, Tone::Mute),
            _ => ui.right(slot, title, Tone::Mute),
        };
    }
    for (index, row) in ui.list(outset(body), list) {
        let (who, process) = all[index];
        let row = one_line(ui, row);
        let [name, by, on, port, cpu, mem] = slots(row);
        let label = names::describe(process);
        let detail = label.detail().or(label.about()).unwrap_or_default();
        let detail = format!("  {detail}");
        ui.spans(
            name,
            &[
                (label.title(), Tone::Ink.into()),
                (&detail, Tone::Mute.into()),
            ],
        );
        ui.text(by, &format!("{} {}", who.name, who.place(20)), Tone::Mute);
        let ago = world.now().0.saturating_sub(process.started_at.0);
        ui.text(on, &words::duration(ago), Tone::Mute);
        if let Some(number) = who.port_of(process.key) {
            ui.right(port, &format!(":{number}"), Tone::Sky);
        }
        ui.right(cpu, &world.processor(process.cpu), Tone::Ink);
        ui.right(mem, &words::memory(process.mem), Tone::Ink);
    }
}

fn slots(row: Rect) -> [Rect; 6] {
    let (rest, mem) = layout::right(row, 10);
    let (rest, cpu) = layout::right(rest, 11);
    let (rest, port) = layout::right(rest, 8);
    let (rest, on) = layout::right(rest, 14);
    let (name, by) = layout::left(rest, rest.width / 5 * 3);
    let trim = |area| layout::right(area, 2).0;
    [trim(name), trim(by), on, port, cpu, mem]
}

fn happened(kind: &EventKind, world: &World) -> Option<(ProcKey, String)> {
    Some(match kind {
        EventKind::SessionWaiting { agent, reason } => {
            let what = match reason {
                WaitReason::Permission => "asked for permission",
                WaitReason::TurnDone => "finished its turn",
                WaitReason::Unknown => "started waiting for you",
            };
            (*agent, what.into())
        }
        EventKind::SessionEnded { agent, orphans } if *orphans > 0 => {
            let left = plural(usize::from(*orphans), "program", "programs");
            (*agent, format!("closed and left {left} on"))
        }
        EventKind::PortExposed { agent, port } => {
            (*agent, format!("opened :{port} to your network"))
        }
        _ => return None,
    })
    .filter(|(agent, _)| world.session(*agent).is_some())
}

pub fn lately(ui: &mut Ui, area: Rect, agents: &Agents, world: &World) {
    let events = world.snapshot.events.iter().rev();
    let lines: Vec<(String, String, String)> = events
        .filter_map(|event| {
            let (agent, what) = happened(&event.kind, world)?;
            let name = match agents.find(agent) {
                Some(who) => who.name.clone(),
                None => words::session_name(world.session(agent)?),
            };
            let ago = world.now().0.saturating_sub(event.at.0);
            Some((name, what, format!("{} ago", words::duration(ago))))
        })
        .take(LATELY)
        .collect();
    let rows = lines.len() as u16;
    if lines.is_empty() || area.height < 4 + rows.min(3) {
        return;
    }
    let pitch = if area.height >= rows * 2 + 3 { 2 } else { 1 };
    let inner = ui.card(layout::top(area, rows * pitch + 5 - pitch).0, Surface::Card);
    let (title, all) = layout::right(layout::row(inner, 0), 12);
    ui.text(title, "Lately", Tone::Ink.bold());
    ui.button(all, "All activity", Kind::Link, Action::Go(View::Activity));
    let slots = (2..inner.height).step_by(usize::from(pitch));
    for (i, (name, what, ago)) in slots.zip(&lines) {
        let row = layout::row(inner, i);
        let used = ui.right(row, ago, Tone::Mute);
        let what = format!(" {what}");
        ui.spans(
            layout::right(row, used + 2).0,
            &[(name, Tone::Ink.bold()), (&what, Tone::Mute.into())],
        );
    }
}

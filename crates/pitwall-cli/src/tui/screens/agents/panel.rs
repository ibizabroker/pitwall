use std::net::SocketAddr;

use pitwall_core::names;
use pitwall_core::snapshot::{BindScope, Session};
use ratatui::layout::Rect;

use super::super::{World, words};
use super::cards::both_buttons;
use super::who::Who;
use crate::tui::actions::Action;
use crate::tui::ui::{Kind, Pen, Surface, Tone, Ui, layout};

const PROGRAMS: usize = 10;

#[derive(Default)]
struct Line {
    left: Vec<(String, Pen)>,
    right: Option<(String, Pen)>,
}

impl Line {
    fn title(text: &str) -> Self {
        Self {
            left: vec![(text.into(), Tone::Ink.bold())],
            right: None,
        }
    }

    fn pair(left: impl Into<String>, right: impl Into<String>, pen: impl Into<Pen>) -> Self {
        Self {
            left: vec![(left.into(), Tone::Mute.into())],
            right: Some((right.into(), pen.into())),
        }
    }
}

fn facts(who: &Who, world: &World) -> Vec<Line> {
    let (cpu, mem) = world.load(who.session);
    let transcript = who.session.transcript.as_ref();
    let known = [
        ("Processor", Some(world.processor(cpu))),
        ("Memory", Some(words::memory(mem))),
        ("Cost, an estimate", words::cost(who.session)),
        ("Not in the cost", left_out(who.session)),
        ("Model", transcript.and_then(|t| t.model.clone())),
        ("Open for", who.age(world)),
    ];
    let known = known
        .into_iter()
        .filter_map(|(key, value)| Some((key, value?)));
    known
        .map(|(key, value)| Line::pair(key, value, Tone::Ink.bold()))
        .collect()
}

fn left_out(session: &Session) -> Option<String> {
    words::spent(session).filter(|spent| spent.at_least)?;
    words::uncounted(session)
}

fn addresses(who: &Who) -> Vec<Line> {
    let ports = who.ports();
    if ports.is_empty() {
        return Vec::new();
    }
    let mut lines = vec![Line::default(), Line::title("Web addresses")];
    for port in ports {
        let open = matches!(
            port.scope,
            BindScope::AllInterfaces | BindScope::OneInterface
        );
        let (reach, tone) = if open {
            ("open to your network", Tone::Flag)
        } else {
            ("only on this computer", Tone::Mute)
        };
        let address = match port.scope {
            BindScope::OneInterface => SocketAddr::new(port.addr, port.port).to_string(),
            _ => format!("localhost:{}", port.port),
        };
        lines.push(Line {
            left: vec![(address, Tone::Sky.into())],
            right: Some((reach.into(), tone.into())),
        });
    }
    lines
}

fn programs(who: &Who, world: &World) -> Vec<Line> {
    let programs = who.programs(world);
    if programs.is_empty() {
        return Vec::new();
    }
    let mut lines = vec![Line::default(), Line::title("What it started")];
    for process in programs.iter().take(PROGRAMS) {
        let label = names::describe(process);
        let detail = label.detail().map(|detail| format!("  {detail}"));
        let load = format!(
            "{:>5} {:>8}",
            world.processor(process.cpu),
            words::memory(process.mem)
        );
        lines.push(Line {
            left: vec![
                (label.title().to_owned(), Tone::Ink.into()),
                (detail.unwrap_or_default(), Tone::Mute.into()),
            ],
            right: Some((load, Tone::Ink.into())),
        });
    }
    if programs.len() > PROGRAMS {
        let rest = format!("and {} more", programs.len() - PROGRAMS);
        lines.push(Line {
            left: vec![(rest, Tone::Mute.into())],
            right: None,
        });
    }
    lines
}

pub fn draw(ui: &mut Ui, area: Rect, who: &Who, world: &World) -> u16 {
    let agent = who.session.agent;
    let (doing, tone) = words::doing(who.session, world.now());
    let mut lines = vec![
        Line {
            left: vec![(doing, tone.into())],
            right: Some((who.agent_in_terminal(), Tone::Mute.into())),
        },
        Line::default(),
    ];
    lines.extend(facts(who, world));
    lines.extend(addresses(who));
    lines.extend(programs(who, world));
    let rows = u16::try_from(lines.len()).unwrap_or(u16::MAX);
    let used = rows.saturating_add(7).min(area.height);
    if used < 10 {
        return 0;
    }
    let area = layout::top(area, used).0;
    let inner = ui.card(area, Surface::Card);
    ui.target(area, Action::Session(agent));
    let (body, buttons) = layout::bottom(inner, 3);
    let body = layout::bottom(body, 1).0;
    who.title(ui, layout::row(body, 0));
    for (i, line) in (1..body.height).zip(&lines) {
        let row = layout::row(body, i);
        let right = line.right.as_ref().map_or(0, |(text, pen)| {
            let half = layout::right(row, row.width / 5 * 3).1;
            ui.right(half, text, *pen)
        });
        let left: Vec<(&str, Pen)> = line
            .left
            .iter()
            .map(|(t, pen)| (t.as_str(), *pen))
            .collect();
        if !left.is_empty() {
            ui.spans(layout::right(row, right + 1).0, &left);
        }
    }
    both_buttons(ui, buttons, Kind::Plain, agent);
    used
}

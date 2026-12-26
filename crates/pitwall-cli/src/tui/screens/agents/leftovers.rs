use std::cmp::Reverse;

use pitwall_core::names::{self, ProcessKind};
use pitwall_core::snapshot::{ProcKey, Process, SessionState};
use pitwall_core::units::Bytes;
use ratatui::layout::Rect;

use super::super::{World, words};
use super::plural;
use super::table::{one_line, outset};
use crate::tui::actions::Action;
use crate::tui::ui::{Cols, Kind, List, Size, Surface, Tone, Ui, layout};

struct Leftover<'a> {
    process: &'a Process,
    from: String,
    port: Option<u16>,
}

pub struct Leftovers<'a> {
    items: Vec<Leftover<'a>>,
    finished: Vec<String>,
}

impl<'a> Leftovers<'a> {
    pub fn of(world: &World<'a>) -> Self {
        let (mut items, mut finished) = (Vec::new(), Vec::new());
        for session in world.snapshot.sessions.iter() {
            if !matches!(session.state, SessionState::Ended { .. }) {
                continue;
            }
            let before = items.len();
            for key in &session.descendants {
                let port = session.ports.iter().find(|port| port.owner == *key);
                items.extend(world.snapshot.processes.get(*key).map(|process| Leftover {
                    process,
                    from: words::session_name(session),
                    port: port.map(|port| port.port),
                }));
            }
            if items.len() > before {
                finished.push(words::session_name(session));
            }
        }
        items.sort_by_key(|item| Reverse(item.process.mem.0));
        Self { items, finished }
    }

    fn keys(&self) -> Vec<ProcKey> {
        self.items.iter().map(|item| item.process.key).collect()
    }

    fn what(&self) -> String {
        let dev = |item: &Leftover| names::describe(item.process).kind() == ProcessKind::DevServer;
        if self.items.iter().all(dev) {
            plural(self.items.len(), "dev server", "dev servers")
        } else {
            plural(self.items.len(), "program", "programs")
        }
    }

    fn memory(&self) -> String {
        words::memory(Bytes(
            self.items.iter().map(|item| item.process.mem.0).sum(),
        ))
    }

    fn listed(&self, size: Size) -> u16 {
        let most = match (size.cols, size.tall) {
            (_, true) => 6,
            (Cols::Wide | Cols::Large, false) => 2,
            _ => 0,
        };
        self.items.len().min(most) as u16
    }

    pub fn rows(&self, size: Size) -> u16 {
        if self.items.is_empty() {
            return 0;
        }
        let listed = self.listed(size);
        if size.cols >= Cols::Wide {
            2 + (listed * 2 - 1).max(3)
        } else {
            5 + if listed > 0 { listed + 1 } else { 0 }
        }
    }

    pub fn draw(&self, ui: &mut Ui, area: Rect, world: &World) {
        if self.items.is_empty() || area.is_empty() {
            return;
        }
        let inner = ui.card(area, Surface::Card);
        let clean = Action::AskStop(self.keys());
        let wide = ui.size.cols >= Cols::Wide;
        let (rest, button) = layout::right(inner, if wide { 20 } else { 16 });
        ui.button(layout::top(button, 3).0, "Clean up", Kind::Plain, clean);
        let rest = layout::right(rest, 2).0;
        let text = if wide { layout::left(rest, 43).0 } else { rest };
        ui.text(layout::row(text, 0), "Leftovers", Tone::Ink.bold());
        let (what, memory) = (self.what(), self.memory());
        let about = match self.finished.as_slice() {
            _ if ui.size.cols == Cols::Narrow => format!("{what}, using {memory}"),
            [one] => format!("A finished {one} session left {what} on, using {memory}."),
            many => format!(
                "{} finished sessions left {what} on, using {memory}.",
                many.len()
            ),
        };
        let about_at = layout::top(layout::top(text, 1).1, 2).0;
        ui.paragraph(about_at, &about, Tone::Mute);
        if self.listed(ui.size) == 0 {
            return;
        }
        let (mut slot, pitch) = if wide {
            let spaced = !ui.theme.outlined();
            (layout::left(rest, 45).1, 1 + u16::from(spaced))
        } else {
            (layout::top(inner, 4).1, 1)
        };
        slot.height += pitch - 1;
        slot.width = slot.width.min(64);
        self.list(ui, slot, pitch, world);
    }

    fn list(&self, ui: &mut Ui, area: Rect, pitch: u16, world: &World) {
        let rows = self.items.iter();
        let list = List {
            id: "agents-leftovers",
            row_height: pitch,
            rows: rows
                .map(|item| Action::AskStop(vec![item.process.key]))
                .collect(),
            selected: None,
        };
        for (index, row) in ui.list(outset(area), list) {
            let item = &self.items[index];
            let line = one_line(ui, row);
            let (line, memory) = layout::right(line, 9);
            let (line, port) = layout::right(line, 8);
            let (name, on) = layout::left(line, line.width * 11 / 20);
            ui.right(memory, &words::memory(item.process.mem), Tone::Ink);
            if let Some(number) = item.port {
                ui.right(port, &format!(":{number}"), Tone::Sky);
            }
            let label = names::describe(item.process);
            let detail = label.detail().map(|detail| format!("  {detail}"));
            ui.spans(
                layout::right(name, 1).0,
                &[
                    (label.title(), Tone::Ink.bold()),
                    (detail.as_deref().unwrap_or_default(), Tone::Mute.into()),
                ],
            );
            let ago = world.now().0.saturating_sub(item.process.started_at.0);
            let on_for = if self.finished.len() > 1 {
                format!("From {}", item.from)
            } else {
                format!("On for {}", words::duration(ago))
            };
            ui.text(on, &on_for, Tone::Mute);
        }
    }
}

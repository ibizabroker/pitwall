use pitwall_core::snapshot::ProcKey;
use ratatui::layout::Rect;

use super::super::{World, words};
use super::who::{Agents, Who};
use super::{Msg, State, go_to, plural, spaced};
use crate::tui::actions::Action;
use crate::tui::ui::text::width;
use crate::tui::ui::{Cols, Kind, List, Size, Surface, Tone, Ui, layout};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Shape {
    Beside,
    Stacked(u16),
}

impl Shape {
    fn rows(self) -> u16 {
        match self {
            Self::Beside => 5,
            Self::Stacked(rows) => rows,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Spot {
    Card,
    List,
    Elsewhere,
}

struct Note {
    agent: ProcKey,
    text: String,
    rows: u16,
    spot: Spot,
}

pub struct Cards {
    per_row: usize,
    shape: Shape,
    carded: usize,
    listed: usize,
    list_rows: u16,
    note: Option<Note>,
}

impl Cards {
    pub fn plan(size: Size, body: Rect, agents: &Agents, state: &State, world: &World) -> Self {
        let waiting = agents.waiting.len();
        let most = match size.cols {
            Cols::Narrow => 1,
            Cols::Medium | Cols::Wide => 2,
            Cols::Large => 3,
        };
        let per_row = waiting.min(most);
        let shape = match (per_row, size.tall) {
            (0 | 1, _) => Shape::Beside,
            (_, true) => Shape::Stacked(10),
            _ if size.height < 30 => Shape::Stacked(8),
            _ => Shape::Stacked(9),
        };
        let bands = usize::from((body.height / 2 / (shape.rows() + 1)).max(1));
        let carded = waiting.min(bands * per_row);
        let listed = waiting - carded;
        let list_rows = listed.min(if size.tall { 8 } else { 4 }) as u16;
        let note = state.jumped.as_ref().filter(|jumped| jumped.stays(world));
        let note = note.map(|jumped| {
            let who = agents.find(jumped.agent);
            let name = who.map_or("That session", |who| who.name.as_str());
            let text = format!("{name}: {}", jumped.said);
            let across = if size.cols == Cols::Large {
                body.width / 3 * 2
            } else {
                body.width
            };
            let mut waiting = agents.waiting.iter();
            let spot = match waiting.position(|who| who.session.agent == jumped.agent) {
                Some(index) if index < carded => Spot::Card,
                Some(_) => Spot::List,
                None => Spot::Elsewhere,
            };
            Note {
                agent: jumped.agent,
                spot,
                rows: words::rows(&text, across.saturating_sub(4 + CLOSE + 2)),
                text,
            }
        });
        Self {
            per_row,
            shape,
            carded,
            listed,
            list_rows,
            note,
        }
    }

    pub fn per_row(&self) -> usize {
        self.per_row
    }

    pub fn band_rows(&self) -> u16 {
        let bands = self.carded.div_ceil(self.per_row.max(1)) as u16;
        let note = self.note_at(Spot::Card);
        bands * (self.shape.rows() + 1) + note.map_or(0, |note| note.rows + 3)
    }

    fn note_at(&self, spot: Spot) -> Option<&Note> {
        self.note.as_ref().filter(|note| note.spot == spot)
    }

    fn list_head(&self) -> u16 {
        self.note_at(Spot::List).map_or(2, |note| note.rows.max(2))
    }

    pub fn rows(&self) -> u16 {
        let list = if self.listed > 0 {
            self.list_rows + self.list_head() + 2
        } else {
            0
        };
        let note = self.note_at(Spot::Elsewhere);
        self.band_rows() + spaced(list) + note.map_or(0, |note| note.rows + 3)
    }

    pub fn draw_bands(&self, ui: &mut Ui, area: Rect, agents: &Agents, world: &World) {
        let mut rest = area;
        for band in agents.waiting[..self.carded].chunks(self.per_row.max(1)) {
            let (at, below) = layout::top(rest, self.shape.rows() + 1);
            rest = below;
            let at = layout::bottom(at, 1).0;
            for (who, slot) in band.iter().zip(layout::columns(at, self.per_row as u16, 2)) {
                match self.shape {
                    Shape::Beside => beside(ui, slot, who, world),
                    Shape::Stacked(_) => stacked(ui, slot, who, world),
                }
            }
            let clicked = |note: &&Note| band.iter().any(|who| who.session.agent == note.agent);
            if let Some(note) = self.note.as_ref().filter(clicked) {
                rest = result(ui, rest, note);
            }
        }
    }

    pub fn draw_rest(&self, ui: &mut Ui, area: Rect, agents: &Agents, world: &World) -> Rect {
        let rest = match self.note_at(Spot::Elsewhere) {
            Some(note) => result(ui, area, note),
            None => area,
        };
        if self.listed == 0 {
            return rest;
        }
        let (at, below) = layout::top(rest, self.list_rows + self.list_head() + 3);
        let inner = ui.card(layout::bottom(at, 1).0, Surface::Flagged);
        let (head, list) = layout::top(inner, self.list_head());
        match self.note_at(Spot::List) {
            Some(note) => said(ui, head, note),
            None => {
                let title = plural(self.listed, "more is waiting", "more are waiting");
                ui.text(layout::row(head, 0), &title, Tone::Flag.bold());
            }
        }
        more(ui, list, &agents.waiting[self.carded..], world);
        below
    }
}

const CLOSE: u16 = 9;

fn result(ui: &mut Ui, area: Rect, note: &Note) -> Rect {
    let (at, rest) = layout::top(area, note.rows + 3);
    let inner = ui.card(layout::bottom(at, 1).0, Surface::Raised);
    said(ui, inner, note);
    rest
}

fn said(ui: &mut Ui, area: Rect, note: &Note) {
    let (text, close) = layout::right(area, CLOSE);
    let text = layout::right(text, 2).0;
    ui.paragraph(text, &note.text, Tone::Ink.bold());
    ui.told(Rect {
        height: note.rows,
        ..text
    });
    let close = layout::row(close, 0);
    ui.button(close, "Close", Kind::Link, Action::Agents(Msg::CloseResult));
}

fn facts(who: &Who, world: &World) -> Vec<String> {
    let (cpu, mem) = world.load(who.session);
    let mut facts = vec![
        format!("{} processor", world.processor(cpu)),
        words::memory(mem),
    ];
    facts.extend(words::cost(who.session));
    facts
}

fn line(facts: &[String], room: u16) -> String {
    let mut line = String::new();
    for fact in facts {
        let gap = if line.is_empty() { "" } else { "   " };
        if width(&line) + width(gap) + width(fact) > room {
            break;
        }
        line.push_str(gap);
        line.push_str(fact);
    }
    line
}

fn beside(ui: &mut Ui, area: Rect, who: &Who, world: &World) {
    let agent = who.session.agent;
    let inner = ui.card(area, Surface::Flagged);
    ui.target(area, Action::Session(agent));
    let narrow = ui.size.cols == Cols::Narrow;
    let (text, buttons) = if narrow {
        layout::right(inner, if inner.width >= 44 { 20 } else { 12 })
    } else {
        layout::right(inner, if inner.width >= 100 { 59 } else { 32 })
    };
    let text = layout::right(text, 2).0;
    who.title(ui, layout::row(text, 0));
    let (doing, tone) = words::doing(who.session, world.now());
    let room = text.width.saturating_sub(width(&doing) + 2);
    let third = if narrow {
        ui.text(layout::row(text, 1), &doing, tone.bold());
        let waited = who.waited(world, 0);
        format!("{}, {waited}", words::agent_name(who.session.harness))
    } else {
        let since = format!("  {}", who.waited(world, room));
        ui.spans(
            layout::row(text, 1),
            &[(&doing, tone.bold()), (&since, Tone::Ink.into())],
        );
        let mut all = vec![who.agent_in_terminal()];
        all.extend(facts(who, world));
        line(&all, text.width)
    };
    ui.text(layout::row(text, 2), &third, Tone::Mute);
    if narrow {
        ui.button(buttons, "Go to it", Kind::Main, go_to(agent));
    } else {
        both_buttons(ui, buttons, Kind::Main, agent);
    }
}

fn stacked(ui: &mut Ui, area: Rect, who: &Who, world: &World) {
    let inner = ui.card(area, Surface::Flagged);
    ui.target(area, Action::Session(who.session.agent));
    let whose = who.agent_in_terminal();
    let mut all = facts(who, world);
    let top = layout::row(inner, 0);
    if who.title_width() + 2 + width(&whose) <= top.width {
        let used = who.title(ui, top);
        ui.right(layout::left(top, used + 2).1, &whose, Tone::Mute);
    } else {
        who.title(ui, top);
        all.insert(0, whose);
    }
    let (doing, tone) = words::doing(who.session, world.now());
    let row = layout::row(inner, 1);
    let used = ui.text(row, &doing, tone.bold());
    let row = layout::left(row, used + 2).1;
    ui.right(row, &who.waited(world, row.width), Tone::Ink);
    ui.text(layout::row(inner, 2), &line(&all, inner.width), Tone::Mute);
    if ui.size.tall {
        ui.text(layout::row(inner, 3), &who.started(world), Tone::Mute);
    }
    both_buttons(
        ui,
        layout::bottom(inner, 3).1,
        Kind::Main,
        who.session.agent,
    );
}

pub fn both_buttons(ui: &mut Ui, area: Rect, go_kind: Kind, agent: ProcKey) {
    let (go, details) = layout::left(area, area.width.min(64) * 5 / 8);
    ui.button(go, "Go to it", go_kind, go_to(agent));
    let details = layout::left(layout::left(details, 1).1, 26).0;
    ui.button(details, "Details", Kind::Plain, Action::Session(agent));
}

fn more(ui: &mut Ui, area: Rect, waiting: &[Who], world: &World) {
    let rows = waiting.iter().map(|w| Action::Session(w.session.agent));
    let list = List {
        id: "agents-waiting",
        row_height: 1,
        rows: rows.collect(),
        selected: None,
    };
    let wide = ui.size.cols > Cols::Narrow;
    for (index, row) in ui.list(super::table::outset(area), list) {
        let who = &waiting[index];
        let (row, button) = layout::right(row, 12);
        let button = layout::right(button, 8).1;
        ui.button(button, "Go to it", Kind::Link, go_to(who.session.agent));
        let row = layout::right(row, 2).0;
        let (doing, tone) = words::doing(who.session, world.now());
        let row = if wide {
            let (row, waited) = layout::right(row, 14);
            ui.right(waited, &who.waited(world, 0), Tone::Ink);
            let (row, state) = layout::right(row, 23);
            ui.text(state, &doing, tone);
            layout::right(row, 2).0
        } else {
            row
        };
        who.title(ui, row);
    }
}

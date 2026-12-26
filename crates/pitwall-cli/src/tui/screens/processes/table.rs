use std::collections::HashSet;

use pitwall_core::units::{BytesPerSec, UnixMillis};
use ratatui::layout::Rect;

use super::rows::{By, Entry, Line, Owner, RowId, Sort};
use super::{Msg, State, act, measures_power};
use crate::tui::actions::Action;
use crate::tui::screens::{World, words};
use crate::tui::ui::{Fill, Kind, Slim, Surface, Tone, Ui, layout, text};

const LIST: &str = "processes";
const GAP: u16 = 2;
const METER: u16 = 8;

const COLUMNS: [(By, &str, u16); 8] = [
    (By::Processor, "Processor", 11),
    (By::Memory, "Memory", 8),
    (By::Owner, "Belongs to", 20),
    (By::Port, "Port", 6),
    (By::Started, "Started", 11),
    (By::Power, "Power", 7),
    (By::Disk, "Disk", 9),
    (By::Pid, "Process ID", 12),
];

const PLACES: [By; 9] = [
    By::Name,
    By::Owner,
    By::Processor,
    By::Memory,
    By::Port,
    By::Power,
    By::Disk,
    By::Started,
    By::Pid,
];

struct Column {
    by: By,
    title: &'static str,
    x: u16,
    width: u16,
}

fn columns(width: u16, power: bool) -> Vec<Column> {
    let mut chosen = vec![(By::Name, "Name", 0)];
    let mut left = width;
    let shown = COLUMNS
        .iter()
        .filter(|column| power || column.0 != By::Power);
    for &(by, title, needs) in shown {
        let name = if chosen.len() == 1 { 12 } else { 22 };
        if left < needs + GAP + name {
            break;
        }
        left -= needs + GAP;
        chosen.push((by, title, needs));
    }
    let mut widen = |by: By, most: u16, name: u16| {
        let more = left.saturating_sub(name).min(most);
        if let Some(column) = chosen.iter_mut().find(|column| column.0 == by) {
            column.2 += more;
            left -= more;
        }
    };
    widen(By::Processor, METER + 6 - 11, 22);
    widen(By::Owner, 10, 30);
    widen(By::Processor, 8, 40);
    chosen[0].2 = left;
    let mut x = 0;
    PLACES
        .iter()
        .filter_map(|place| chosen.iter().find(|column| column.0 == *place))
        .map(|(by, title, width)| {
            let column = Column {
                by: *by,
                title,
                x,
                width: *width,
            };
            x += width + GAP;
            column
        })
        .collect()
}

impl Column {
    fn in_row(&self, row: Rect) -> Rect {
        layout::left(layout::left(row, self.x).1, self.width).0
    }

    fn is_text(&self) -> bool {
        matches!(self.by, By::Name | By::Owner)
    }
}

pub struct View<'v, 't, 'a> {
    pub entries: Vec<Entry<'t, 'a>>,
    pub state: &'v State,
    pub world: &'v World<'a>,
    pub roomy: bool,
    pub beside: bool,
    pub apps: HashSet<RowId>,
}

fn watched(ui: &Ui) -> Option<RowId> {
    let row = |action: &Option<Action>| match action {
        Some(Action::Processes(Msg::Pick(id) | Msg::Press(id) | Msg::Unfold(id))) => {
            Some(id.clone())
        }
        _ => None,
    };
    let pointer = &ui.pointer;
    row(&pointer.pressed)
        .or_else(|| row(&pointer.hover))
        .or_else(|| row(&pointer.focus))
}

impl View<'_, '_, '_> {
    pub fn draw(self, ui: &mut Ui, area: Rect, beside: &mut dyn FnMut(&mut Ui)) {
        let Self {
            entries,
            state,
            world,
            roomy,
            beside: panelled,
            apps,
        } = self;
        let tenth = f32::from(world.snapshot.host.logical_cores.max(1)) / 10.0;
        let scale = entries
            .iter()
            .map(|entry| entry.cpu.0)
            .fold(tenth, f32::max);
        let rows = &world.snapshot.processes;
        let gone = |id: &RowId| match id {
            RowId::One(key) => rows.get(*key).is_none(),
            app => !apps.contains(app),
        };
        let mut hold = state.hold.borrow_mut();
        let pointing = hold.is_pointing(watched(ui).as_ref(), world.now());
        let held = pointing || state.picked.is_some();
        let gone = pointing.then_some(&gone as &dyn Fn(&RowId) -> bool);
        let (lines, stale) = hold.arrange(entries, &state.query(world), held, gone);

        let pitch = if roomy { 2 } else { 1 };
        let rows = u16::try_from(lines.len().max(1)).unwrap_or(u16::MAX);
        let height = rows.saturating_mul(pitch).saturating_add(4);
        let inner = ui.card(layout::top(area, height).0, Surface::Card);
        let (head, body) = layout::top(inner, 2);
        let columns = columns(frame(head).width, measures_power(world));
        let sort = state.sort(world);
        for column in &columns {
            heading(ui, column.in_row(frame(layout::row(head, 0))), column, sort);
        }
        ui.rule(layout::right(layout::row(head, 1), 1).0);
        if lines.is_empty() {
            beside(ui);
            let empty = "Nothing to show here. Try All, or clear the search.";
            ui.paragraph(frame(body), empty, Tone::Mute);
            return;
        }

        let rows_are = match columns.iter().any(|column| column.by == By::Owner) {
            _ if !roomy => RowLayout::Dense,
            true => RowLayout::Spaced,
            false => RowLayout::OwnerBelow,
        };
        let press = |id: &RowId| {
            let id = id.clone();
            act(if panelled {
                Msg::Press(id)
            } else {
                Msg::Pick(id)
            })
        };
        let picked = lines
            .iter()
            .position(|line| state.picked().is_some_and(|id| line.answers_to(id)));
        let fit = usize::from(body.height / pitch);
        let offset = scroll(ui, &lines, fit, &press);
        ui.hits.wheel(body, LIST);
        if picked.is_none() {
            beside(ui);
            let last = state.last.as_ref();
            let last = lines
                .iter()
                .find(|line| last.is_some_and(|id| line.answers_to(id)));
            ui.prefer(press(last.unwrap_or(&lines[0]).id()));
        }
        let cells = Cells {
            columns: &columns,
            scale,
            world,
            dense: !roomy,
        };
        let mut above = Fill::Card;
        for (index, line) in lines.iter().enumerate() {
            let action = press(line.id());
            let slot = index.checked_sub(offset).filter(|slot| *slot < fit);
            if let Some(slot) = slot.and_then(|slot| u16::try_from(slot).ok()) {
                let whole = Rect {
                    y: body.y + slot * pitch,
                    height: pitch,
                    ..body
                };
                let place = Place {
                    whole,
                    layout: rows_are,
                    picked: picked == Some(index),
                    top: slot == 0,
                    bottom: usize::from(slot) + 1 == fit || index + 1 == lines.len(),
                };
                above = cells.row(ui, &place, line, action, above);
            } else {
                ui.hits.press(Rect::default(), action);
            }
            if picked == Some(index) {
                beside(ui);
                ui.prefer(press(line.id()));
            }
        }
        if lines.len() > fit {
            ui.scrollbar(layout::right(body, 1).1, offset, fit, lines.len());
        }
        if stale && state.picked.is_some() {
            let below = Rect {
                y: inner.bottom(),
                height: 1,
                ..inner
            };
            paused(ui, frame(below));
        }
    }
}

fn frame(row: Rect) -> Rect {
    layout::left(layout::right(row, 2).0, 1).1
}

fn paused(ui: &mut Ui, area: Rect) {
    let (words, button) = layout::right(area, 8);
    if words.width > 36 {
        let why = "Rows stay put while one is open.";
        ui.right(layout::right(words, 2).0, why, Tone::Mute);
    }
    ui.button(button, "Sort now", Kind::Link, act(Msg::Settle));
}

fn scroll(ui: &mut Ui, lines: &[Line], fit: usize, press: &dyn Fn(&RowId) -> Action) -> usize {
    let last = lines.len().saturating_sub(fit);
    let mut offset = ui.memory.scroll(LIST).min(last);
    if ui.memory.reveal && fit > 0 {
        let focused = lines
            .iter()
            .position(|line| ui.touch(&press(line.id())).focus);
        if let Some(row) = focused {
            offset = offset.clamp((row + 1).saturating_sub(fit), row);
        }
    }
    ui.memory.set_scroll(LIST, offset);
    offset
}

fn halves(ui: &mut Ui, line: Rect, upper: Fill, lower: Fill) {
    if upper == Fill::Card && lower == Fill::Card || ui.theme.outlined() {
        return;
    }
    ui.fill(line, lower);
    if let Some(colour) = ui.theme.fill(upper).bg {
        let half = "▀".repeat(usize::from(line.width));
        let style = ui.theme.fill(lower).fg(colour);
        ui.put(line.x, line.y, &half, style);
    }
}

fn heading(ui: &mut Ui, area: Rect, column: &Column, sort: Sort) {
    let action = act(Msg::Sort(column.by));
    let on = sort.by == column.by;
    let arrow = match (on, sort.ascending) {
        (false, _) => "",
        (true, true) => " ▲",
        (true, false) => " ▼",
    };
    let label = format!("{}{arrow}", column.title);
    let pen = if on || ui.touch(&action).hover {
        Tone::Ink.bold()
    } else {
        Tone::Mute.into()
    };
    let width = text::width(&label);
    let at = if column.is_text() {
        layout::left(area, width).0
    } else {
        layout::right(area, width).1
    };
    ui.text(at, &label, pen);
    ui.target(area, action);
}

#[derive(Clone, Copy, PartialEq)]
enum RowLayout {
    Dense,
    Spaced,
    OwnerBelow,
}

struct Place {
    whole: Rect,
    layout: RowLayout,
    picked: bool,
    top: bool,
    bottom: bool,
}

struct Cells<'c, 'a> {
    world: &'c World<'a>,
    columns: &'c [Column],
    scale: f32,
    dense: bool,
}

impl Cells<'_, '_> {
    fn row(&self, ui: &mut Ui, place: &Place, line: &Line, action: Action, above: Fill) -> Fill {
        let row = layout::right(place.whole, 1).0;
        let first = layout::row(row, 0);
        let touch = ui.touch(&action);
        let fill = if touch.hover || touch.pressed {
            Fill::Hover
        } else if place.picked {
            Fill::Raised
        } else {
            Fill::Card
        };
        let spaced = place.layout == RowLayout::Spaced;
        let marked = if spaced { first } else { row };
        if fill != Fill::Card {
            ui.fill(marked, fill);
        }
        if spaced && !place.top {
            let between = Rect {
                y: row.y - 1,
                ..first
            };
            halves(ui, between, above, fill);
        }
        if spaced && place.bottom {
            halves(ui, layout::row(row, 1), fill, Fill::Card);
        }
        if touch.focus {
            ui.ring(marked);
        } else if place.picked {
            let mint = ui.theme.pen(Tone::Mint.bold());
            ui.put(row.x, row.y, "▌", mint);
        }
        ui.hits.press(row, action);
        self.draw(ui, frame(layout::row(place.whole, 0)), line);
        if let Line::Live { entry, .. } = line {
            if entry.is_app() {
                let arrow = layout::left(first, 3).0;
                ui.hits.backdrop(arrow, act(Msg::Unfold(entry.id.clone())));
            }
            if place.layout == RowLayout::OwnerBelow {
                let below = layout::left(frame(layout::row(place.whole, 1)), 2).1;
                let (owner, tone) = owner(entry.lead().owner);
                let tone = if tone == Tone::Ink { Tone::Mute } else { tone };
                ui.text(below, &owner, tone);
            }
        }
        fill
    }

    fn draw(&self, ui: &mut Ui, frame: Rect, line: &Line) {
        let (entry, child, open) = match line {
            Line::Live { entry, child, open } => (entry, *child, *open),
            Line::Gone { name, .. } => {
                let at = layout::left(self.columns[0].in_row(frame), 2).1;
                ui.text(at, &format!("{name} (ended)"), Tone::Mute);
                return;
            }
        };
        for column in self.columns {
            let at = column.in_row(frame);
            match column.by {
                By::Name => self.name(ui, at, entry, child, open),
                By::Owner if child => {}
                By::Owner => {
                    let (owner, tone) = owner(entry.lead().owner);
                    ui.text(at, &owner, tone);
                }
                By::Processor => {
                    let (meter, number) = layout::right(at, 6);
                    if meter.width >= METER {
                        let share = Slim::OfLargest(entry.cpu.0 / self.scale);
                        ui.slim(meter, share, Tone::Mint);
                    }
                    ui.right(number, &self.world.processor(entry.cpu), Tone::Ink);
                }
                By::Port => {
                    ui.right(at, &self.value(entry, column.by), Tone::Sky);
                }
                _ => {
                    ui.right(at, &self.value(entry, column.by), Tone::Ink);
                }
            }
        }
    }

    fn name(&self, ui: &mut Ui, at: Rect, entry: &Entry, child: bool, open: bool) {
        let (mark, rest) = layout::left(at, if child { 4 } else { 2 });
        if entry.is_app() {
            ui.text(mark, if open { "▾" } else { "▸" }, Tone::Mint);
        }
        let has_owner = self.columns.iter().any(|column| column.by == By::Owner);
        let owner = entry.lead().owner;
        let detail = match owner.session() {
            Some(_) if !has_owner && self.dense => Some(owner.text()),
            _ => entry.detail(),
        };
        let detail = detail
            .map(|detail| format!(" {detail}"))
            .unwrap_or_default();
        let name = if child {
            Tone::Ink.into()
        } else {
            Tone::Ink.bold()
        };
        ui.spans(rest, &[(entry.name(), name), (&detail, Tone::Mute.into())]);
    }

    fn value(&self, entry: &Entry, by: By) -> String {
        match by {
            By::Memory => words::memory(entry.mem),
            By::Port => entry
                .port()
                .map(|port| format!(":{}", port.port))
                .unwrap_or_default(),
            By::Power => entry.power.map(|w| power(w.0)).unwrap_or_default(),
            By::Disk => entry.disk.map(disk).unwrap_or_default(),
            By::Started => ago(entry.started, self.world.now()),
            By::Pid if entry.is_app() => String::new(),
            _ => entry.lead().process.key.pid.0.to_string(),
        }
    }
}

fn owner(owner: Owner) -> (String, Tone) {
    let tone = match owner {
        Owner::Agent(_) => Tone::Ink,
        Owner::Left(_) => Tone::Flag,
        Owner::User | Owner::OtherAccount | Owner::System => Tone::Mute,
    };
    (owner.text(), tone)
}

pub fn power(watts: f32) -> String {
    if watts > 0.0 && watts < 0.05 {
        return "<0.1 W".into();
    }
    format!("{watts:.1} W")
}

pub fn disk(rate: BytesPerSec) -> String {
    const MB: f64 = 1024.0 * 1024.0;
    match rate.0 as f64 / MB {
        mb if mb >= 0.05 => format!("{mb:.1} MB/s"),
        _ => format!("{} KB/s", rate.0 / 1024),
    }
}

pub fn ago(started: UnixMillis, now: UnixMillis) -> String {
    match now.0.saturating_sub(started.0) / 60_000 {
        0 => "just now".into(),
        minutes @ 1..60 => format!("{minutes} min ago"),
        minutes @ 60..1440 => format!("{} h ago", minutes / 60),
        1440..2880 => "1 day ago".into(),
        minutes => format!("{} days ago", minutes / 1440),
    }
}

mod rows;
mod side;
#[cfg(test)]
mod tests;

use pitwall_cli::clock::Clock;
use pitwall_core::snapshot::ProcKey;
use ratatui::layout::Rect;

use super::{Demand, World};
use crate::tui::actions::Action;
use crate::tui::errands::{About, News};
use crate::tui::ui::{Cols, Kind as Look, Surface, Tone, Ui, layout, text};
use rows::{Kind, Row};

pub const LIST: &str = "activity";
const SIDE: u16 = 56;
const LINK: u16 = 17;
const KIND: u16 = 12;

#[derive(Default)]
pub struct State {
    only: Option<Kind>,
    going: Option<ProcKey>,
    clock: Clock,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Msg {
    Shown,
    Only(Option<Kind>),
    Open(u64),
    Told(News),
}

pub fn demand(_state: &State) -> Demand {
    Demand::SESSIONS
}

pub fn update(state: &mut State, msg: Msg, world: &World) -> Option<Action> {
    match msg {
        Msg::Shown => {
            state.only = None;
            None
        }
        Msg::Only(kind) => {
            state.only = kind;
            None
        }
        Msg::Told(news) => {
            state.going = match news.about {
                About::Jump(agent) if news.is_busy() => Some(agent),
                _ => None,
            };
            None
        }
        Msg::Open(seq) => {
            let rows = rows::rows(world, state.clock);
            let row = rows.into_iter().find(|row| row.seq == seq)?;
            row.goes.map(|(_, action)| action)
        }
    }
}

pub fn draw(ui: &mut Ui, area: Rect, state: &State, world: &World) {
    let area = ui.at_least(area, 16);
    let mut rows = rows::rows(world, state.clock);
    for (label, action) in rows.iter_mut().filter_map(|row| row.goes.as_mut()) {
        if matches!(action, Action::Jump(agent) if state.going == Some(*agent)) {
            *label = "Going…";
        }
    }
    let body = ui.headline(area, &headline(&rows), Tone::Ink, &[]);
    if rows.is_empty() {
        let width = body.width.min(76);
        let at = Rect { width, ..body };
        side::what_shows_up(ui, at, world);
        return;
    }
    let used = chips(ui, body, &rows, state.only);
    let body = layout::top(body, used + 1).1;
    let (body, side) = if ui.size.cols == Cols::Large {
        let (main, side) = layout::right(body, SIDE + 2);
        (main, Some(layout::left(side, 2).1))
    } else {
        (body, None)
    };
    let shown = rows
        .iter()
        .filter(|row| state.only.is_none_or(|kind| kind == row.kind));
    list(ui, body, &shown.collect::<Vec<_>>());
    if let Some(side) = side {
        side::draw(ui, side, &rows, state.clock, world);
    }
}

fn headline(rows: &[Row]) -> String {
    match rows.iter().map(|row| row.times.len()).sum::<usize>() {
        0 => "Nothing has happened yet".into(),
        1 => "1 thing happened in the last 7 days".into(),
        all => format!("{all} things happened in the last 7 days"),
    }
}

fn chips(ui: &mut Ui, area: Rect, rows: &[Row], only: Option<Kind>) -> u16 {
    let count = |only: Option<Kind>| -> usize {
        let of_kind = rows
            .iter()
            .filter(|row| only.is_none_or(|kind| kind == row.kind));
        of_kind.map(|row| row.times.len()).sum()
    };
    let mut chips = vec![(None, format!("All {}", count(None)))];
    for (kind, name) in Kind::ALL {
        let count = count(Some(kind));
        if count > 0 || only == Some(kind) {
            chips.push((Some(kind), format!("{name} {count}")));
        }
    }
    let active = chips.iter().position(|(kind, _)| *kind == only);
    let chips: Vec<(&str, Action)> = chips
        .iter()
        .map(|(kind, label)| (label.as_str(), Action::Activity(Msg::Only(*kind))))
        .collect();
    ui.chips(area, &chips, active)
}

#[derive(Clone, Copy, PartialEq)]
enum Line {
    Blank,
    Rule,
    Head(usize),
    Row(usize),
    More(usize),
}

fn lines(rows: &[&Row], double: bool, airy: bool) -> Vec<Line> {
    let mut lines = Vec::new();
    for (index, row) in rows.iter().enumerate() {
        let before = index.checked_sub(1).map(|before| &rows[before].section);
        if before != Some(&row.section) {
            if before.is_some() {
                lines.extend(airy.then_some(Line::Blank));
                lines.push(Line::Rule);
            }
            lines.push(Line::Head(index));
            lines.extend(airy.then_some(Line::Blank));
        } else if airy {
            lines.push(Line::Blank);
        }
        lines.push(Line::Row(index));
        lines.extend(double.then_some(Line::More(index)));
    }
    lines
}

fn list(ui: &mut Ui, area: Rect, rows: &[&Row]) {
    let columns = Columns::of(area.width.saturating_sub(6), rows);
    let double = columns.double;
    let room = area.height.saturating_sub(2);
    let fits = |lines: &Vec<Line>| lines.len() <= usize::from(room);
    let airy = Some(lines(rows, double, true)).filter(fits);
    let lines = airy.unwrap_or_else(|| lines(rows, double, false));
    let height = u16::try_from(lines.len()).unwrap_or(u16::MAX).min(room);
    let inner = ui.card(layout::top(area, height.max(1) + 2).0, Surface::Card);
    if rows.is_empty() {
        ui.text(
            inner,
            "Nothing of this kind in the last 7 days.",
            Tone::Mute,
        );
        return;
    }

    let fit = usize::from(inner.height);
    let last = lines.len().saturating_sub(fit);
    let mut offset = ui.memory.scroll(LIST).min(last);
    if ui.memory.reveal {
        let linked = |line: &Line| matches!(line, Line::Row(index) if rows[*index].goes.is_some());
        let focused = lines.iter().position(|line| {
            linked(line) && matches!(line, Line::Row(index) if ui.touch(&rows[*index].open()).focus)
        });
        if let Some(at) = focused {
            let first = lines.iter().position(linked) == Some(at);
            let final_one = lines.iter().rposition(linked) == Some(at);
            let end = at + 1 + usize::from(double);
            offset = match (first, final_one) {
                (true, _) if end <= fit => 0,
                (_, true) if last <= at => last,
                _ => offset.clamp(end.saturating_sub(fit), at),
            };
        }
    }
    ui.memory.set_scroll(LIST, offset);
    let overflow = lines.len() > fit;
    if overflow {
        ui.hits.wheel(inner, LIST);
    }
    let text_area = layout::right(inner, if overflow { 2 } else { 0 }).0;
    for (at, line) in lines.iter().enumerate() {
        let slot = at.checked_sub(offset).filter(|slot| *slot < fit);
        let Some(slot) = slot.and_then(|slot| u16::try_from(slot).ok()) else {
            if let Line::Row(index) = line
                && rows[*index].goes.is_some()
            {
                ui.hits.press(Rect::default(), rows[*index].open());
            }
            continue;
        };
        let on = layout::row(text_area, slot);
        match *line {
            Line::Blank => {}
            Line::Rule => ui.rule(on),
            Line::Head(index) => {
                ui.text(on, &rows[index].section.title(), Tone::Ink.bold());
            }
            Line::Row(index) => row(ui, on, rows[index], &columns),
            Line::More(index) => more(ui, on, rows[index]),
        }
    }
    if overflow {
        let bar = layout::right(inner, 1).1;
        ui.scrollbar(bar, offset, fit, lines.len());
    }
}

fn target(ui: &mut Ui, area: Rect, row: &Row) {
    if row.goes.is_none() {
        return;
    }
    let wide = Rect {
        x: area.x - 1,
        width: area.width + 2,
        ..area
    };
    let touch = ui.touch(&row.open());
    if touch.hover || touch.pressed {
        ui.fill(wide, crate::tui::ui::Fill::Hover);
    }
    ui.target(wide, row.open());
}

struct Columns {
    double: bool,
    kinds: bool,
}

impl Columns {
    fn of(width: u16, rows: &[&Row]) -> Self {
        let cut = |kinds: bool, who: u16| {
            let kinds = if kinds { KIND + 2 } else { 0 };
            rows.iter().any(|row| {
                let says = text::width(&row.who).min(who) + 1 + text::width(&row.says);
                8 + 3 + says + kinds + 2 + LINK > width
            })
        };
        Self {
            double: width < 66 || (width < 94 && cut(false, u16::MAX)),
            kinds: width >= 94 && !cut(true, 24),
        }
    }
}

fn row(ui: &mut Ui, area: Rect, row: &Row, columns: &Columns) {
    target(ui, area, row);
    let mut rest = area;
    if !columns.double {
        let (time, after) = layout::left(rest, 8);
        ui.right(time, &row.time, Tone::Mute);
        rest = layout::left(after, 3).1;
        let (before, link) = layout::right(rest, LINK);
        if let Some((label, _)) = &row.goes {
            go(ui, link, row, label);
        }
        rest = layout::right(before, 2).0;
        if columns.kinds {
            let (before, kind) = layout::right(rest, KIND);
            let tone = if row.kind == Kind::NeedsYou {
                Tone::Flag
            } else {
                Tone::Mute
            };
            ui.text(kind, row.kind.name(), tone);
            rest = layout::right(before, 2).0;
        }
    }
    let says = format!(" {}", row.says);
    let who = text::fit(
        &row.who,
        rest.width.saturating_sub(text::width(&says)).max(12),
    );
    ui.spans(rest, &[(&who, Tone::Ink.bold()), (&says, Tone::Ink.into())]);
}

fn go(ui: &mut Ui, area: Rect, row: &Row, label: &str) {
    if row.kind == Kind::NeedsYou {
        ui.button(area, label, Look::Plain, row.open());
    } else {
        ui.right(area, label, Tone::Sky);
    }
}

fn more(ui: &mut Ui, area: Rect, row: &Row) {
    target(ui, area, row);
    let label = row.goes.as_ref().map_or("", |(label, _)| *label);
    let width = ui.right(area, label, Tone::Sky);
    ui.text(layout::right(area, width + 1).0, &row.time, Tone::Mute);
}

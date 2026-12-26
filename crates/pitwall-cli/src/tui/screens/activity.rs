mod rows;
mod side;
#[cfg(test)]
mod tests;

use std::path::PathBuf;

use pitwall_cli::clock::Clock;
use pitwall_core::history::{self, LastSeen};
use pitwall_core::snapshot::ProcKey;
use pitwall_core::units::UnixMillis;
use ratatui::layout::Rect;

use super::{Demand, World, words};
use crate::tui::actions::Action;
use crate::tui::errands::{About, News};
use crate::tui::ui::{Cols, Kind as Look, Surface, Tone, Ui, layout, text};
use rows::{Kind, Row};

pub const LIST: &str = "activity";
const SIDE: u16 = 56;
const LINK: u16 = 17;
const KIND: u16 = 12;

pub struct State {
    before: Option<LastSeen>,
    saved: Option<LastSeen>,
    only: Option<Kind>,
    going: Option<ProcKey>,
    clock: Clock,
    store: Option<PathBuf>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            before: None,
            saved: None,
            only: None,
            going: None,
            clock: Clock::default(),
            store: if cfg!(test) {
                None
            } else {
                history::state_dir()
            },
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Msg {
    Shown,
    Seen,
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
            let store = state.store.as_deref();
            state.before = store.and_then(|dir| history::last_seen_in(dir, UnixMillis::now()));
            state.only = None;
            None
        }
        Msg::Seen => {
            state.mark_seen(world);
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
            let rows = rows::rows(world, state.before, state.clock);
            let row = rows.into_iter().find(|row| row.seq == seq)?;
            row.goes.map(|(_, action)| action)
        }
    }
}

impl State {
    fn mark_seen(&mut self, world: &World) {
        const MINUTE_MS: u64 = 60_000;
        let seen = LastSeen {
            seq: world.snapshot.events.last().map_or(0, |event| event.seq),
            at: world.now(),
        };
        let recent = |saved: LastSeen| seen.at.0.abs_diff(saved.at.0) < MINUTE_MS;
        if self
            .saved
            .is_some_and(|saved| saved.seq >= seen.seq && recent(saved))
        {
            return;
        }
        let store = self.store.as_deref();
        if store.is_none_or(|dir| history::mark_seen_in(dir, seen.seq, seen.at).is_ok()) {
            self.saved = Some(seen);
        }
    }

    pub fn shows_all(&self) -> bool {
        self.only.is_none()
    }

    #[cfg(test)]
    pub fn saved(&self) -> Option<u64> {
        self.saved.map(|saved| saved.seq)
    }
}

pub fn draw(ui: &mut Ui, area: Rect, state: &State, world: &World) {
    let area = ui.at_least(area, 16);
    let mut rows = rows::rows(world, state.before, state.clock);
    for (label, action) in rows.iter_mut().filter_map(|row| row.goes.as_mut()) {
        if matches!(action, Action::Jump(agent) if state.going == Some(*agent)) {
            *label = "Going…";
        }
    }
    let (title, notes) = headline(&rows, state, world);
    let notes: Vec<&str> = notes.iter().map(String::as_str).collect();
    let body = ui.headline(area, &title, Tone::Ink, &notes);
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

fn headline(rows: &[Row], state: &State, world: &World) -> (String, Vec<String>) {
    let fresh: Vec<&Row> = rows.iter().filter(|row| row.new).collect();
    let events = |rows: &[&Row]| rows.iter().map(|row| row.times.len()).sum::<usize>();
    let Some(before) = state.before else {
        return if rows.is_empty() {
            ("Nothing has happened yet".into(), Vec::new())
        } else {
            let all = events(&rows.iter().collect::<Vec<_>>());
            let things = if all == 1 { "thing" } else { "things" };
            let title = format!("{all} {things} happened in the last 7 days");
            (
                title,
                vec!["The next time you look, new ones are marked.".into()],
            )
        };
    };
    let earliest = fresh.iter().flat_map(|row| &row.times).min();
    let agrees = before.at <= world.now() && earliest.is_none_or(|at| *at >= before.at);
    let looked = words::moment(state.clock, before.at, world.now());
    let mut notes = Vec::new();
    notes.extend(agrees.then(|| format!("You last looked {looked}.")));
    let waiting = fresh
        .iter()
        .filter(|row| row.kind == Kind::NeedsYou)
        .count();
    let of_them = match (waiting, events(&fresh)) {
        (0, _) => None,
        (1, 1) => Some("It is an agent waiting for you.".into()),
        (1, _) => Some("One of them is an agent waiting for you.".into()),
        (n, all) if n == all => Some("All of them are agents waiting for you.".into()),
        (n, _) => {
            let few = [
                "Two", "Three", "Four", "Five", "Six", "Seven", "Eight", "Nine",
            ];
            let n = few.get(n - 2).map_or(n.to_string(), |n| n.to_string());
            Some(format!("{n} of them are agents waiting for you."))
        }
    };
    notes.extend(of_them);
    let title = match events(&fresh) {
        0 => "Nothing new since you last looked".into(),
        1 => "1 new thing since you last looked".into(),
        n => format!("{n} new things since you last looked"),
    };
    (title, notes)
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
    let marks = rows.iter().any(|row| row.new);
    let columns = Columns::of(area.width.saturating_sub(6), marks, rows);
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
    marks: bool,
    kinds: bool,
    ago: bool,
}

impl Columns {
    fn of(width: u16, marks: bool, rows: &[&Row]) -> Self {
        let cut = |kinds: bool, who: u16| {
            let kinds = if kinds { KIND + 2 } else { 0 };
            let before = if marks { 6 + 12 } else { 8 } + 3;
            rows.iter().any(|row| {
                let ago = row.ago.as_ref().filter(|_| width >= 84);
                let ago = ago.map_or(0, |ago| text::width(ago) + 2);
                let says = text::width(&row.who).min(who) + 1 + text::width(&row.says);
                before + says + ago + kinds + 2 + LINK > width
            })
        };
        Self {
            double: width < 66 || (width < 94 && cut(false, u16::MAX)),
            marks,
            kinds: width >= 94 && !cut(true, 24),
            ago: width >= 84,
        }
    }
}

fn row(ui: &mut Ui, area: Rect, row: &Row, columns: &Columns) {
    target(ui, area, row);
    let mut rest = area;
    if !columns.double {
        if columns.marks {
            mark(ui, area, row);
            rest = layout::left(rest, 6).1;
        }
        let (time, after) = layout::left(rest, if columns.marks { 12 } else { 8 });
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
        if let Some(ago) = row.ago.as_ref().filter(|_| columns.ago) {
            let width = text::width(ago);
            ui.right(rest, ago, Tone::Mute);
            rest = layout::right(rest, width + 2).0;
        }
    }
    let says = format!(" {}", row.says);
    let who = text::fit(
        &row.who,
        rest.width.saturating_sub(text::width(&says)).max(12),
    );
    ui.spans(rest, &[(&who, Tone::Ink.bold()), (&says, Tone::Ink.into())]);
}

fn mark(ui: &mut Ui, area: Rect, row: &Row) {
    let tone = row.tone();
    if row.new {
        ui.spans(area, &[("● ", tone.into()), ("New", tone.bold())]);
    }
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
    let ago = row.ago.as_ref().map(|ago| format!("  {ago}"));
    let when = format!("{}{}", row.time, ago.unwrap_or_default());
    let used = if row.new { 7 } else { 0 };
    mark(ui, area, row);
    let rest = layout::left(layout::right(area, width + 1).0, used).1;
    ui.text(rest, &when, Tone::Mute);
}

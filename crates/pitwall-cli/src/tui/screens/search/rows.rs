use pitwall_core::snapshot::{Activity, Session, SessionState};
use ratatui::layout::Rect;
use ratatui::style::Modifier;

use super::find::{self, Library, Row, Subject};
use super::state::{Msg, Results};
use crate::tui::actions::Action;
use crate::tui::screens::words;
use crate::tui::ui::text::{self, width};
use crate::tui::ui::{Corner, Fill, Kind, Surface, TextEdit, Tone, Ui, Underlay, layout};

pub const ID: &str = "search";
pub const LOOKING: &str = "Still looking through your programs…";

pub fn choose(subject: &Subject) -> Action {
    Action::Search(Msg::Choose(subject.clone()))
}

pub fn edit(edit: TextEdit) -> Action {
    Action::Search(Msg::Query(edit))
}

pub enum Block<'a> {
    Note(&'a str),
    Heading(&'static str),
    Rule,
    Gap,
    Best(&'a Subject),
    Plain(&'a Subject),
}

fn height(block: &Block, room: Room) -> u16 {
    let session = |s: &Subject| matches!(s, Subject::Session(_) | Subject::StopSession(_));
    match block {
        Block::Best(subject) if session(subject) && room.tall => 5,
        Block::Best(subject) | Block::Plain(subject) if session(subject) => 2,
        Block::Best(_) | Block::Plain(_) => 1 + u16::from(room.slim),
        _ => 1,
    }
}

#[derive(Clone, Copy)]
pub struct Room {
    pub slim: bool,
    pub tall: bool,
    pub airy: bool,
}

#[derive(Clone, Copy)]
pub struct Look<'a> {
    pub library: &'a Library<'a>,
    pub room: Room,
}

pub fn details(subject: &Subject, library: &Library, room: Room) -> Option<Action> {
    let Subject::Session(key) = subject else {
        return None;
    };
    let goes = library.world.session(*key).is_some_and(find::can_go);
    (goes && !room.slim).then_some(Action::Search(Msg::Details(*key)))
}

pub fn length(blocks: &[Block], room: Room) -> u16 {
    let rows = blocks.iter().map(|block| height(block, room));
    rows.fold(0, u16::saturating_add)
}

pub fn result_blocks(results: &Results, room: Room) -> Vec<Block<'_>> {
    let mut blocks = Vec::new();
    let mut last = None;
    for (index, (section, subject)) in results.list.iter().enumerate() {
        if last != Some(*section) {
            if last.is_some() {
                blocks.extend([Block::Gap, Block::Rule]);
            }
            blocks.push(Block::Heading(section.title()));
            blocks.extend(room.airy.then_some(Block::Gap));
        } else if room.tall {
            blocks.push(Block::Gap);
        }
        last = Some(*section);
        blocks.push(if index == 0 {
            Block::Best(subject)
        } else {
            Block::Plain(subject)
        });
    }
    if results.noted {
        blocks.push(Block::Gap);
        blocks.push(match (results.looking, results.more) {
            (true, _) => Block::Note(LOOKING),
            (false, true) => Block::Note("More match. Keep typing to narrow them."),
            (false, false) => Block::Gap,
        });
    } else if results.looking {
        blocks.push(Block::Note(LOOKING));
    }
    blocks
}

pub fn draw_blocks(ui: &mut Ui, area: Rect, blocks: &[Block], look: Look, best: Option<&Subject>) {
    let room = look.room;
    let tops: Vec<u16> = blocks
        .iter()
        .scan(0u16, |y, block| {
            let top = *y;
            *y = y.saturating_add(height(block, room));
            Some(top)
        })
        .collect();
    let content = length(blocks, room);
    let last = content.saturating_sub(area.height);
    let mut offset = u16::try_from(ui.memory.scroll(ID))
        .unwrap_or(u16::MAX)
        .min(last);
    if ui.memory.reveal {
        let focused = blocks.iter().zip(&tops).find(|(block, _)| match block {
            Block::Best(s) | Block::Plain(s) => {
                let more = details(s, look.library, room);
                ui.touch(&choose(s)).focus || more.is_some_and(|more| ui.touch(&more).focus)
            }
            _ => false,
        });
        if ui.touch(&edit(TextEdit::Focus)).focus {
            offset = 0;
        } else if let Some((block, top)) = focused {
            let first = top
                .saturating_add(height(block, room))
                .saturating_sub(area.height);
            offset = offset.clamp(first.min(*top), *top);
        }
    }
    ui.memory.set_scroll(ID, usize::from(offset));
    ui.hits.wheel(area, ID);
    let (list, bar) = layout::right(area, u16::from(last > 0));
    if last > 0 {
        ui.scrollbar(
            bar,
            usize::from(offset),
            usize::from(area.height),
            usize::from(content),
        );
    }
    for (block, top) in blocks.iter().zip(tops) {
        let rows = height(block, room);
        if top < offset || top + rows > offset + area.height {
            continue;
        }
        let slot = Rect {
            y: area.y + top - offset,
            height: rows,
            ..list
        };
        match block {
            Block::Note(says) => {
                ui.text(slot, says, Tone::Ink);
            }
            Block::Heading(title) => {
                ui.text(slot, title, Tone::Mute);
            }
            Block::Rule => ui.rule(slot),
            Block::Gap => {}
            Block::Best(s) | Block::Plain(s) => {
                draw_result(ui, slot, s, look, best == Some(*s));
            }
        }
    }
}

fn draw_result(ui: &mut Ui, area: Rect, subject: &Subject, look: Look, best: bool) {
    let Look { library, room } = look;
    let Some(row) = library.row(subject) else {
        ui.text(layout::left(area, 2).1, "This has closed.", Tone::Mute);
        if ui.touch(&choose(subject)).focus {
            ui.ring(area);
        }
        return;
    };
    let action = choose(subject);
    let chosen = best && ui.touch(&edit(TextEdit::Focus)).focus;
    let card = area.height == 5;
    let touch = ui.touch(&action);
    if card {
        ui.card(area, Surface::Raised);
    } else if touch.hover || touch.pressed || best {
        ui.fill(area, Fill::Raised);
    }
    ui.target(area, action.clone());
    if chosen {
        ui.ring(area);
    }
    let mut inside = layout::right(layout::left(area, 2).1, 2).0;
    if card {
        inside = layout::bottom(layout::top(inside, 1).1, 1).0;
    }
    let session = match subject {
        Subject::Session(key) | Subject::StopSession(key) => library.world.session(*key),
        _ => None,
    };
    match session {
        Some(session) => {
            draw_session(ui, inside, subject, session, &row, look, best);
        }
        None => {
            let (title, does) = if room.slim {
                (layout::row(inside, 0), layout::row(inside, 1))
            } else {
                let named = width(&row.title) + 1 + width(&row.rest) + 2;
                let left = inside.width.saturating_sub(named).max(inside.width / 2);
                let (title, does) = layout::right(inside, width(&row.does).min(left));
                (layout::right(title, 1).0, does)
            };
            draw_marked(ui, title, &row, &library.terms);
            if room.slim {
                ui.text(does, &row.does, Tone::Mute);
            } else {
                ui.right(does, &row.does, Tone::Mute);
            }
        }
    }
}

fn draw_session(
    ui: &mut Ui,
    area: Rect,
    subject: &Subject,
    session: &Session,
    row: &Row,
    look: Look,
    best: bool,
) {
    let Look { library, room } = look;
    let stopping = matches!(subject, Subject::StopSession(_));
    let goes = !stopping && find::can_go(session);
    let label = match (stopping, goes) {
        (true, _) => "Stop it…",
        (false, true) => "Go to it",
        (false, false) => "Details",
    };
    let card = area.height == 3;
    let more_action = details(subject, library, room);
    let (rest, more) = layout::right(area, if more_action.is_some() { 13 } else { 0 });
    let (words_at, button) = layout::right(rest, if room.slim { 12 } else { 16 });
    let words_at = layout::right(words_at, 2).0;
    let button = if card { button } else { layout::row(button, 0) };
    if let Some(action) = more_action {
        let more = layout::left(more, 1).1;
        if card {
            let hover = ui.touch(&action).hover;
            draw_face(ui, more, "Details", Fill::Hover, hover);
            ui.target(more, action);
        } else {
            let more = layout::left(layout::row(more, 0), 3).1;
            ui.button(more, "Details", Kind::Link, action);
        }
    }
    let hover = ui.touch(&choose(subject)).hover;
    let lit = card || hover || best;
    let fill = match (goes && card, lit) {
        (true, _) => Fill::Flag,
        (false, true) => Fill::Hover,
        (false, false) => Fill::Raised,
    };
    draw_face(ui, button, label, fill, hover);
    draw_marked(ui, layout::row(words_at, 0), row, &library.terms);
    let now = library.world.now();
    let (doing, tone) = words::doing(session, now);
    let waited = match &session.state {
        SessionState::Live {
            activity: Activity::Waiting { since, .. },
        } => {
            format!(" {}", words::duration(now.0.saturating_sub(since.0)))
        }
        _ => String::new(),
    };
    let pen = if waited.is_empty() {
        tone.into()
    } else {
        tone.bold()
    };
    ui.spans(
        layout::row(words_at, 1),
        &[(&doing, pen), (&waited, Tone::Mute.into())],
    );
    if card {
        let field = ui.touch(&edit(TextEdit::Focus)).focus;
        let enter = field || ui.touch(&choose(subject)).focus;
        let press = if enter { "Enter" } else { "A click" };
        ui.text(
            layout::row(words_at, 2),
            &format!("{press} {}", row.does),
            Tone::Mute,
        );
    }
}

fn draw_face(ui: &mut Ui, area: Rect, label: &str, fill: Fill, hover: bool) {
    let area = ui.clip(area);
    if area.is_empty() {
        return;
    }
    let (outside, style) = (ui.bg_at(area.x, area.y), ui.theme.fill(fill));
    ui.fill(area, fill);
    ui.under.push(Underlay::Box {
        area,
        fill: style.bg.unwrap_or_default(),
        outside,
        border: None,
        corner: Corner::Button,
    });
    let style = if hover {
        style.add_modifier(Modifier::BOLD | Modifier::UNDERLINED)
    } else {
        style
    };
    let label = text::fit(label, area.width);
    let x = area.x + (area.width - width(&label)) / 2;
    ui.put(x, area.y + area.height / 2, &label, style);
}

fn draw_marked(ui: &mut Ui, area: Rect, row: &Row, terms: &[String]) {
    let used = ui.spans(area, &[(&row.title, Tone::Ink.bold())]);
    let rest_at = layout::left(area, used + 1).1;
    ui.spans(rest_at, &[(&row.rest, Tone::Mute.into())]);
    let marked = ui.theme.fill(Fill::Hover).bg.unwrap_or_default();
    for (text, at) in [(&row.title, area), (&row.rest, rest_at)] {
        for (place, _) in terms.iter().filter_map(|term| find::place(text, term)) {
            let before: String = text.chars().take(place.start).collect();
            let hit: String = text.chars().skip(place.start).take(place.len()).collect();
            let shown = at.width.saturating_sub(u16::from(width(text) > at.width));
            let (from, to) = (
                width(&before).min(shown),
                (width(&before) + width(&hit)).min(shown),
            );
            for x in at.x + from..at.x + to {
                let cell = &mut ui.buf[(x, at.y)];
                cell.modifier |= Modifier::UNDERLINED | Modifier::BOLD;
                if !ui.theme.outlined() {
                    cell.bg = marked;
                }
            }
        }
    }
}

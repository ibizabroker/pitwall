use ratatui::layout::Rect;

use super::find::{self, Library, Subject};
use super::rows::{
    Block, ID, Look, Room, choose, details, draw_blocks, edit, length, result_blocks,
};
use super::state::{Results, State};
use crate::tui::actions::Action;
use crate::tui::screens::World;
use crate::tui::ui::text::{self, width};
use crate::tui::ui::{Cols, Kind, TextEdit, Tone, Ui, layout};

const EMPTY: &str = "Find an agent, app, screen or action";

pub fn draw(ui: &mut Ui, _area: Rect, state: &State, world: &World) {
    let library = state.library(world);
    let results = state.search(&library);
    let most = if ui.size.tall { 68 } else { 29 };
    let most = most.min(ui.size.height.saturating_sub(2));
    let cols = if ui.size.cols == Cols::Large { 104 } else { 82 };
    let room = Room {
        slim: ui.size.width < 68,
        tall: most >= 20,
        airy: most >= 29,
    };
    let best = results.list.first().map(|(_, subject)| subject);
    let suggested: Vec<Subject> = match (results.missed, state.stopping) {
        (false, _) => Vec::new(),
        (true, true) => vec![Subject::Everything],
        (true, false) => find::screens().collect(),
    };
    let missing = missing(state, best.is_some());
    let (field_rows, space) = if room.tall { (3, 1) } else { (1, 0) };
    let around = field_rows + space + 4;
    let mut blocks = Vec::new();
    if results.missed {
        let heading = Block::Heading("You can go to");
        blocks.extend([Block::Note(&missing), Block::Gap, heading]);
        blocks.extend(room.airy.then_some(Block::Gap));
        blocks.extend(suggested.iter().map(Block::Plain));
        if best.is_some() {
            blocks.extend([Block::Gap, Block::Rule]);
        }
    }
    let roomy = result_blocks(&results, room);
    let scrolls = length(&roomy, room).saturating_add(around) > most;
    blocks.extend(if scrolls && library.terms.is_empty() {
        let close = Room {
            airy: false,
            ..room
        };
        result_blocks(&results, close)
    } else {
        roomy
    });

    let height = length(&blocks, room).saturating_add(around);
    let inner = ui.dialog_within(cols, height, most);
    let (field, rest) = layout::top(inner, field_rows);
    let (body, hint) = layout::bottom(layout::top(rest, 1).1, 1);
    let body = layout::bottom(body, space).0;

    name_targets(ui, &results, &suggested, &library, room);
    let counted = (!results.looking || results.total > 0).then_some(results.total);
    draw_field(ui, field, state, counted);
    ui.prefer(edit(TextEdit::Focus));
    if state.first_draw() {
        ui.memory.set_scroll(ID, 0);
    }
    let look = Look {
        library: &library,
        room,
    };
    draw_blocks(ui, body, &blocks, look, best);
    let keys = match (best.is_some(), room.slim) {
        (true, false) => "↑ ↓ to choose   Enter to do it   Esc to close",
        (true, true) => "↑ ↓ choose   Enter do it",
        (false, false) => "Try part of a project, app or screen name.",
        (false, true) => "Try part of a name.",
    };
    ui.text(hint, keys, Tone::Mute);
}

fn missing(state: &State, turned_up: bool) -> String {
    let query = state.query.trim();
    match (turned_up, state.stopping) {
        (true, _) => "Something with that name just opened. It is below.".into(),
        (false, true) if query.is_empty() => "No session is open now.".into(),
        (false, true) => format!("No open session is called “{query}”."),
        (false, false) => format!("Nothing here is called “{query}”."),
    }
}

fn name_targets(
    ui: &mut Ui,
    results: &Results,
    suggested: &[Subject],
    library: &Library,
    room: Room,
) {
    let subjects = || results.list.iter().map(|(_, subject)| subject);
    if let Some(best) = subjects().next() {
        ui.hits.press(Rect::default(), choose(best));
    }
    ui.hits.edit(Rect::default(), edit);
    for subject in suggested.iter().chain(subjects().skip(1)) {
        ui.hits.press(Rect::default(), choose(subject));
    }
    for action in subjects().filter_map(|s| details(s, library, room)) {
        ui.hits.press(Rect::default(), action);
    }
}

fn draw_field(ui: &mut Ui, area: Rect, state: &State, total: Option<usize>) {
    let (field, close) = layout::right(area, 9);
    let field = layout::right(field, 1).0;
    let placeholder = if state.stopping {
        "Which session?"
    } else {
        EMPTY
    };
    ui.text_field(field, &state.query, placeholder, edit);
    ui.button(close, "Close", Kind::Plain, Action::Back);
    let count = match total {
        None => return,
        Some(1) => "1 match".to_string(),
        Some(n) => format!("{} matches", crate::tui::screens::words::whole(n)),
    };
    let used = width(&text::clean(&state.query)) + 8;
    if !state.query.trim().is_empty() && used + width(&count) < field.width {
        let line = layout::right(layout::row(field, field.height / 2), 2).0;
        ui.right(line, &count, Tone::Mute);
    }
}

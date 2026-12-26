use ratatui::layout::Rect;

use crate::config::Change;
use crate::tui::actions::Action;
use crate::tui::screens::words::rows as rows_of;
use crate::tui::ui::text::width;
use crate::tui::ui::{Kind, Tone, Ui, layout};

pub const HELD: &str =
    "You started pitwall with an option for this. A choice here is saved for next time.";
pub const HELD_ONCE: &str =
    "You started pitwall with an option for this. The tick marks what is saved.";
const WIDEST: u16 = 24;
const SWITCH: u16 = 9;

#[derive(Clone, Copy)]
pub struct Room {
    pub width: u16,
    pub tall: bool,
}

impl Room {
    pub fn button(self) -> u16 {
        if self.tall { 3 } else { 1 }
    }
}

pub struct Choice {
    pub label: String,
    pub on: bool,
    pub busy: bool,
    pub action: Action,
}

pub fn pick(label: &str, on: bool, change: Change) -> Choice {
    Choice {
        label: label.into(),
        on,
        busy: false,
        action: Action::Save(change),
    }
}

pub struct Group {
    pub title: &'static str,
    pub says: String,
    pub held: Option<&'static str>,
    pub choices: Vec<Choice>,
    pub inline: bool,
}

impl Group {
    fn beside(&self, room: Room) -> u16 {
        let count = u16::try_from(self.choices.len()).unwrap_or(0);
        let switch = count * (SWITCH + 1) + 1;
        if self.inline && width(self.title) + switch <= room.width {
            switch
        } else {
            0
        }
    }

    fn words(&self, room: Room) -> u16 {
        let switch = if room.tall { self.beside(room) } else { 0 };
        room.width - switch
    }
}

pub fn group_rows(group: &Group, room: Room) -> u16 {
    let columns = group.words(room);
    let held = group.held.map_or(0, |note| rows_of(note, columns));
    let words = 1 + rows_of(&group.says, columns) + held;
    if group.beside(room) > 0 {
        words.max(room.button())
    } else {
        words + 1 + grid_rows(&group.choices, room)
    }
}

fn across(choices: &[Choice], columns: u16) -> u16 {
    let count = u16::try_from(choices.len()).unwrap_or(1).max(1);
    let widest = choices.iter().map(|c| width(&c.label)).max().unwrap_or(0) + 3;
    ((columns + 1) / (widest + 1)).clamp(1, count)
}

pub fn grid_rows(choices: &[Choice], room: Room) -> u16 {
    let rows = choices.len().div_ceil(across(choices, room.width).into());
    (u16::try_from(rows).unwrap_or(1) * (room.button() + 1)).saturating_sub(1)
}

pub fn draw_grid(ui: &mut Ui, area: Rect, choices: &[Choice], room: Room) {
    let across = across(choices, area.width);
    let most = across * (WIDEST + 1) - 1;
    let mut rest = layout::left(area, most).0;
    for line in choices.chunks(across.into()) {
        let slots = layout::columns(layout::top(rest, room.button()).0, across, 1);
        for (choice, slot) in line.iter().zip(slots) {
            draw_choice(ui, slot, choice);
        }
        rest = layout::top(rest, room.button() + 1).1;
    }
}

pub fn draw_group(ui: &mut Ui, area: Rect, group: &Group, room: Room) {
    ui.text(layout::row(area, 0), group.title, Tone::Ink.bold());
    let words = layout::left(layout::top(area, 1).1, group.words(room)).0;
    let used = ui.paragraph(words, &group.says, Tone::Mute);
    if let Some(note) = group.held {
        ui.paragraph(layout::top(words, used).1, note, Tone::Flag);
    }
    if group.beside(room) == 0 {
        let rows = grid_rows(&group.choices, room);
        draw_grid(ui, layout::bottom(area, rows).1, &group.choices, room);
        return;
    }
    let switch = layout::right(area, group.beside(room) - 2).1;
    let slots = layout::columns(layout::top(switch, room.button()).0, 2, 1);
    for (choice, slot) in group.choices.iter().zip(slots) {
        draw_choice(ui, slot, choice);
    }
}

pub fn draw_choice(ui: &mut Ui, area: Rect, choice: &Choice) {
    let tick = match (choice.busy, choice.on) {
        (true, _) => "… ",
        (false, true) => "✓ ",
        (false, false) => "",
    };
    let label = format!("{tick}{}", choice.label);
    let kind = if choice.on { Kind::Chosen } else { Kind::Plain };
    ui.button(area, &label, kind, choice.action.clone());
}

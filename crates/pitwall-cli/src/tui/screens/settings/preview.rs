use ratatui::layout::Rect;

use super::choice::{HELD, Room, draw_choice, draw_grid, grid_rows, pick};
use super::groups::{images, title as name_of};
use super::{State, THEMES};
use crate::config::{Change, Setting};
use crate::tui::screens::{World, words};
use crate::tui::ui::theme::{Depth, Look};
use crate::tui::ui::{Fill, Surface, Theme, Tone, Ui, Underlay, layout};

const FEW: &str = "The first two looks need more colours than there are here.";

struct Plan {
    room: Room,
    picture: Option<u16>,
    beside: bool,
    images_on_top: bool,
    note: Option<String>,
}

impl Plan {
    fn of(ui: &Ui, width: u16, world: &World, tall: bool) -> Self {
        let held = |setting| world.config.overridden(setting);
        let few = matches!(ui.theme.depth(), Depth::Basic | Depth::Mono);
        Self {
            room: Room {
                width: width.saturating_sub(4),
                tall,
            },
            picture: (width >= 84 && ui.size.height >= 30).then_some(if tall { 9 } else { 7 }),
            beside: width >= 72,
            images_on_top: width >= 96,
            note: match (held(Setting::Theme), held(Setting::Graphics)) {
                (true, _) => Some(HELD.into()),
                (_, true) => Some(format!("Images: {HELD}")),
                _ => few.then(|| FEW.into()),
            },
        }
    }

    fn note_rows(&self) -> u16 {
        let rows = |note: &String| words::rows(note, self.room.width);
        self.note.as_ref().map_or(0, rows)
    }

    fn slot(&self) -> u16 {
        self.picture.map_or(0, |rows| rows + 1) + self.room.button()
    }

    fn looks(&self) -> u16 {
        if self.beside { self.slot() } else { 5 }
    }
}

pub fn rows(ui: &Ui, width: u16, world: &World, tall: bool) -> u16 {
    let plan = Plan::of(ui, width, world, tall);
    let images = if plan.images_on_top {
        0
    } else {
        2 + grid_rows(&images(world.config), plan.room)
    };
    4 + plan.note_rows() + plan.looks() + images
}

pub fn draw(ui: &mut Ui, area: Rect, state: &State, world: &World, tall: bool) {
    let plan = Plan::of(ui, area.width, world, tall);
    let inner = ui.card(area, Surface::Card);
    let title = layout::row(inner, 0);
    ui.text(
        layout::left(title, 6).0,
        name_of(Setting::Theme),
        Tone::Ink.bold(),
    );
    let mut body = layout::top(inner, 1).1;
    if let Some(note) = &plan.note {
        let used = ui.paragraph(body, note, Tone::Flag);
        body = layout::top(body, used).1;
    }
    let (looks, below) = layout::top(layout::top(body, 1).1, plan.looks());
    let slots = if plan.beside {
        layout::columns(looks, 3, 2)
    } else {
        layout::bands(looks, 3, 1)
    };
    for ((name, theme), slot) in THEMES.into_iter().zip(slots) {
        let mut choice = pick(name, world.config.theme == theme, Change::Theme(theme));
        state.mark(std::slice::from_mut(&mut choice));
        let mut button = slot;
        if let Some(rows) = plan.picture {
            let (picture, rest) = layout::top(slot, rows);
            draw_picture(ui, picture, crate::tui::look(theme), world);
            ui.hits.backdrop(ui.clip(picture), choice.action.clone());
            button = layout::top(rest, 1).1;
        }
        draw_choice(ui, button, &choice);
    }
    let mut choices = images(world.config);
    state.mark(&mut choices);
    if plan.images_on_top {
        let flat = Room {
            width: 44,
            tall: false,
        };
        let (words, at) = layout::right(title, flat.width);
        ui.right(
            layout::right(words, 2).0,
            name_of(Setting::Graphics),
            Tone::Mute,
        );
        draw_grid(ui, at, &choices, flat);
    } else {
        ui.text(
            layout::row(below, 1),
            name_of(Setting::Graphics),
            Tone::Mute,
        );
        draw_grid(ui, layout::top(below, 2).1, &choices, plan.room);
    }
}

fn draw_picture(ui: &mut Ui, area: Rect, look: Look, world: &World) {
    let theme = Theme::new(look, ui.theme.depth());
    let waiting = world.snapshot.waiting();
    let first = waiting.first().copied().or(world.snapshot.sessions.first());
    let name = first.map_or("storefront".to_string(), words::session_name);
    let says = match waiting.len() {
        0 => "No agent needs you".to_string(),
        1 => "1 agent needs you".into(),
        n => format!("{n} agents need you"),
    };
    let mut small = Ui {
        buf: &mut *ui.buf,
        theme: &theme,
        tier: ui.tier,
        size: ui.size,
        hits: &mut *ui.hits,
        pointer: ui.pointer,
        memory: &mut *ui.memory,
        under: &mut *ui.under,
        extent: 0,
        marks: Vec::new(),
        told: None,
    };
    let inner = small.card(area, Surface::Card);
    if !theme.outlined() {
        small.fill(area, Fill::Page);
        let page = theme.fill(Fill::Page).bg.unwrap_or_default();
        if let Some(Underlay::Box { fill, .. }) = small.under.last_mut() {
            *fill = page;
        }
    }
    let mut tabs = vec![
        ("pitwall", Tone::Flag.bold()),
        ("  Agents", Tone::Ink.bold()),
    ];
    if inner.width >= 31 {
        tabs.insert(1, ("  Machine", Tone::Mute.into()));
    }
    let used = small.spans(layout::row(inner, 0), &tabs);
    let flag = theme.fill(Fill::Flag);
    if !waiting.is_empty() {
        let count = format!(" {} ", waiting.len());
        small.put(inner.x + used + 1, inner.y, &count, flag);
    }
    small.text(layout::row(inner, 1), &says, Tone::Ink.bold());
    let card = small.card(layout::top(inner, 2).1, Surface::Card);
    let (words, button) = layout::right(card, 10);
    let middle = card.height / 2;
    let name_at = layout::row(layout::right(words, 1).0, middle);
    small.text(name_at, &name, Tone::Ink);
    small.fill(button, Fill::Flag);
    small.put(button.x + 1, button.y + middle, "Go to it", flag);
}

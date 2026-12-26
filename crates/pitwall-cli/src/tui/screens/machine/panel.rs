use pitwall_core::snapshot::ProcScope;
use ratatui::layout::Rect;

use super::super::{View, World};
use super::users::{Leftovers, Resource, User, most};
use crate::tui::actions::Action;
use crate::tui::ui::text::width;
use crate::tui::ui::{Fill, Kind, Slim, Tone, Ui, layout};

const LIST_MAX: u16 = 92;
pub const SIDE_MIN: u16 = 72;

pub struct Rows(pub Rect);

impl Rows {
    pub fn take(&mut self, rows: u16) -> Rect {
        let (head, rest) = layout::top(self.0, rows);
        self.0 = rest;
        head
    }

    pub fn left(&self) -> u16 {
        self.0.height
    }
}

pub fn list_rows(users: usize) -> u16 {
    2 + u16::try_from(users.clamp(1, 24)).unwrap_or(24)
}

pub const WHO: &str = "Who is using it";

pub fn list(ui: &mut Ui, area: Rect, panels: &Panels, of: Resource, title: &str) {
    let (users, world) = (panels.users, panels.world);
    let area = layout::left(area, LIST_MAX).0;
    if area.height < 2 {
        return;
    }
    let heading = layout::row(area, 0);
    let (heading, all) = layout::right(heading, 7);
    ui.text(heading, title, Tone::Ink.bold());
    ui.button(all, "See all", Kind::Link, Action::Go(View::Processes));
    let everything = world.snapshot.processes.scope == ProcScope::All;
    let most = if everything {
        most(users, of)
    } else {
        Vec::new()
    };
    let gap = u16::from(area.height > 6);
    let rows = layout::top(area, 1 + gap).1;
    let Some(first) = most.first() else {
        let counted = everything && !world.snapshot.processes.rows.is_empty();
        let why = if counted {
            "Nothing uses much of it now."
        } else {
            "Counting what is open."
        };
        ui.text(layout::row(rows, 0), why, Tone::Mute);
        return;
    };
    let top = first.amount(of).max(f64::MIN_POSITIVE);
    let fit = usize::from(rows.height);
    let pitch = if fit >= most.len() * 2 { 2 } else { 1 };
    let shown = &most[..most.len().min(fit)];
    let widest = |of: &dyn Fn(&User) -> u16| shown.iter().map(|user| of(user)).max().unwrap_or(0);
    let value_width = widest(&|user| width(&user.text(of, world))).max(7);
    let (names, kinds) = (widest(&|u| width(&u.name)), widest(&|u| width(&u.kind)));
    let room = rows.width.saturating_sub(value_width + 2);
    let kind_width = if room >= 38 { kinds.min(24) + 1 } else { 0 };
    let bar_width = match room.saturating_sub(kind_width + names + 3) {
        _ if room < 26 => 0,
        spare => spare.clamp(10, 28),
    };
    for (index, user) in (0..rows.height / pitch).zip(&most) {
        let row = layout::row(rows, index * pitch);
        let edge = Rect {
            x: row.x.saturating_sub(1),
            width: row.width + 2,
            ..row
        };
        let touch = ui.touch(&user.open);
        if touch.hover || touch.pressed {
            ui.fill(edge, Fill::Hover);
        }
        ui.target(edge, user.open.clone());
        let (rest, value) = layout::right(row, value_width);
        let (rest, _) = layout::right(rest, 2);
        let (rest, meter) = layout::right(rest, bar_width);
        let tone = if user.leftover {
            Tone::Flag
        } else {
            Tone::Mint
        };
        ui.slim(meter, Slim::OfLargest((user.amount(of) / top) as f32), tone);
        let rest = layout::right(rest, 2).0;
        let (name, kind) = layout::right(rest, kind_width);
        let name = layout::right(name, u16::from(kind_width > 0)).0;
        ui.text(name, &user.name, Tone::Ink.bold());
        ui.text(kind, &user.kind, Tone::Mute);
        ui.right(value, &user.text(of, world), Tone::Ink);
    }
}

pub fn list_and_side(
    ui: &mut Ui,
    area: Rect,
    side: u16,
    list_of: impl FnOnce(&mut Ui, Rect),
    aside: impl FnOnce(&mut Ui, Rect),
) {
    let (left, right) = layout::right(area, side);
    list_of(ui, layout::right(left, 4).0);
    aside(ui, right);
}

pub struct Panels<'a> {
    pub world: &'a World<'a>,
    pub users: &'a [User],
    pub leftovers: Option<&'a Leftovers>,
}

#[derive(Clone, Copy)]
pub struct Need {
    pub least: u16,
    pub most: u16,
}

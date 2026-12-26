use pitwall_core::snapshot::Session;
use ratatui::layout::Rect;

use super::{State, top};
use crate::tui::actions::Action;
use crate::tui::screens::World;
use crate::tui::ui::{Kind, Ui, layout};

pub fn draw(ui: &mut Ui, area: Rect, session: &Session, state: &State, world: &World) {
    let gap = u16::from(ui.size.height >= 30);
    let rows = top::height(session, state, world, area.width);
    let area = ui.at_least(area, 1 + gap + 4 + rows);
    let (back, area) = layout::top(area, 1 + gap);
    draw_back(ui, back);
    let area = top::draw_headline(ui, area, session, world);
    top::draw(ui, layout::top(area, rows).0, session, state, world);
}

pub fn draw_back(ui: &mut Ui, area: Rect) {
    let at = layout::left(layout::row(area, 0), 10).0;
    ui.button(at, "← Back", Kind::Plain, Action::Back);
}

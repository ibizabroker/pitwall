use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier};

use crate::tui::actions::Action;
use crate::tui::ui::{Corner, Fill, Mark, Surface, Tone, Ui, Underlay, layout, text};

pub fn quiet_danger(ui: &mut Ui, area: Rect, label: &str, on: Fill, action: Action) {
    if area.is_empty() {
        return;
    }
    let outside = ui.bg_at(area.x, area.y);
    let hover = ui.touch(&action).hover;
    let fill = if hover { Fill::Hover } else { on };
    ui.fill(area, fill);
    ui.under.push(Underlay::Box {
        area,
        fill: ui.theme.fill(fill).bg.unwrap_or(Color::Reset),
        outside,
        border: None,
        corner: Corner::Button,
    });
    let shown = text::fit(label, area.width);
    let mut style = ui.theme.pen(Tone::Red);
    if hover {
        style = style.add_modifier(Modifier::BOLD | Modifier::UNDERLINED);
    }
    let x = area.x + (area.width - text::width(&shown)) / 2;
    ui.put(x, area.y + area.height / 2, &shown, style);
    let fits = shown == label;
    ui.marks.push(Mark::Button { area, fits });
    ui.target(area, action);
}

pub struct Item {
    pub rows: u16,
    pub action: Option<Action>,
    pub picked: bool,
}

pub fn stack(
    ui: &mut Ui,
    area: Rect,
    id: &'static str,
    gap: u16,
    items: Vec<Item>,
    mut draw: impl FnMut(&mut Ui, usize, Rect),
) {
    let needs = |from: usize, to: usize| -> u16 {
        let rows: u16 = items[from..to].iter().map(|item| item.rows + gap).sum();
        rows.saturating_sub(gap)
    };
    let total = items.len();
    let last = (0..total)
        .find(|from| needs(*from, total) <= area.height)
        .unwrap_or(total.saturating_sub(1));
    let focused = items
        .iter()
        .position(|item| item.action.as_ref().is_some_and(|a| ui.touch(a).focus));
    let mut offset = ui.memory.scroll(id).min(last);
    if let Some(row) = focused.filter(|_| ui.memory.reveal) {
        offset = offset.min(row);
        while offset < row && needs(offset, row + 1) > area.height {
            offset += 1;
        }
    }
    ui.memory.set_scroll(id, offset);
    let rows_area = if last > 0 {
        ui.hits.wheel(area, id);
        ui.scrollbar(layout::right(area, 1).1, offset, total - last, total);
        layout::right(area, 1).0
    } else {
        area
    };
    let mut y = rows_area.y;
    for (index, item) in items.into_iter().enumerate() {
        let Item {
            rows,
            action,
            picked,
        } = item;
        let fits = y + rows <= rows_area.bottom();
        if index < offset || !fits {
            if let Some(action) = action {
                ui.hits.press(Rect::default(), action);
            }
            if index >= offset {
                y = rows_area.bottom();
            }
            continue;
        }
        let row = Rect {
            y,
            height: rows,
            ..rows_area
        };
        y += rows + gap;
        if picked && rows >= 3 {
            ui.card(row, Surface::Raised);
        } else if picked {
            ui.fill(row, Fill::Raised);
        }
        if let Some(action) = action {
            if ui.touch(&action).hover && !picked {
                ui.fill(row, Fill::Hover);
            }
            ui.target(row, action);
        }
        draw(ui, index, row);
    }
}

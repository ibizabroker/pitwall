use ratatui::layout::Rect;

use super::{Fill, Tone, Ui, layout};
use crate::tui::actions::Action;

pub struct List {
    pub id: &'static str,
    pub row_height: u16,
    pub rows: Vec<Action>,
    pub selected: Option<usize>,
}

impl Ui<'_> {
    pub fn list(&mut self, area: Rect, list: List) -> Vec<(usize, Rect)> {
        let area = self.clip(area);
        let height = list.row_height.max(1);
        let (total, fit) = (list.rows.len(), usize::from(area.height / height));
        let focused = list.rows.iter().position(|row| self.touch(row).focus);
        let mut offset = self.memory.scroll(list.id).min(total.saturating_sub(fit));
        if let Some(row) = focused.filter(|_| self.memory.reveal && fit > 0) {
            offset = offset.clamp((row + 1).saturating_sub(fit), row);
        }
        self.memory.set_scroll(list.id, offset);
        let overflow = total > fit;
        if overflow {
            self.hits.wheel(area, list.id);
        }
        let rows_area = layout::right(area, u16::from(overflow)).0;
        let mut shown = Vec::new();
        for (index, action) in list.rows.into_iter().enumerate() {
            let slot = index.checked_sub(offset).filter(|slot| *slot < fit);
            let Some(slot) = slot.and_then(|slot| u16::try_from(slot).ok()) else {
                self.hits.press(Rect::default(), action);
                continue;
            };
            let row = Rect {
                y: rows_area.y + slot * height,
                height,
                ..rows_area
            };
            let touch = self.touch(&action);
            if touch.hover || touch.pressed {
                self.fill(row, Fill::Hover);
            } else if list.selected == Some(index) {
                self.fill(row, Fill::Raised);
            }
            if touch.focus {
                self.ring(row);
            }
            self.hits.press(row, action);
            shown.push((index, layout::right(layout::left(row, 1).1, 1).0));
        }
        if overflow {
            self.scrollbar(layout::right(area, 1).1, offset, fit, total);
        }
        shown
    }

    pub fn scrollbar(&mut self, area: Rect, offset: usize, visible: usize, total: usize) {
        let area = self.clip(area);
        if area.is_empty() || total == 0 {
            return;
        }
        let rows = usize::from(area.height);
        let thumb = (rows * visible / total).clamp(1, rows);
        let travel = rows - thumb;
        let start = (travel * offset)
            .checked_div(total.saturating_sub(visible))
            .unwrap_or(0);
        for i in 0..rows {
            let on = (start..start + thumb).contains(&i);
            let (symbol, style) = if on {
                ("┃", self.theme.pen(Tone::Mute))
            } else {
                ("│", self.theme.line())
            };
            let y = area.y + u16::try_from(i).unwrap_or(0);
            self.buf[(area.x, y)].set_symbol(symbol).set_style(style);
        }
    }
}

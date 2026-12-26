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

#[cfg(test)]
mod tests {
    use pitwall_core::snapshot::ProcKey;
    use pitwall_core::units::Pid;

    use super::*;
    use crate::tui::ui::Size;
    use crate::tui::ui::testing::Bench;

    fn row(pid: u32) -> Action {
        Action::Session(ProcKey {
            pid: Pid(pid),
            start: 1,
        })
    }

    fn draw(bench: &mut Bench, count: u32) -> Vec<usize> {
        let mut shown = Vec::new();
        bench.draw(Size::of(20, 4), |ui| {
            let rows = (0..count).map(row).collect();
            let list = List {
                id: "rows",
                row_height: 1,
                rows,
                selected: None,
            };
            for (index, area) in ui.list(Rect::new(0, 0, 20, 4), list) {
                ui.text(area, &format!("row {index}"), Tone::Ink);
                shown.push(index);
            }
        });
        shown
    }

    #[test]
    fn a_whole_row_is_one_target_and_hidden_rows_stay_reachable_by_key() {
        let mut bench = Bench::new(20, 4);
        assert_eq!(draw(&mut bench, 10), [0, 1, 2, 3]);
        assert_eq!(bench.lines()[1], " row 1             │");
        assert_eq!(bench.hits.at(0, 2).map(|t| &t.action), Some(&row(2)));
        assert_eq!(bench.hits.at(18, 2).map(|t| &t.action), Some(&row(2)));
        assert_eq!(bench.hits.order().len(), 10);
        assert_eq!(bench.hits.wheel_at(5, 3), Some("rows"));
    }

    #[test]
    fn the_wheel_scrolls_and_stops_at_the_last_row() {
        let mut bench = Bench::new(20, 4);
        bench.memory.wheel("rows", 3);
        assert_eq!(draw(&mut bench, 10), [3, 4, 5, 6]);
        bench.memory.wheel("rows", 300);
        assert_eq!(draw(&mut bench, 10), [6, 7, 8, 9]);
        bench.memory.wheel("rows", -300);
        assert_eq!(draw(&mut bench, 10), [0, 1, 2, 3]);
    }

    #[test]
    fn a_row_focused_by_key_scrolls_into_view_and_follows_its_process() {
        let mut bench = Bench::new(20, 4);
        bench.pointer.focus = Some(row(7));
        bench.memory.reveal = true;
        assert_eq!(draw(&mut bench, 10), [4, 5, 6, 7]);
        assert_eq!(bench.buf[(0, 3)].symbol(), "▌", "the focus mark");
        bench.memory.reveal = false;
        bench.memory.wheel("rows", -4);
        assert_eq!(
            draw(&mut bench, 10),
            [0, 1, 2, 3],
            "the wheel may leave the focus behind"
        );
    }

    #[test]
    fn a_list_that_fits_has_no_scrollbar_and_a_shrunk_one_clamps_its_scroll() {
        let mut bench = Bench::new(20, 4);
        bench.memory.wheel("rows", 6);
        assert_eq!(draw(&mut bench, 3), [0, 1, 2]);
        assert_eq!(bench.lines()[0], " row 0");
        let wheel = bench.hits.wheel_at(5, 1);
        assert_eq!(wheel, None, "the page scrolls instead");
    }
}

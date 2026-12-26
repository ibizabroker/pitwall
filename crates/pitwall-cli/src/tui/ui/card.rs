use ratatui::layout::{Margin, Rect};
use ratatui::style::Color;

use super::gauge::is_chart_edge;
use super::{Corner, Fill, Mark, Tier, Ui, Underlay};
use crate::tui::actions::Action;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Surface {
    Card,
    Flagged,
    Alarm,
    Raised,
}

impl Ui<'_> {
    pub fn card(&mut self, area: Rect, surface: Surface) -> Rect {
        let area = self.clip(area);
        if area.is_empty() {
            return area;
        }
        let outside = self.bg_at(area.x, area.y);
        let fill = match surface {
            Surface::Raised if !self.theme.outlined() => Fill::Raised,
            _ => Fill::Card,
        };
        self.fill(area, fill);
        let flagged = matches!(surface, Surface::Flagged | Surface::Alarm);
        let edge = match surface {
            Surface::Flagged => self.theme.flag_edge(),
            Surface::Alarm => self.theme.alarm_edge(),
            _ => self.theme.line(),
        };
        if self.theme.outlined() {
            self.outline(area, edge);
        } else if flagged && self.tier == Tier::Standard {
            let line = "▔".repeat(usize::from(area.width));
            self.put(area.x, area.y, &line, edge);
        }
        self.under.push(Underlay::Box {
            area,
            fill: self.theme.fill(fill).bg.unwrap_or(Color::Reset),
            outside,
            border: flagged.then(|| edge.fg.unwrap_or(Color::Reset)),
            corner: Corner::Card,
        });
        self.marks.push(Mark::Card(area));
        area.inner(Margin::new(2, 1))
    }

    pub(crate) fn outline(&mut self, area: Rect, style: ratatui::style::Style) {
        if area.width < 2 || area.height < 2 {
            return;
        }
        let (right, bottom) = (area.right() - 1, area.bottom() - 1);
        let bar = "─".repeat(usize::from(area.width - 2));
        self.put(area.x, area.y, &format!("┌{bar}┐"), style);
        self.put(area.x, bottom, &format!("└{bar}┘"), style);
        for y in area.y + 1..bottom {
            self.put(area.x, y, "│", style);
            self.put(right, y, "│", style);
        }
    }

    pub fn dialog(&mut self, width: u16, height: u16) -> Rect {
        self.dialog_within(width, height, height)
    }

    pub fn dialog_within(&mut self, width: u16, height: u16, most: u16) -> Rect {
        let screen = self.buf.area;
        let dim = self.theme.dimmed();
        for y in screen.top()..screen.bottom() {
            for x in screen.left()..screen.right() {
                let cell = &mut self.buf[(x, y)];
                if is_chart_edge(cell, self.theme) {
                    cell.set_symbol("█");
                }
                cell.modifier = ratatui::style::Modifier::empty();
                cell.set_style(dim);
                if matches!(cell.symbol(), "▀" | "▔") {
                    cell.set_symbol(" ");
                }
            }
        }
        self.hits.block();
        self.hits.backdrop(screen, Action::Back);
        self.under.push(Underlay::Cover { area: screen });
        self.marks.clear();
        let width = width.min(screen.width.saturating_sub(2));
        let most = most.min(screen.height.saturating_sub(2));
        let height = height.min(most);
        let area = Rect {
            x: screen.x + (screen.width - width) / 2,
            y: screen.y + (screen.height - most) / 2,
            width,
            height,
        };
        self.hits.backdrop(area, Action::Nothing);
        self.card(area, Surface::Card)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::ui::testing::Bench;
    use crate::tui::ui::theme::{Depth, Look, Theme};
    use crate::tui::ui::{Kind, Size};

    #[test]
    fn the_terminal_look_outlines_a_card_instead_of_filling_it() {
        let mut bench = Bench::new(20, 5);
        bench.theme = Theme::new(Look::Terminal, Depth::Mono);
        bench.draw(Size::of(20, 5), |ui| {
            ui.card(Rect::new(0, 0, 20, 5), Surface::Card);
        });
        let lines = bench.lines();
        assert_eq!(lines[0], format!("┌{}┐", "─".repeat(18)));
        assert_eq!(lines[4], format!("└{}┘", "─".repeat(18)));
        assert_eq!(bench.buf[(5, 2)].bg, Color::Reset);
    }

    #[test]
    fn a_dialog_blocks_what_is_under_it_and_a_click_outside_goes_back() {
        let mut bench = Bench::new(80, 24);
        let mut inner = Rect::default();
        bench.draw(Size::of(80, 24), |ui| {
            ui.button(Rect::new(0, 0, 10, 1), "Under", Kind::Plain, Action::Quit);
            ui.hits.wheel(Rect::new(0, 0, 80, 24), "page");
            inner = ui.dialog(40, 10);
            ui.button(layout_row(inner), "Keep", Kind::Plain, Action::Back);
        });
        assert_eq!(inner, Rect::new(22, 8, 36, 8));
        let at = |x, y| bench.hits.at(x, y).map(|target| target.action.clone());
        assert_eq!(
            at(2, 0),
            Some(Action::Back),
            "the button under it is covered"
        );
        assert_eq!(at(21, 8), Some(Action::Nothing), "the dialog's own padding");
        assert_eq!(bench.hits.wheel_at(2, 0), None);
        assert_eq!(bench.hits.order(), [&Action::Back]);
        assert!(bench.under.contains(&Underlay::Cover {
            area: Rect::new(0, 0, 80, 24)
        }));
    }

    #[test]
    fn a_dialog_that_grows_keeps_its_top_where_it_was() {
        let mut bench = Bench::new(80, 40);
        let mut top = |rows| {
            let mut inner = Rect::default();
            bench.draw(Size::of(80, 40), |ui| {
                inner = ui.dialog_within(40, rows, 30);
            });
            (inner.y, inner.height)
        };
        assert_eq!(top(10), (6, 8));
        assert_eq!(top(20), (6, 18));
        assert_eq!(top(99), (6, 28), "never taller than its most");
    }

    fn layout_row(area: Rect) -> Rect {
        crate::tui::ui::layout::row(area, 0)
    }
}

use ratatui::layout::Rect;
use ratatui::style::Color;

use super::{Tier, Tone, Ui, Underlay};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Slim {
    Percent(f32),
    OfLargest(f32),
}

const THICK: f32 = 0.22;

impl Ui<'_> {
    pub fn slim(&mut self, area: Rect, slim: Slim, tone: Tone) {
        let area = Rect {
            height: area.height.min(1),
            ..self.clip(area)
        };
        if area.is_empty() {
            return;
        }
        let (share, tracked) = match slim {
            Slim::Percent(percent) => (percent / 100.0, true),
            Slim::OfLargest(share) => (share, false),
        };
        let halves = (share.clamp(0.0, 1.0) * f32::from(area.width) * 2.0).round() as u16;
        let halves = halves.max(u16::from(share > 0.0));
        if self.tier == Tier::Rich {
            let track = self.theme.line().fg.unwrap_or(Color::Reset);
            if tracked || share > 0.0 {
                self.under.push(Underlay::Meter {
                    area,
                    fraction: share.clamp(0.0, 1.0),
                    colour: self.colour(tone),
                    track: tracked.then_some(track),
                    tick: None,
                    thick: THICK,
                });
            }
            return;
        }
        let (lit, track) = (self.theme.pen(tone), self.theme.line());
        for (x, i) in (area.left()..area.right()).zip(0u16..) {
            let (symbol, style) = match halves.saturating_sub(i.saturating_mul(2)) {
                0 if tracked => ("─", track),
                0 => break,
                1 => ("╸", lit),
                _ => ("━", lit),
            };
            self.buf[(x, area.y)].set_symbol(symbol).set_style(style);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::ui::Size;
    use crate::tui::ui::testing::Bench;

    fn drawn(slim: Slim) -> String {
        let mut bench = Bench::new(6, 1);
        let area = Rect::new(0, 0, 6, 1);
        bench.draw(Size::of(6, 1), |ui| ui.slim(area, slim, Tone::Mint));
        bench.lines()[0].clone()
    }

    #[test]
    fn a_share_of_a_whole_has_a_track_and_a_share_of_the_largest_has_none() {
        assert_eq!(drawn(Slim::Percent(75.0)), "━━━━╸─");
        assert_eq!(drawn(Slim::OfLargest(0.75)), "━━━━╸");
        assert_eq!(drawn(Slim::OfLargest(9.0)), "━━━━━━");
        assert_eq!(drawn(Slim::Percent(0.1)), "╸─────", "not nothing");
        assert_eq!(drawn(Slim::Percent(0.0)), "──────");
        assert_eq!(drawn(Slim::OfLargest(0.0)), "");
    }
}

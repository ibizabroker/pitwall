use ratatui::buffer::Cell;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};

use super::{Fill, Theme, Tier, Tone, Ui, Underlay};
use crate::tui::graphics::Mark;

const EIGHTHS: [&str; 8] = ["▏", "▎", "▍", "▌", "▋", "▊", "▉", "█"];
const LEVELS: [&str; 8] = ["▁", "▂", "▃", "▄", "▅", "▆", "▇", "█"];
const EDGE: u16 = 4;
const THICK: f32 = 0.46;

pub fn is_chart_edge(cell: &Cell, theme: &Theme) -> bool {
    const TONES: [Tone; 6] = [
        Tone::Ink,
        Tone::Mute,
        Tone::Flag,
        Tone::Red,
        Tone::Sky,
        Tone::Mint,
    ];
    let edged =
        |tone: Tone| theme.tint(tone) == Some(cell.fg) && theme.pen(tone).fg == Some(cell.bg);
    LEVELS.contains(&cell.symbol()) && TONES.into_iter().any(edged)
}

impl Ui<'_> {
    pub fn meter(&mut self, area: Rect, percent: f32, tone: Tone, pace: Option<f32>) {
        let area = Rect {
            height: area.height.min(1),
            ..self.clip(area)
        };
        if area.is_empty() {
            return;
        }
        let share = |value: f32| (value / 100.0).clamp(0.0, 1.0);
        let colour = self.colour(tone);
        let track = self.theme.fill(Fill::Track);
        if self.tier == Tier::Rich {
            self.under.push(Underlay::Meter {
                area,
                fraction: share(percent),
                colour,
                track: track.bg,
                tick: pace.map(share),
                thick: THICK,
            });
            return;
        }
        let eighths = (share(percent) * f32::from(area.width) * 8.0).round() as u16;
        let bar = Style::new().fg(colour).bg(track.bg.unwrap_or(Color::Reset));
        for i in 0..area.width {
            let lit = eighths.saturating_sub(i.saturating_mul(8)).min(8);
            let empty = if self.theme.mono() { "░" } else { " " };
            let symbol = if lit == 0 {
                empty
            } else {
                EIGHTHS[usize::from(lit - 1)]
            };
            let style = if lit == 0 { track } else { bar };
            self.buf[(area.x + i, area.y)]
                .set_symbol(symbol)
                .set_style(style);
        }
        if let Some(pace) = pace {
            let at = (share(pace) * f32::from(area.width - 1)).round() as u16;
            let ink = self.theme.pen(Tone::Ink.bold());
            self.buf[(area.x + at, area.y)]
                .set_symbol("│")
                .set_style(ink);
        }
    }

    pub fn chart(&mut self, area: Rect, values: &[Option<f32>], ceiling: f32, tone: Tone) {
        let area = self.clip(area);
        if area.is_empty() || values.is_empty() || ceiling <= 0.0 {
            return;
        }
        let last = values.len() - 1;
        let step = 1.0 / last.max(1) as f32;
        let place = |(at, value): (usize, &Option<f32>)| {
            value.map(|value| (1.0 - (last - at) as f32 * step, value / ceiling))
        };
        let points: Vec<_> = values.iter().enumerate().map(place).collect();
        let color = self.colour(tone);
        let mut marks = Vec::new();
        for run in points.split(Option::is_none).filter(|run| !run.is_empty()) {
            let mut points: Vec<_> = run.iter().copied().flatten().collect();
            if let [(x, y)] = points[..] {
                points = vec![(x - step / 2.0, y), (x + step / 2.0, y)];
            }
            marks.push(Mark::Area {
                points: points.clone(),
                color,
            });
            marks.push(Mark::Line {
                points,
                color,
                dashed: false,
            });
        }
        let newest = points.last().copied().flatten();
        marks.extend(newest.map(|at| Mark::Dot { at, color }));
        self.plot(area, marks, |ui| ui.bars(area, values, ceiling, tone));
    }

    pub fn colour(&self, tone: Tone) -> Color {
        self.theme.pen(tone).fg.unwrap_or(Color::Reset)
    }

    pub fn plot(&mut self, area: Rect, marks: Vec<Mark>, cells: impl FnOnce(&mut Self)) {
        match self.tier {
            Tier::Rich => self.under.push(Underlay::Plot { area, marks }),
            Tier::Standard => cells(self),
        }
    }

    fn bars(&mut self, area: Rect, values: &[Option<f32>], ceiling: f32, tone: Tone) {
        let shown = &values[values.len().saturating_sub(usize::from(area.width))..];
        let first = area.right() - u16::try_from(shown.len()).unwrap_or(area.width);
        let style = self.theme.pen(tone);
        let colour = self.colour(tone);
        let tint = self.theme.tint(tone);
        for (x, value) in (first..).zip(shown) {
            let Some(value) = value else {
                continue;
            };
            let share = (value / ceiling).clamp(0.0, 1.0);
            let eighths = (share * f32::from(area.height) * 8.0).round() as u16;
            let top = match (tint, eighths % 8) {
                (Some(_), over @ 5..=6) => eighths - over + EDGE,
                (Some(_), 7) => eighths + 1,
                _ => eighths,
            };
            for row in 0..top.div_ceil(8) {
                let (lit, above) = ((top - row * 8).min(8), (top - row * 8).saturating_sub(8));
                let below = lit.saturating_sub(EDGE.saturating_sub(above));
                let cell = &mut self.buf[(x, area.bottom() - 1 - row)];
                match tint {
                    Some(tint) if below > 0 => cell
                        .set_symbol(LEVELS[usize::from(below - 1)])
                        .set_style(Style::new().fg(tint).bg(colour)),
                    _ => cell
                        .set_symbol(LEVELS[usize::from(lit - 1)])
                        .set_style(style),
                };
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::ui::Size;
    use crate::tui::ui::testing::Bench;
    use crate::tui::ui::theme::{Depth, Look};

    #[test]
    fn a_meter_fills_by_eighths_and_marks_the_pace() {
        let mut bench = Bench::new(10, 1);
        let area = Rect::new(0, 0, 10, 1);
        bench.draw(Size::of(10, 1), |ui| ui.meter(area, 43.0, Tone::Flag, None));
        assert_eq!(bench.lines()[0], "████▎");
        bench.draw(Size::of(10, 1), |ui| {
            ui.meter(area, 43.0, Tone::Flag, Some(100.0))
        });
        assert_eq!(bench.lines()[0], "████▎    │");
        bench.draw(Size::of(10, 1), |ui| {
            ui.meter(area, 250.0, Tone::Flag, Some(-3.0))
        });
        assert_eq!(
            bench.lines()[0],
            "│█████████",
            "values outside 0 to 100 are clamped"
        );
    }

    #[test]
    fn a_meter_without_colour_shows_its_track_as_a_pattern() {
        let mut bench = Bench::new(6, 1);
        bench.theme = Theme::new(Look::Terminal, Depth::Mono);
        let area = Rect::new(0, 0, 6, 1);
        bench.draw(Size::of(6, 1), |ui| ui.meter(area, 50.0, Tone::Mint, None));
        assert_eq!(bench.lines()[0], "███░░░");
    }

    #[test]
    fn a_chart_draws_the_newest_values_at_the_right() {
        let mut bench = Bench::new(6, 2);
        let area = Rect::new(0, 0, 6, 2);
        let values = [100.0, 0.0, 25.0, 50.0, 75.0, 100.0, 12.5].map(Some);
        bench.draw(Size::of(6, 2), |ui| {
            ui.chart(area, &values, 100.0, Tone::Mint)
        });
        assert_eq!(bench.lines(), ["   ▄▄", " ▄▄██▂"]);
        bench.draw(Size::of(6, 2), |ui| {
            ui.chart(area, &[Some(50.0)], 100.0, Tone::Mint)
        });
        assert_eq!(bench.lines(), ["", "     ▄"]);
        bench.draw(Size::of(6, 2), |ui| ui.chart(area, &[], 100.0, Tone::Mint));
        assert_eq!(bench.lines(), ["", ""]);
    }

    #[test]
    fn on_rich_a_meter_and_a_chart_leave_their_cells_to_the_image() {
        let mut bench = Bench::new(10, 3);
        bench.tier = Tier::Rich;
        bench.draw(Size::of(10, 3), |ui| {
            ui.meter(Rect::new(0, 0, 10, 1), 50.0, Tone::Mint, Some(25.0));
            ui.chart(
                Rect::new(0, 1, 10, 2),
                &[Some(1.0), Some(2.0)],
                4.0,
                Tone::Mint,
            );
        });
        assert_eq!(bench.text().trim(), "");
        let Underlay::Meter { fraction, tick, .. } = bench.under[0] else {
            panic!("a meter asks for a meter image");
        };
        assert_eq!((fraction, tick), (0.5, Some(0.25)));
        let Underlay::Plot { marks, .. } = &bench.under[1] else {
            panic!("a chart asks for a plot");
        };
        let points = vec![(0.0, 0.25), (1.0, 0.5)];
        let color = bench.theme.pen(Tone::Mint).fg.unwrap();
        let at = (1.0, 0.5);
        let line = Mark::Line {
            points: points.clone(),
            color,
            dashed: false,
        };
        assert_eq!(
            marks,
            &[Mark::Area { points, color }, line, Mark::Dot { at, color }]
        );
    }
}

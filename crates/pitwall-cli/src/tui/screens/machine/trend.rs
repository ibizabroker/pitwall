use ratatui::layout::Rect;

use super::super::words;
use crate::tui::history::Series;
use crate::tui::ui::text::width;
use crate::tui::ui::{Tone, Ui, layout};

pub struct Trend<'a> {
    pub series: &'a Series,
    pub floor: f32,
    pub ceiling: f32,
    pub tone: Tone,
    pub unit: &'static str,
}

fn ago(ms: u64) -> String {
    match ms / 1000 {
        seconds @ 0..60 => format!("{seconds} seconds ago"),
        seconds => match (seconds + 30) / 60 {
            1 => "1 minute ago".into(),
            minutes => format!("{minutes} minutes ago"),
        },
    }
}

impl Trend<'_> {
    fn label(&self, value: f32) -> String {
        format!("{value:.0}{}", self.unit)
    }

    fn mark(&self, value: f32) -> String {
        let places = usize::from(value.fract() != 0.0);
        format!("{value:.places$}{}", self.unit)
    }

    pub fn draw(&self, ui: &mut Ui, area: Rect) {
        if area.height < 3 {
            return;
        }
        let (above, below) = layout::bottom(area, 1);
        let middle = (self.floor + self.ceiling) / 2.0;
        let [top, half, bottom] = [self.ceiling, middle, self.floor].map(|v| self.mark(v));
        let scale_width = width(&top).max(width(&half)).max(width(&bottom)) + 1;
        let (scale, chart) = layout::left(above, scale_width);
        let scale = layout::right(scale, 1).0;
        ui.right(layout::row(scale, 0), &top, Tone::Mute);
        ui.right(layout::row(scale, scale.height - 1), &bottom, Tone::Mute);
        if scale.height >= 5 {
            ui.right(layout::row(scale, scale.height / 2), &half, Tone::Mute);
        }
        let span = self.series.span_ms();
        let ends = self.series.values().next().zip(self.series.values().last());
        let Some((first, last)) = ends.filter(|_| span >= 3000) else {
            ui.text(below, "The line fills in from now on.", Tone::Mute);
            return;
        };
        let share = |value: f32| (value - self.floor).max(0.0);
        let points = self.series.points(chart.width).into_iter();
        let points: Vec<_> = points.map(|value| value.map(share)).collect();
        ui.chart(chart, &points, self.ceiling - self.floor, self.tone);
        let axis = layout::left(below, scale_width).1;
        let now = format!("{} now", self.label(last));
        let (start_at, now_at) = layout::right(axis, width(&now));
        let start_at = layout::right(start_at, 1).0;
        let start = format!("{} {}", self.label(first), ago(span));
        let fits = width(&start) <= start_at.width;
        ui.text(start_at, &if fits { start } else { ago(span) }, Tone::Mute);
        ui.right(now_at, &now, Tone::Mute);
    }
}

pub fn round_ceiling(series: &Series) -> f32 {
    let top = series.values().fold(1.0, f32::max);
    let size = 10f32.powf(top.log10().floor());
    let steps = [1.0, 2.0, 5.0, 10.0];
    steps
        .into_iter()
        .map(|step| step * size)
        .find(|round| *round >= top)
        .unwrap_or(top)
}

pub fn rate(bytes: u64) -> String {
    match bytes / 1024 {
        kb @ 0..1024 => format!("{kb} KB/s"),
        _ => format!("{}/s", words::memory(pitwall_core::units::Bytes(bytes))),
    }
}

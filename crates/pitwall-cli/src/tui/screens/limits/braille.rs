use ratatui::layout::Rect;
use ratatui::style::Style;

use crate::tui::ui::{Pen, Ui, text};

pub type Point = (f32, f32);

#[derive(Clone, Copy, PartialEq)]
pub enum Stroke {
    Solid,
    Bold,
    Dashed,
    Dotted,
}

impl Stroke {
    fn inks(self, step: u16) -> bool {
        match self {
            Self::Solid | Self::Bold => true,
            Self::Dashed => step % 7 < 4,
            Self::Dotted => step.is_multiple_of(5),
        }
    }
}

pub struct Cells {
    pub area: Rect,
    dots: Vec<(u8, Style)>,
    taken: Vec<bool>,
    pub labels: Vec<Rect>,
}

impl Cells {
    pub fn new(area: Rect) -> Self {
        let size = usize::from(area.width) * usize::from(area.height);
        Self {
            area,
            dots: vec![(0, Style::new()); size],
            taken: vec![false; size],
            labels: Vec::new(),
        }
    }

    pub fn cell(&self, at: Point) -> (u16, u16) {
        let (x, y) = self.pixel(at);
        (self.area.x + x / 2, self.area.y + y / 4)
    }

    fn pixel(&self, (x, y): Point) -> (u16, u16) {
        let last = |cells: u16, dots: u16| f32::from(cells.saturating_mul(dots).saturating_sub(1));
        let x = x.clamp(0.0, 1.0) * last(self.area.width, 2);
        let y = (1.0 - y.clamp(0.0, 100.0) / 100.0) * last(self.area.height, 4);
        (x.round() as u16, y.round() as u16)
    }

    fn index(&self, x: u16, y: u16) -> usize {
        usize::from(y) * usize::from(self.area.width) + usize::from(x)
    }

    fn ink(&mut self, x: u16, y: u16, style: Style) {
        const BITS: [[u8; 4]; 2] = [[0x01, 0x02, 0x04, 0x40], [0x08, 0x10, 0x20, 0x80]];
        let index = self.index(x / 2, y / 4);
        let cell = &mut self.dots[index];
        if cell.1 != style {
            *cell = (0, style);
        }
        cell.0 |= BITS[usize::from(x % 2)][usize::from(y % 4)];
        self.taken[index] = true;
    }

    pub fn line(&mut self, from: Point, to: Point, style: Style, stroke: Stroke) {
        let ((x0, y0), (x1, y1)) = (self.pixel(from), self.pixel(to));
        let steps = x0.abs_diff(x1).max(y0.abs_diff(y1)).max(1);
        for step in (0..=steps).filter(|step| stroke.inks(*step)) {
            let along = f32::from(step) / f32::from(steps);
            let between = |a: u16, b: u16| f32::from(a) + (f32::from(b) - f32::from(a)) * along;
            let (x, y) = (between(x0, x1).round(), between(y0, y1).round());
            let (x, y) = (x as u16, y as u16);
            self.ink(x, y, style);
            if stroke == Stroke::Bold {
                let last = self.area.width.saturating_mul(2) - 1;
                self.ink((x + 1).min(last), y, style);
            }
        }
    }

    pub fn dot(&mut self, at: Point, style: Style) {
        let (x, y) = self.pixel(at);
        for (x, y) in [(x, y), (x ^ 1, y), (x, y ^ 1), (x ^ 1, y ^ 1)] {
            self.ink(x, y, style);
        }
    }

    pub fn forget(&mut self) {
        self.taken.fill(false);
    }

    pub fn block(&mut self, area: Rect) {
        for y in area.top()..area.bottom() {
            for x in area.left()..area.right() {
                let index = self.index(x - self.area.x, y - self.area.y);
                self.taken[index] = true;
            }
        }
    }

    pub fn paint(&self, ui: &mut Ui) {
        for (y, row) in (self.area.y..).zip(self.dots.chunks(usize::from(self.area.width).max(1))) {
            for (x, (bits, style)) in (self.area.x..).zip(row).filter(|(_, cell)| cell.0 != 0) {
                let symbol = char::from_u32(0x2800 + u32::from(*bits)).unwrap_or(' ');
                ui.put(x, y, symbol.encode_utf8(&mut [0; 4]), *style);
            }
        }
    }

    pub fn label(
        &mut self,
        ui: &mut Ui,
        near: (u16, u16),
        spots: &[(i32, i32)],
        label: &str,
        pen: Pen,
    ) -> Option<(u16, u16)> {
        let (width, plot) = (text::width(label), self.area);
        let spot = spots.iter().find_map(|(dx, dy)| {
            let x = u16::try_from(i32::from(near.0) + dx).ok()?;
            let y = u16::try_from(i32::from(near.1) + dy).ok()?;
            let at = Rect::new(x, y, width, 1);
            let inside = at.intersection(plot) == at;
            let free = |x: u16| !self.taken[self.index(x - plot.x, y - plot.y)];
            (inside && (at.left()..at.right()).all(free)).then_some(at)
        })?;
        ui.text(spot, label, pen);
        self.block(spot);
        self.labels.push(spot);
        Some((spot.x, spot.y))
    }
}

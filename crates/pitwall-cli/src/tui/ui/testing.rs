use std::panic::{AssertUnwindSafe, catch_unwind};

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Color;

use super::theme::{Depth, Look};
use super::{HitMap, Mark, Memory, Pointer, Size, Theme, Tier, Ui, Underlay, page_rows};

pub struct Bench {
    pub buf: Buffer,
    pub theme: Theme,
    pub tier: Tier,
    pub hits: HitMap,
    pub pointer: Pointer,
    pub memory: Memory,
    pub under: Vec<Underlay>,
}

impl Bench {
    pub fn new(width: u16, height: u16) -> Self {
        Self {
            buf: Buffer::empty(Rect::new(0, 0, width, height)),
            theme: Theme::new(Look::RacingGreen, Depth::True),
            tier: Tier::Standard,
            hits: HitMap::default(),
            pointer: Pointer::default(),
            memory: Memory::default(),
            under: Vec::new(),
        }
    }

    pub fn draw(&mut self, size: Size, draw: impl FnOnce(&mut Ui)) -> (Vec<Mark>, u16) {
        self.hits.clear();
        self.under.clear();
        self.buf.reset();
        let mut ui = Ui {
            buf: &mut self.buf,
            theme: &self.theme,
            tier: self.tier,
            size,
            hits: &mut self.hits,
            pointer: &self.pointer,
            memory: &mut self.memory,
            under: &mut self.under,
            extent: 0,
            marks: Vec::new(),
            told: None,
        };
        draw(&mut ui);
        (ui.marks, ui.extent)
    }

    pub fn lines(&self) -> Vec<String> {
        let area = self.buf.area;
        (0..area.height)
            .map(|y| {
                let row: String = (0..area.width).map(|x| self.buf[(x, y)].symbol()).collect();
                row.trim_end().to_string()
            })
            .collect()
    }

    pub fn text(&self) -> String {
        self.lines().join("\n")
    }
}

fn luminance(colour: Color) -> f64 {
    const STEPS: [u8; 6] = [0, 95, 135, 175, 215, 255];
    let step = |i: u8| STEPS[usize::from(i % 6)];
    let rgb = match colour {
        Color::Rgb(r, g, b) => [r, g, b],
        Color::Indexed(i @ 232..) => [8 + 10 * (i - 232); 3],
        Color::Indexed(i @ 16..) => [(i - 16) / 36, (i - 16) / 6, i - 16].map(step),
        other => panic!("{other:?} has no known red, green and blue"),
    };
    let [r, g, b] = rgb.map(|v| match f64::from(v) / 255.0 {
        v if v <= 0.04045 => v / 12.92,
        v => ((v + 0.055) / 1.055).powf(2.4),
    });
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

pub fn contrast(a: Color, b: Color) -> f64 {
    let (a, b) = (luminance(a) + 0.05, luminance(b) + 0.05);
    a.max(b) / a.min(b)
}

fn crosses(a: Rect, b: Rect) -> bool {
    let shared = a.intersection(b);
    !shared.is_empty() && shared != a && shared != b
}

pub fn faults(marks: &[Mark], page: Rect) -> Vec<String> {
    let mut faults = Vec::new();
    let area = |mark: &Mark| match mark {
        Mark::Text(area) | Mark::Card(area) | Mark::Button { area, .. } => *area,
    };
    for mark in marks {
        let at = area(mark);
        match mark {
            Mark::Button { fits: false, .. } => faults.push(format!("button clipped at {at}")),
            Mark::Button { .. } | Mark::Text(_) if at.intersection(page) != at => {
                faults.push(format!(
                    "{mark:?} lies below the page: ask for rows with at_least"
                ));
            }
            _ => {}
        }
    }
    for (i, a) in marks.iter().enumerate() {
        for b in &marks[i + 1..] {
            let (at, other) = (area(a), area(b));
            let clash = match (a, b) {
                (Mark::Card(_), Mark::Card(_)) => crosses(at, other),
                (Mark::Card(_), _) | (_, Mark::Card(_)) => crosses(at, other),
                _ => !at.intersection(other).is_empty(),
            };
            if clash {
                faults.push(format!("{a:?} overlaps {b:?}"));
            }
        }
    }
    faults
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Page,
    Dialog,
}

pub fn sweep(kind: Kind, draw: impl Fn(&mut Ui, Rect)) {
    for width in (40..=260).step_by(5).chain([208]) {
        for height in (12..=90).step_by(6).chain([40, 72]) {
            let (view, rows) = match kind {
                Kind::Page => (
                    Rect::new(0, 0, width - 4, height - 5),
                    page_rows(Size::of(width, height).cols).max(height),
                ),
                Kind::Dialog => (Rect::new(0, 0, width, height), height),
            };
            let mut bench = Bench::new(view.width, rows);
            let size = Size::of(width, height);
            let drawn = catch_unwind(AssertUnwindSafe(|| bench.draw(size, |ui| draw(ui, view))));
            let Ok((marks, extent)) = drawn else {
                panic!("the screen panicked at {width}x{height}");
            };
            let page = Rect {
                height: extent.max(view.height),
                ..view
            };
            let faults = faults(&marks, page);
            assert!(
                faults.is_empty(),
                "at {width}x{height}:\n{}",
                faults.join("\n")
            );
        }
    }
}

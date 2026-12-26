mod card;
mod control;
mod gauge;
pub mod hit;
pub mod layout;
mod list;
pub mod seam;
mod slim;
#[cfg(test)]
pub mod testing;
pub mod text;
pub mod theme;

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};

use crate::tui::actions::Action;

pub use card::Surface;
pub use control::{Kind, Tab, tabs_width};
pub use hit::{HitMap, Memory, Pointer, TextEdit, Touch};
pub use layout::{Cols, Size};
pub use list::List;
pub use seam::{Corner, Tier, Underlay};
pub use slim::Slim;
pub use theme::{Fill, Pen, Theme, Tone};

const BESIDE_ROWS: u16 = 3;

fn notes_beside(width: u16, text: &str) -> bool {
    let reserved = text::width(&text::clean(text)).saturating_mul(2);
    width.saturating_sub(reserved.saturating_add(4)) >= 36
}

pub fn headline_rows(width: u16, text: &str, notes: &[&str]) -> u16 {
    if notes_beside(width, text) {
        BESIDE_ROWS
    } else {
        u16::try_from(notes.len()).unwrap_or(0) + 2
    }
}

pub fn page_rows(cols: Cols) -> u16 {
    match cols {
        Cols::Narrow => 136,
        Cols::Medium => 112,
        Cols::Wide | Cols::Large => 64,
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Mark {
    Text(Rect),
    Card(Rect),
    Button { area: Rect, fits: bool },
}

pub struct Ui<'a> {
    pub buf: &'a mut Buffer,
    pub theme: &'a Theme,
    pub tier: Tier,
    pub size: Size,
    pub(crate) hits: &'a mut HitMap,
    pub(crate) pointer: &'a Pointer,
    pub(crate) memory: &'a mut Memory,
    pub(crate) under: &'a mut Vec<Underlay>,
    pub(crate) extent: u16,
    pub(crate) marks: Vec<Mark>,
    pub(crate) told: Option<Rect>,
}

impl Ui<'_> {
    pub fn touch(&self, action: &Action) -> Touch {
        self.pointer.touch(action)
    }

    fn shows(&self, action: &Action) -> Touch {
        let touch = self.touch(action);
        let first = !self.hits.quiet && !self.hits.shown(action);
        Touch {
            focus: touch.focus && first,
            ..touch
        }
    }

    pub fn quietly(&mut self, draw: impl FnOnce(&mut Self)) {
        self.hits.quiet = true;
        draw(self);
        self.hits.quiet = false;
    }

    pub fn at_least(&mut self, area: Rect, rows: u16) -> Rect {
        let height = area
            .height
            .max(rows)
            .min(self.buf.area.height.saturating_sub(area.y));
        self.extent = self.extent.max(area.y + height);
        Rect { height, ..area }
    }

    pub fn prefer(&mut self, action: Action) {
        self.hits.preferred = Some(action);
    }

    pub fn target(&mut self, area: Rect, action: Action) {
        let touch = self.shows(&action);
        self.hits.press(self.clip(area), action);
        if touch.focus {
            self.ring(area);
        }
    }

    pub(crate) fn clip(&self, area: Rect) -> Rect {
        area.intersection(self.buf.area)
    }

    pub fn fill(&mut self, area: Rect, fill: Fill) {
        let (area, style) = (self.clip(area), self.theme.fill(fill));
        for y in area.top()..area.bottom() {
            for x in area.left()..area.right() {
                let cell = &mut self.buf[(x, y)];
                cell.reset();
                cell.set_style(style);
            }
        }
    }

    pub(crate) fn bg_at(&self, x: u16, y: u16) -> Color {
        let inside = x < self.buf.area.right() && y < self.buf.area.bottom();
        if inside {
            self.buf[(x, y)].bg
        } else {
            Color::Reset
        }
    }

    pub(crate) fn put(&mut self, x: u16, y: u16, text: &str, style: Style) {
        let room = self.buf.area.right().saturating_sub(x);
        if y < self.buf.area.bottom() && room > 0 {
            self.buf.set_stringn(x, y, text, usize::from(room), style);
        }
    }

    pub fn text(&mut self, area: Rect, text: &str, pen: impl Into<Pen>) -> u16 {
        self.spans(area, &[(text, pen.into())])
    }

    pub fn right(&mut self, area: Rect, text: &str, pen: impl Into<Pen>) -> u16 {
        let fitted = text::fit(text, area.width);
        let width = text::width(&fitted);
        let at = Rect {
            x: area.right() - width,
            width,
            ..area
        };
        self.spans(at, &[(&fitted, pen.into())])
    }

    pub fn spans(&mut self, area: Rect, spans: &[(&str, Pen)]) -> u16 {
        if area.is_empty() {
            return 0;
        }
        let mut used = 0;
        for (text, pen) in spans {
            let fitted = text::fit(text, area.width - used);
            self.put(area.x + used, area.y, &fitted, self.theme.pen(*pen));
            used += text::width(&fitted);
        }
        self.marks.push(Mark::Text(Rect {
            width: used,
            height: 1,
            ..area
        }));
        used
    }

    pub fn paragraph(&mut self, area: Rect, text: &str, pen: impl Into<Pen>) -> u16 {
        let pen = pen.into();
        let mut rows = 0;
        let mut line = String::new();
        let cleaned = text::clean(text).into_owned();
        for word in cleaned.split_whitespace().chain(std::iter::once("\n")) {
            let end = word == "\n";
            let joined = text::width(&line) + 1 + text::width(word);
            if (end || joined > area.width) && !line.is_empty() {
                if rows == area.height {
                    break;
                }
                self.text(layout::row(area, rows), &line, pen);
                rows += 1;
                line.clear();
            }
            if !end {
                if !line.is_empty() {
                    line.push(' ');
                }
                line.push_str(word);
            }
        }
        rows
    }

    pub fn told(&mut self, area: Rect) {
        self.told = Some(area);
    }

    pub fn rule(&mut self, area: Rect) {
        let area = self.clip(area);
        let line = "─".repeat(usize::from(area.width));
        self.put(area.x, area.y, &line, self.theme.line());
    }

    pub(crate) fn ring(&mut self, area: Rect) {
        let area = self.clip(area);
        if area.is_empty() {
            return;
        }
        let first = self.buf[area.as_position()].modifier;
        if first.contains(Modifier::REVERSED) {
            self.ring_inside(area, Color::Reset);
        } else if self.theme.outlined() {
            self.edges(area, ["▌", "▐"], Color::Reset);
        } else {
            let sky = self.theme.pen(Tone::Sky).fg;
            self.edges(area, ["▌", "▐"], sky.unwrap_or(Color::Reset));
        }
    }

    pub(crate) fn ring_inside(&mut self, area: Rect, label: Color) {
        self.edges(area, ["▐", "▌"], label);
    }

    fn edges(&mut self, area: Rect, [left, right]: [&str; 2], colour: Color) {
        let area = self.clip(area);
        if area.width < 2 {
            return;
        }
        for y in area.top()..area.bottom() {
            for (x, symbol) in [(area.x, left), (area.right() - 1, right)] {
                let cell = &mut self.buf[(x, y)];
                cell.set_symbol(symbol).set_fg(colour);
                cell.modifier.remove(Modifier::DIM);
            }
        }
    }

    pub fn headline(&mut self, area: Rect, text: &str, tone: Tone, notes: &[&str]) -> Rect {
        let reserved = text::width(&text::clean(text)).saturating_mul(2);
        let beside = notes_beside(area.width, text) && area.height >= 3;
        let title = text::fit(text, area.width).into_owned();
        let (head, rest) = layout::top(area, if beside { BESIDE_ROWS } else { 1 });
        let (big, _) = layout::left(head, reserved);
        let big = Rect {
            height: head.height.min(2),
            ..big
        };
        let style = self.theme.pen(tone.bold());
        if self.tier == Tier::Rich && beside && crate::tui::graphics::can_draw(&title) {
            let colour = style.fg.unwrap_or(Color::Reset);
            self.under.push(Underlay::Headline {
                area: big,
                text: title,
                colour,
            });
        } else {
            self.text(head, &title, tone.bold());
        }
        let (notes_area, rest) = if beside {
            (layout::left(head, reserved + 4).1, rest)
        } else {
            let rows = u16::try_from(notes.len()).unwrap_or(0) + 1;
            layout::top(rest, rows)
        };
        for (i, note) in (0u16..).zip(notes) {
            let pen = if i == 0 { Tone::Ink } else { Tone::Mute };
            self.text(layout::row(notes_area, i), note, pen);
        }
        rest
    }

    pub fn key_values(&mut self, area: Rect, lines: &[(&str, &str)]) -> u16 {
        let mut rows = 0;
        for (key, value) in lines.iter().take(usize::from(area.height)) {
            let line = layout::row(area, rows);
            let used = self.text(line, key, Tone::Mute);
            self.right(layout::left(line, used + 2).1, value, Tone::Ink.bold());
            rows += 1;
        }
        rows
    }
}

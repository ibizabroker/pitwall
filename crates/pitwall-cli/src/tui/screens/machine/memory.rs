use pitwall_core::snapshot::{Memory, PressureLevel};
use pitwall_core::units::Bytes;
use ratatui::layout::Rect;
use ratatui::style::Color;

use super::super::words;
use super::mix;
use super::panel::{Need, Panels, Rows, SIDE_MIN, WHO, list, list_and_side, list_rows};
use super::trend::Trend;
use super::users::{Leftovers, Resource, most};
use super::verdict::memory_level;
use crate::tui::ui::text::width;
use crate::tui::ui::{Fill, Kind, Surface, Tone, Ui, layout};

const FIX_WIDTH: u16 = 25;
const FIX_ROWS: u16 = 8;
const LEVEL_ROWS: u16 = 12;

fn gigabytes(bytes: Bytes) -> f64 {
    bytes.0 as f64 / f64::from(1u32 << 30)
}

fn taken(memory: &Memory) -> String {
    let (used, total) = (gigabytes(memory.used), gigabytes(memory.total));
    if (total - total.round()).abs() < 0.05 {
        format!("{used:.1} of {total:.0} GB taken")
    } else {
        format!("{used:.1} of {total:.1} GB taken")
    }
}

fn pressure_tone(memory: &Memory) -> Tone {
    match memory_level(memory) {
        PressureLevel::Critical => Tone::Red,
        PressureLevel::Warning => Tone::Flag,
        PressureLevel::Normal => Tone::Mint,
    }
}

struct Part {
    name: &'static str,
    note: &'static str,
    size: Bytes,
    look: Swatch,
}

#[derive(Clone, Copy)]
struct Swatch {
    tone: Tone,
    strength: Option<f32>,
    pattern: &'static str,
}

fn parts(memory: &Memory) -> Vec<Part> {
    let tone = pressure_tone(memory);
    let swatch = |tone, strength, pattern| Swatch {
        tone,
        strength,
        pattern,
    };
    let squeezed = memory.compressed.unwrap_or(Bytes(0));
    let open = memory.total.0.saturating_sub(memory.used.0);
    let cached = memory.cached.unwrap_or(Bytes(0)).0.min(open);
    let all = [
        (
            "In use",
            "by open apps",
            memory.used.0.saturating_sub(squeezed.0),
            swatch(tone, Some(1.0), "█"),
        ),
        (
            "Compressed",
            "squeezed to fit",
            squeezed.0,
            swatch(tone, None, "▓"),
        ),
        (
            "Cached",
            "can be reused",
            cached,
            swatch(Tone::Mint, Some(0.55), "▒"),
        ),
        (
            "Free",
            "",
            open - cached,
            swatch(Tone::Mute, Some(0.2), "░"),
        ),
    ];
    let known = all.into_iter().filter(|(_, _, size, _)| *size > 0);
    known
        .map(|(name, note, size, look)| Part {
            name,
            note,
            size: Bytes(size),
            look,
        })
        .collect()
}

fn solid(ui: &Ui, look: Swatch) -> Option<Color> {
    let card = ui.theme.fill(Fill::Card).bg?;
    let soft = ui.theme.soft_block(look.tone);
    let strength = look.strength.unwrap_or(soft);
    mix(ui.theme.block(look.tone).fg?, card, strength)
}

fn paint(ui: &mut Ui, area: Rect, look: Swatch) {
    let area = area.intersection(ui.buf.area);
    let (solid, pen) = (solid(ui, look), ui.theme.block(look.tone));
    for position in area.positions() {
        let cell = &mut ui.buf[position];
        match solid {
            Some(colour) => cell.set_symbol(" ").set_bg(colour),
            None => cell.set_symbol(look.pattern).set_style(pen),
        };
    }
}

fn key(ui: &mut Ui, at: Rect, look: Swatch) {
    match solid(ui, look) {
        Some(colour) if !at.is_empty() => {
            ui.buf[(at.x, at.y)].set_symbol("■").set_fg(colour);
        }
        _ => paint(ui, layout::left(at, 1).0, look),
    }
}

fn spread(parts: &[Part], total: Bytes, width: u16) -> Vec<(u16, u16)> {
    let mut sum = 0;
    let mut from = 0;
    let count = u16::try_from(parts.len()).unwrap_or(0);
    (1..)
        .zip(parts)
        .map(|(index, part)| {
            sum += part.size.0;
            let share = (sum as f64 / total.0.max(1) as f64).min(1.0);
            let last = width.saturating_sub(count - index);
            let to = ((share * f64::from(width)).round() as u16).clamp((from + 1).min(last), last);
            let at = (from, to - from);
            from = to;
            at
        })
        .collect()
}

fn memory_bar(ui: &mut Ui, area: Rect, parts: &[Part], total: Bytes) {
    let spread = spread(parts, total, area.width);
    for (part, (x, width)) in parts.iter().zip(spread) {
        let last = x + width >= area.width;
        let width = if last || width < 2 { width } else { width - 1 };
        let at = Rect {
            x: area.x + x,
            width,
            ..area
        };
        paint(ui, at, part.look);
    }
}

fn legend_rows(width: u16, parts: usize) -> u16 {
    if width >= 60 {
        3
    } else {
        u16::try_from(parts).unwrap_or(4)
    }
}

fn legend(ui: &mut Ui, area: Rect, parts: &[Part], total: Bytes) {
    if legend_rows(area.width, parts.len()) != 3 {
        for (row, part) in (0..).zip(parts) {
            let line = layout::row(area, row);
            let size = words::memory(part.size);
            let (rest, value) = layout::right(line, width(&size));
            ui.right(value, &size, Tone::Ink.bold());
            key(ui, rest, part.look);
            let (name, note) = layout::left(layout::left(rest, 2).1, 11);
            ui.text(name, part.name, Tone::Ink);
            ui.text(layout::right(note, 1).0, part.note, Tone::Mute);
        }
        return;
    }
    let widths: Vec<u16> = parts
        .iter()
        .map(|part| {
            let size = words::memory(part.size);
            width(part.name).max(width(part.note)).max(width(&size)) + 2
        })
        .collect();
    let mut starts: Vec<u16> = spread(parts, total, area.width)
        .iter()
        .map(|(x, _)| *x)
        .collect();
    let mut limit = area.width;
    for (start, width) in starts.iter_mut().zip(&widths).rev() {
        *start = (*start).min(limit.saturating_sub(*width));
        limit = start.saturating_sub(2);
    }
    let mut from = 0;
    for ((part, start), width) in parts.iter().zip(starts).zip(widths) {
        let start = start.max(from);
        let at = Rect {
            x: area.x + start,
            width: width.min(area.width.saturating_sub(start)),
            ..area
        };
        from = start + width + 1;
        key(ui, layout::row(at, 0), part.look);
        let text = layout::left(at, 2).1;
        ui.text(layout::row(text, 0), part.name, Tone::Ink.bold());
        ui.text(layout::row(text, 1), &words::memory(part.size), Tone::Ink);
        ui.text(layout::row(text, 2), part.note, Tone::Mute);
    }
}

fn fix_words(left: &Leftovers) -> (String, String) {
    let count = left.count;
    let what = if count == 1 { "leftover" } else { "leftovers" };
    (
        format!("Stop {} {what}", words::whole(count)),
        format!("Free up {}", words::memory(left.memory)),
    )
}

fn fix_sentence(ui: &mut Ui, at: Rect, left: &Leftovers, what: String) {
    let from = format!("{what} from {}", left.from);
    let fits = width(&from) <= at.width;
    ui.text(at, if fits { &from } else { &what }, Tone::Mute);
}

fn fix_card(ui: &mut Ui, area: Rect, left: &Leftovers, urgent: bool) {
    let inner = ui.card(area, Surface::Raised);
    let title = if urgent {
        "Quickest fix"
    } else {
        "Not needed any more?"
    };
    let (what, label) = fix_words(left);
    ui.text(layout::row(inner, 0), title, Tone::Ink.bold());
    fix_sentence(ui, layout::row(inner, 1), left, what);
    let button = layout::left(layout::bottom(inner, 3).1, 30).0;
    ui.button(button, &label, Kind::Main, left.ask.clone());
}

fn fix_line(ui: &mut Ui, area: Rect, left: &Leftovers) {
    let (what, label) = fix_words(left);
    let (text, button) = layout::right(area, width(&label) + 4);
    ui.button(button, &label, Kind::Main, left.ask.clone());
    let text = layout::right(text, 2).0;
    let middle = layout::row(text, area.height / 2);
    fix_sentence(ui, middle, left, what);
}

impl Panels<'_> {
    pub fn memory_need(&self, memory: &Memory, width: u16, lead: bool) -> Need {
        let inner = width.saturating_sub(4);
        let fix = if self.leftovers.is_some() { 4 } else { 0 };
        let short = 2 + 2 + legend_rows(inner, parts(memory).len()) + fix;
        let users = list_rows(most(self.users, Resource::Memory).len());
        let full = short.max(2 + 1 + 1 + 2 + 3) + 1 + users;
        let least = match (lead, inner >= SIDE_MIN) {
            (true, true) => 18,
            (true, false) => short + 1 + users.min(8),
            (false, _) => short,
        };
        Need {
            least,
            most: full.max(least).max(if lead { 38 } else { 0 }),
        }
    }

    pub fn memory(&self, ui: &mut Ui, area: Rect, memory: &Memory, surface: Surface) {
        let mut rows = Rows(ui.card(area, surface));
        let (wide, full) = (rows.0.width >= SIDE_MIN, rows.left() >= 15);
        let urgent = pressure_tone(memory) != Tone::Mint;
        let title = rows.take(1);
        let taken = taken(memory);
        let (title, taken_at) = layout::right(title, width(&taken));
        ui.right(
            taken_at,
            &taken,
            if urgent {
                pressure_tone(memory).bold()
            } else {
                Tone::Ink.bold()
            },
        );
        let used = ui.text(title, "Memory", Tone::Ink.bold());
        let parked = format!(
            "{} more is parked on the disk",
            words::memory(memory.swap_used)
        );
        let room = title.width.saturating_sub(used + 5);
        if memory.swap_used.0 >= 1 << 20 && width(&parked) <= room {
            ui.text(layout::left(title, used + 3).1, &parked, Tone::Mute);
        }
        let parts = parts(memory);
        let airy = full && wide;
        rows.take(u16::from(airy));
        let bar = rows.take(if airy {
            2 + u16::from(rows.left() >= 26)
        } else {
            1
        });
        memory_bar(ui, bar, &parts, memory.total);
        let legend_at = rows.take(legend_rows(area.width.saturating_sub(4), parts.len()));
        legend(ui, legend_at, &parts, memory.total);
        let side = wide && rows.left() > FIX_ROWS;
        if side {
            ui.rule(rows.take(1));
            if rows.left() > FIX_ROWS + 4 {
                rows.take(1);
            }
            let column = if area.width >= 110 {
                area.width / 3
            } else {
                FIX_WIDTH
            };
            list_and_side(
                ui,
                rows.0,
                column,
                |ui, at| list(ui, at, self, Resource::Memory, WHO),
                |ui, at| {
                    let mut at = Rows(at);
                    if let Some(left) = self.leftovers {
                        fix_card(ui, at.take(FIX_ROWS), left, urgent);
                        at.take(1);
                    }
                    if at.left() >= 7 {
                        self.memory_trend(ui, layout::top(at.0, LEVEL_ROWS).0, memory);
                    }
                },
            );
            return;
        }
        if let Some(left) = self.leftovers {
            rows.take(u16::from(rows.left() > 1));
            let tall = if rows.left() >= 3 { 3 } else { 1 };
            fix_line(ui, rows.take(tall), left);
        }
        if rows.left() >= 4 {
            rows.take(1);
            list(ui, rows.0, self, Resource::Memory, WHO);
        }
    }

    fn memory_trend(&self, ui: &mut Ui, area: Rect, memory: &Memory) {
        let inner = ui.card(area, Surface::Raised);
        ui.text(layout::row(inner, 0), "How full it was", Tone::Ink.bold());
        let trend = Trend {
            series: &self.world.history.memory,
            floor: 0.0,
            ceiling: 100.0,
            tone: pressure_tone(memory),
            unit: "%",
        };
        trend.draw(ui, layout::top(inner, 1).1);
    }
}

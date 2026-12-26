use pitwall_core::snapshot::Os;
use ratatui::layout::Rect;
use ratatui::style::Color;

use super::super::World;
use crate::tui::ui::text::width;
use crate::tui::ui::{Cols, Corner, Fill, Size, Surface, Tone, Ui, Underlay, layout};

const TOOLS: [(&str, &str); 3] = [
    ("Claude Code", "claude"),
    ("Codex", "codex"),
    ("OpenCode", "opencode"),
];

const HOW: &str = "Open a terminal in your project folder, type one of these and press Enter.";

fn promises(world: &World) -> [(&'static str, &'static str); 3] {
    let others = if world.snapshot.host.os == Os::Macos {
        "Each one with its branch, its cost and its share of your Mac."
    } else {
        "Each one with its branch, its cost and its share of your computer."
    };
    [
        (
            "Who is waiting for you",
            "Agents that need permission or have finished come first, with a button.",
        ),
        ("What the others are doing", others),
        (
            "What they left behind",
            "Programs still on after an agent has finished, so you can switch them off.",
        ),
    ]
}

pub fn rows(size: Size) -> u16 {
    match size.cols {
        Cols::Narrow => 10 + 1 + 16,
        Cols::Medium => 12 + 3 + 9,
        Cols::Wide | Cols::Large => 12 + 3 + 14,
    }
}

pub fn draw(ui: &mut Ui, area: Rect, world: &World) {
    let narrow = ui.size.cols == Cols::Narrow;
    let (how, rest) = layout::top(area, if narrow { 10 } else { 12 });
    let inner = ui.card(how, Surface::Card);
    ui.text(layout::row(inner, 0), "How to start one", Tone::Ink.bold());
    ui.paragraph(layout::top(layout::top(inner, 1).1, 2).0, HOW, Tone::Mute);
    if narrow {
        for (i, (tool, command)) in (4..).zip(TOOLS) {
            let row = layout::row(inner, i);
            ui.text(layout::left(row, 14).0, tool, Tone::Ink);
            prompt(ui, layout::left(row, 14).1, command);
        }
    } else {
        let slots = layout::columns(layout::top(inner, 3).1, 3, 2);
        for ((tool, command), slot) in TOOLS.into_iter().zip(slots) {
            let inner = ui.card(slot, Surface::Raised);
            ui.text(layout::row(inner, 0), tool, Tone::Ink.bold());
            let field = layout::top(layout::top(inner, 2).1, 3).0;
            well(ui, field);
            prompt(ui, layout::left(layout::row(field, 1), 2).1, command);
        }
    }
    if narrow {
        let inner = ui.card(layout::top(layout::top(rest, 1).1, 16).0, Surface::Card);
        ui.text(
            layout::row(inner, 0),
            "What you will see here",
            Tone::Ink.bold(),
        );
        for (i, (title, about)) in (0..).zip(promises(world)) {
            let slot = layout::top(layout::top(inner, 2 + i * 4).1, 4).0;
            ui.text(layout::row(slot, 0), title, Tone::Ink.bold());
            ui.paragraph(layout::top(slot, 1).1, about, Tone::Mute);
        }
        return;
    }
    let title = layout::row(rest, 1);
    ui.text(title, "What you will see here", Tone::Ink.bold());
    let examples = ui.size.cols >= Cols::Wide;
    let band = layout::top(layout::top(rest, 3).1, if examples { 14 } else { 9 }).0;
    let slots = layout::columns(band, 3, 2);
    for (i, ((title, about), slot)) in promises(world).into_iter().zip(slots).enumerate() {
        let inner = ui.card(slot, Surface::Card);
        let title = if width(title) > inner.width {
            ["Who needs you", "What the rest do", "What they left on"][i]
        } else {
            title
        };
        ui.text(layout::row(inner, 0), title, Tone::Ink.bold());
        let (text, below) = layout::top(layout::top(inner, 1).1, if examples { 3 } else { 6 });
        ui.paragraph(text, about, Tone::Mute);
        if examples {
            example(ui, below, i);
        }
    }
}

fn prompt(ui: &mut Ui, area: Rect, command: &str) {
    ui.spans(
        area,
        &[("$ ", Tone::Mute.into()), (command, Tone::Ink.bold())],
    );
}

fn well(ui: &mut Ui, area: Rect) {
    let outside = ui.bg_at(area.x, area.y);
    ui.fill(area, Fill::Page);
    ui.under.push(Underlay::Box {
        area,
        fill: ui.theme.fill(Fill::Page).bg.unwrap_or(Color::Reset),
        outside,
        border: None,
        corner: Corner::Button,
    });
}

fn example(ui: &mut Ui, area: Rect, which: usize) {
    well(ui, area);
    let inner = layout::right(layout::left(layout::top(area, 1).1, 2).1, 2).0;
    ui.text(layout::row(inner, 0), "Example", Tone::Mute);
    let (one, two, last) = (
        layout::row(inner, 2),
        layout::row(inner, 3),
        layout::row(inner, 5),
    );
    match which {
        0 => {
            ui.text(one, "my-project", Tone::Ink.bold());
            let used = ui.text(two, "Asking for permission", Tone::Flag.bold());
            ui.right(layout::left(two, used + 1).1, "4 min", Tone::Mute);
            ui.text(last, "Go to it opens its terminal", Tone::Mute);
        }
        1 => {
            let agents = [
                (one, "my-project", "Working 2 min", Tone::Mint),
                (
                    layout::row(inner, 4),
                    "my-website",
                    "Quiet for 2 h",
                    Tone::Mute,
                ),
            ];
            for (row, name, doing, tone) in agents {
                let used = ui.spans(row, &[("● ", tone.into()), (name, Tone::Ink.bold())]);
                ui.right(layout::left(row, used + 1).1, doing, tone);
            }
        }
        _ => {
            ui.text(one, "Leftovers", Tone::Ink.bold());
            ui.text(two, "2 dev servers, using 1.1 GB", Tone::Mute);
            ui.text(last, "Clean up shows the list first", Tone::Mute);
        }
    }
}

use pitwall_cli::clock::Clock;
use ratatui::layout::Rect;

use super::model::Limit;
use crate::tui::screens::{World, words};
use crate::tui::ui::{Surface, Tone, Ui, layout, text};

pub fn rows(limit: &Limit, width: u16, clock: Clock, world: &World) -> u16 {
    let inside = width.saturating_sub(4);
    let Some(_) = limit.reading() else {
        let (says, _) = limit.verdict(clock, world.now());
        return 4 + words::rows(&says, inside);
    };
    let says = limit.advice().map_or(0, |(first, second)| {
        1 + words::rows(&first, inside) + words::rows(&second, inside)
    });
    2 + 3 + says
}

pub fn draw(ui: &mut Ui, area: Rect, limit: &Limit, clock: Clock, world: &World) {
    let now = world.now();
    let surface = if limit.troubled() {
        Surface::Flagged
    } else {
        Surface::Card
    };
    let inner = ui.card(area, surface);
    let top = layout::row(inner, 0);
    let title = limit.name.title();
    let Some(share) = limit.share() else {
        ui.text(top, &title, Tone::Ink.bold());
        let (says, tone) = limit.verdict(clock, now);
        ui.paragraph(layout::top(inner, 2).1, &says, tone);
        return;
    };
    let renews = limit.renews(clock, now).unwrap_or_default();
    let used = format!("{share} used");
    let needs = text::width(&title) + text::width(&used) + text::width(&renews) + 4;
    let end = if needs <= top.width {
        ui.right(top, &renews, Tone::Mute);
        text::width(&renews) + 2
    } else {
        0
    };
    let start = layout::right(top, end).0;
    let (name, rest) = layout::left(start, text::width(&title) + 2);
    let name = if rest.width < text::width(&used) {
        layout::right(start, text::width(&used) + 2).0
    } else {
        name
    };
    let width = ui.text(layout::right(name, 2).0, &title, Tone::Ink.bold()) + 2;
    let start = layout::left(start, width).1;
    ui.text(start, &used, limit.tone().bold());
    ui.meter(
        layout::row(inner, 2),
        limit.used(),
        limit.tone(),
        limit.pace(now),
    );
    let below = layout::top(inner, 3).1;
    if let Some((first, second)) = limit.advice() {
        ui.rule(layout::row(below, 0));
        let below = layout::top(below, 1).1;
        let used = ui.paragraph(below, &first, Tone::Ink.bold());
        ui.paragraph(layout::top(below, used).1, &second, Tone::Mute);
    }
}

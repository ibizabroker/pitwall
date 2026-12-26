use pitwall_cli::clock::Clock;
use ratatui::layout::Rect;

use super::chart;
use super::model::{Limit, Outlook};
use crate::tui::screens::{World, words};
use crate::tui::ui::{Surface, Tone, Ui, layout, text};

pub fn rows(limit: &Limit, width: u16, plot: u16, clock: Clock, world: &World) -> u16 {
    let inside = width.saturating_sub(4);
    let Some(_) = limit.reading() else {
        let (says, _) = limit.verdict(clock, world.now());
        return 4 + words::rows(&says, inside);
    };
    let legend = legend(limit, inside, clock, world).len().saturating_sub(1);
    let legend = u16::try_from(legend).unwrap_or(0);
    let says = limit.advice().map_or(0, |(first, second)| {
        1 + words::rows(&first, inside) + words::rows(&second, inside)
    });
    2 + 2 + legend + plot + 1 + says
}

fn legend(limit: &Limit, width: u16, clock: Clock, world: &World) -> Vec<String> {
    let now = world.now();
    let mut parts = vec!["Solid: so far"];
    if matches!(limit.outlook, Outlook::RunsOut(_) | Outlook::Lasts) {
        parts.push("Dashed: at this pace");
    }
    if chart::has_gaps(limit, now) {
        parts.push("Dotted: not recorded");
    }
    let share = limit.share().map_or(0, |share| text::width(&share) + 7);
    let renews = limit.renews(clock, now).map_or(0, |r| text::width(&r));
    let ends = text::width(&limit.name.title()) + share + renews + 6;
    let whole = parts.join("   ");
    if ends + text::width(&whole) <= width {
        return vec![whole];
    }
    let mut lines = vec![String::new()];
    for part in parts {
        let last = lines.len() - 1;
        if last > 0 && text::width(&lines[last]) + 3 + text::width(part) <= width {
            lines[last] = format!("{}   {part}", lines[last]);
        } else {
            lines.push(part.into());
        }
    }
    lines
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
    let width = ui.text(start, &used, limit.tone().bold()) + 4;
    let mut rest = layout::top(inner, 1).1;
    let legend = legend(limit, inner.width, clock, world);
    ui.text(layout::left(start, width).1, &legend[0], Tone::Mute);
    for line in &legend[1..] {
        ui.text(layout::row(rest, 0), line, Tone::Mute);
        rest = layout::top(rest, 1).1;
    }
    let says = limit.advice();
    let says_rows = says.as_ref().map_or(0, |(first, second)| {
        1 + words::rows(first, inner.width) + words::rows(second, inner.width)
    });
    let (plot, below) = layout::bottom(layout::top(rest, 1).1, says_rows);
    chart::draw(ui, plot, limit, clock, now);
    if let Some((first, second)) = says {
        ui.rule(layout::row(below, 0));
        let below = layout::top(below, 1).1;
        let used = ui.paragraph(below, &first, Tone::Ink.bold());
        ui.paragraph(layout::top(below, used).1, &second, Tone::Mute);
    }
}

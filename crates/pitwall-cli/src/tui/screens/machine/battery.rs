use pitwall_core::snapshot::Battery;
use ratatui::layout::Rect;

use super::noun;
use super::panel::{Need, Panels, Rows, SIDE_MIN, WHO, list};
use super::rest::battery_words;
use super::trend::{Trend, round_ceiling};
use super::users::{Resource, most};
use crate::tui::ui::{Surface, Tone, Ui, layout};

impl Panels<'_> {
    pub fn battery_need(&self, width: u16) -> Need {
        let least = if width >= SIDE_MIN + 4 { 18 } else { 20 };
        Need { least, most: 36 }
    }

    pub fn battery(
        &self,
        ui: &mut Ui,
        area: Rect,
        battery: &Battery,
        surface: Surface,
        headline: Tone,
    ) {
        let mut rows = Rows(ui.card(area, surface));
        let title = rows.take(1);
        ui.text(title, "Battery", Tone::Ink.bold());
        let (tone, said) = if matches!(surface, Surface::Flagged | Surface::Alarm) {
            (headline, headline)
        } else {
            (Tone::Mint, Tone::Ink)
        };
        let left = format!("{:.0}% left", battery.charge.get());
        ui.right(layout::left(title, 9).1, &left, said.bold());
        ui.meter(rows.take(1), battery.charge.get(), tone, None);
        let (word, sentence) = battery_words(battery);
        ui.text(
            rows.take(1),
            sentence.as_deref().unwrap_or(word),
            Tone::Mute,
        );
        rows.take(1);
        let powered = !most(self.users, Resource::Power).is_empty();
        let (of, title) = if powered {
            (Resource::Power, WHO)
        } else {
            (Resource::Processor, "Who keeps the processor busy")
        };
        let power = &self.world.history.power;
        if rows.left() >= 14 && power.values().next().is_some() {
            let chart = rows.take(rows.left() / 2);
            let what = format!("Power this {} draws", noun(&self.world.snapshot.host));
            ui.text(layout::row(chart, 0), &what, Tone::Ink.bold());
            let trend = Trend {
                series: power,
                floor: 0.0,
                ceiling: round_ceiling(power),
                tone: Tone::Mint,
                unit: " W",
            };
            trend.draw(ui, layout::top(chart, 1).1);
            rows.take(1);
        }
        list(ui, rows.0, self, of, title);
    }
}

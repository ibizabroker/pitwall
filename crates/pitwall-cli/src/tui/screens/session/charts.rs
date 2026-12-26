use pitwall_core::snapshot::Session;
use pitwall_core::units::{Bytes, Cores};
use ratatui::layout::Rect;

use crate::tui::history::Series;
use crate::tui::screens::{World, words};
use crate::tui::ui::{Surface, Tone, Ui, layout};

pub const MIN_ROWS: u16 = 11;
pub const MAX_ROWS: u16 = 14;
const MB: f32 = 1024.0 * 1024.0;
const GB: f32 = 1024.0 * MB;
const SCALE: u16 = 8;

pub fn draw(ui: &mut Ui, area: Rect, session: &Session, world: &World) {
    let Some(past) = world.history.sessions.get(&session.agent) else {
        return;
    };
    let (cpu, mem) = world.load(session);
    let cards = layout::columns(area, 2, 2);
    let percent = f32::from(world.snapshot.host.logical_cores.max(1)) / 100.0;
    let processor = Chart {
        title: "Processor",
        now: world.processor(cpu),
        past: &past.cpu,
        top: |most: f32| round_up(most.max(5.0 * percent), percent),
        say: |cores| world.processor(Cores(cores)),
    };
    processor.draw(ui, cards[0]);
    let memory = Chart {
        title: "Memory",
        now: words::memory(mem),
        past: &past.memory,
        top: |most: f32| round_up(most, if most < 500.0 * MB { MB } else { GB }),
        say: |bytes| words::memory(Bytes(bytes as u64)),
    };
    memory.draw(ui, cards[1]);
}

fn round_up(value: f32, unit: f32) -> f32 {
    let value = (value / unit).max(1.0);
    let ten = 10_f32.powf(value.log10().floor());
    let steps = [1.0, 2.0, 3.0, 5.0, 10.0].map(|step| step * ten);
    let step = steps.into_iter().find(|step| *step >= value - 0.01);
    step.unwrap_or(value) * unit
}

struct Chart<'a, Top, Say> {
    title: &'static str,
    now: String,
    past: &'a Series,
    top: Top,
    say: Say,
}

impl<Top: Fn(f32) -> f32, Say: Fn(f32) -> String> Chart<'_, Top, Say> {
    fn draw(&self, ui: &mut Ui, area: Rect) {
        let inner = ui.card(area, Surface::Card);
        let (head, body) = layout::top(inner, 3);
        let used = ui.text(layout::row(head, 0), self.title, Tone::Ink.bold());
        let rest = layout::left(layout::row(head, 0), used + 1).1;
        ui.right(rest, &format!("{} now", self.now), Tone::Ink.bold());
        let below = layout::row(head, 1);
        let (scale, body) = layout::left(body, SCALE);
        let (plot, axis) = layout::bottom(body, 1);
        let points = self.past.points(plot.width);
        if points.len() < 2 {
            ui.text(below, "Fills in while pitwall is open.", Tone::Mute);
            return;
        }
        let most = self.past.values().fold(0.0, f32::max);
        let span = match self.past.span_ms() / 1000 {
            seconds @ 0..60 => format!("{seconds} seconds"),
            seconds => words::duration(seconds * 1000),
        };
        let note = format!("The most was {} in the last {span}.", (self.say)(most));
        ui.text(below, &note, Tone::Mute);
        let top = (self.top)(most);
        ui.text(layout::row(scale, 0), &(self.say)(top), Tone::Mute);
        ui.text(layout::row(scale, plot.height - 1), "0", Tone::Mute);
        ui.text(axis, &format!("{span} ago"), Tone::Mute);
        ui.right(axis, "now", Tone::Mute);
        ui.chart(plot, &points, top, Tone::Mint);
    }
}

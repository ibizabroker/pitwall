use std::borrow::Cow;

use pitwall_core::snapshot::{Battery, BatteryState, Fans, Gpu, Os, Power, PowerQuality, Snapshot};
use pitwall_core::units::Percent;
use ratatui::layout::Rect;

use super::super::{World, words};
use super::panel::Need;
use super::trend::{Trend, rate, round_ceiling};
use super::verdict::{Subject, processor_is_hot};
use super::{HOT_CELSIUS, noun};
use crate::tui::history::watts_drawn;
use crate::tui::ui::{Pen, Slim, Surface, Tone, Ui, layout};

const WARM: f32 = 70.0;
const COOLEST_CELSIUS: f32 = 30.0;
const HEAT_TOP: f32 = 110.0;
const HELD_ON_PURPOSE_FROM: f32 = 70.0;
const MOST_GPUS: usize = 3;
const CHART_MIN: u16 = 5;
const CHART_MAX: u16 = 18;
const COLUMN_MIN: u16 = 34;

enum Line {
    Note(String),
    Meter(f32),
    Pair(&'static str, String),
    Part {
        name: Cow<'static, str>,
        value: String,
        share: f32,
    },
}

struct Section<'a> {
    name: String,
    value: String,
    tone: Pen,
    lines: Vec<Line>,
    trend: Option<Trend<'a>>,
}

impl Section<'_> {
    fn rows(&self) -> u16 {
        1 + u16::try_from(self.lines.len()).unwrap_or(0)
    }

    fn draw(&self, ui: &mut Ui, area: Rect) {
        let head = layout::row(area, 0);
        let value = crate::tui::ui::text::width(&self.value).min(head.width);
        ui.text(
            layout::right(head, value + 1).0,
            &self.name,
            Tone::Ink.bold(),
        );
        ui.right(layout::right(head, value).1, &self.value, self.tone);
        for (row, line) in (1..).zip(&self.lines) {
            let at = layout::row(area, row);
            match line {
                Line::Note(text) => {
                    ui.text(at, text, Tone::Mute);
                }
                Line::Meter(percent) => ui.meter(at, *percent, Tone::Mint, None),
                Line::Pair(name, value) => {
                    ui.key_values(at, &[(name, value)]);
                }
                Line::Part { name, value, share } => {
                    let (name_at, rest) = layout::left(layout::left(at, 2).1, 14);
                    let (meter, value_at) = layout::right(rest, 8);
                    ui.text(name_at, name, Tone::Mute);
                    ui.slim(meter, Slim::Percent(*share), Tone::Mint);
                    ui.right(value_at, value, Tone::Mute);
                }
            }
        }
        let chart = layout::top(area, self.rows()).1;
        if let Some(trend) = &self.trend {
            trend.draw(ui, chart);
        }
    }
}

fn heat<'a>(world: &'a World) -> Option<Section<'a>> {
    let thermal = world.snapshot.system.thermal.as_ref()?;
    let (what, heat) = match (thermal.cpu, thermal.gpu, &thermal.hottest) {
        (Some(cpu), _, _) => ("The processor.", cpu),
        (None, Some(gpu), _) => ("The graphics.", gpu),
        (None, None, Some(sensor)) => ("The hottest part.", sensor.temp),
        (None, None, None) => return None,
    };
    let hot = match thermal.cpu {
        Some(_) => processor_is_hot(world),
        None => heat.0.round() >= HOT_CELSIUS,
    };
    let (word, tone) = match heat.0.round() {
        _ if hot => ("Hot", Tone::Red),
        WARM.. => ("Warm", Tone::Ink),
        _ => ("Cool", Tone::Ink),
    };
    let remembered = thermal.cpu.or(thermal.gpu).is_some();
    let what = match thermal.gpu.filter(|_| thermal.cpu.is_some()) {
        Some(gpu) => format!("{what} Graphics is {:.0}°.", gpu.0),
        None => what.to_string(),
    };
    let mut lines = vec![Line::Note(what)];
    lines.extend(fans(world.snapshot).map(Line::Note));
    Some(Section {
        name: "Heat".into(),
        value: format!("{:.0}° {word}", heat.0),
        tone: tone.bold(),
        lines,
        trend: remembered.then_some(Trend {
            series: &world.history.heat,
            floor: COOLEST_CELSIUS,
            ceiling: HEAT_TOP,
            tone: if tone == Tone::Red {
                Tone::Red
            } else {
                Tone::Mint
            },
            unit: "°",
        }),
    })
}

fn fans(snapshot: &Snapshot) -> Option<String> {
    let Fans { fans, .. } = snapshot.system.fans.as_ref()?;
    let top = fans.iter().map(|fan| fan.rpm.0).max();
    Some(match (fans.len(), top) {
        (_, None) if snapshot.host.os != Os::Macos => return None,
        (_, None) => "This Mac has no fan to cool it.".into(),
        (1, Some(0)) => "The fan is off.".into(),
        (_, Some(0)) => "The fans are off.".into(),
        (1, Some(rpm)) => format!("The fan makes {rpm} turns a minute."),
        (_, Some(rpm)) => format!("Fans make {rpm} turns a minute."),
    })
}

fn graphics<'a>(world: &'a World, gpu: &Gpu) -> Section<'a> {
    let mut lines = vec![Line::Meter(gpu.usage.get())];
    if let Some(memory) = &gpu.memory {
        let (used, total) = (words::memory(memory.used), words::memory(memory.total));
        lines.push(Line::Note(format!("{used} of its {total} memory taken")));
    }
    Section {
        name: "Graphics".into(),
        value: format!("{:.0}%", gpu.usage.get()),
        tone: Tone::Ink.bold(),
        lines,
        trend: Some(Trend {
            series: &world.history.graphics,
            floor: 0.0,
            ceiling: 100.0,
            tone: Tone::Mint,
            unit: "%",
        }),
    }
}

fn several_graphics(gpus: &[Gpu]) -> Section<'static> {
    let line = |gpu: &Gpu| Line::Part {
        name: gpu.name.clone().into(),
        value: format!("{:.0}%", gpu.usage.get()),
        share: gpu.usage.get(),
    };
    let mut lines: Vec<Line> = gpus.iter().take(MOST_GPUS).map(line).collect();
    if gpus.len() > MOST_GPUS {
        lines.push(Line::Note(format!("and {} more", gpus.len() - MOST_GPUS)));
    }
    Section {
        name: "Graphics".into(),
        value: format!("{} chips", gpus.len()),
        tone: Tone::Ink.bold(),
        lines,
        trend: None,
    }
}

fn power<'a>(world: &'a World, power: &Power) -> Option<Section<'a>> {
    let parts = [
        ("Processor", power.cpu),
        ("Graphics", power.gpu),
        ("Neural engine", power.ane),
        ("Memory", power.ram),
    ];
    let total = watts_drawn(power)?;
    if total <= 0.0 {
        return None;
    }
    let about = match power.quality {
        PowerQuality::Measured => "",
        PowerQuality::Estimated | PowerQuality::Unknown => "about ",
    };
    let part = |(name, watts): (&'static str, Option<pitwall_core::units::Watts>)| {
        let watts = watts.filter(|watts| watts.0 >= 0.05)?.0;
        Some(Line::Part {
            name: name.into(),
            value: format!("{watts:.1} W"),
            share: watts / total * 100.0,
        })
    };
    Some(Section {
        name: "Power".into(),
        value: format!("{about}{total:.0} W"),
        tone: Tone::Ink.bold(),
        lines: parts.into_iter().filter_map(part).collect(),
        trend: Some(Trend {
            series: &world.history.power,
            floor: 0.0,
            ceiling: round_ceiling(&world.history.power),
            tone: Tone::Mint,
            unit: " W",
        }),
    })
}

pub fn battery_words(battery: &Battery) -> (&'static str, Option<String>) {
    let time = |seconds: u32| {
        let about = if seconds < 60 { "" } else { "about " };
        format!("{about}{}", words::duration(u64::from(seconds) * 1000))
    };
    match battery.state {
        BatteryState::Charging { full_in_s } => (
            "Charging",
            full_in_s.map(|s| format!("Full in {}.", time(s))),
        ),
        BatteryState::Discharging { empty_in_s } => (
            "In use",
            empty_in_s.map(|s| format!("Lasts {} more.", time(s))),
        ),
        BatteryState::Full => ("Full", None),
        BatteryState::NotCharging if battery.charge.get() >= HELD_ON_PURPOSE_FROM => {
            ("Plugged in", Some("Held below full to protect it.".into()))
        }
        BatteryState::NotCharging => ("Plugged in", Some("It is not charging now.".into())),
        BatteryState::Unknown => ("", None),
    }
}

fn battery(battery: &Battery) -> Section<'static> {
    let (word, sentence) = battery_words(battery);
    let mut lines: Vec<Line> = sentence.map(Line::Note).into_iter().collect();
    if let Some(cycles) = battery.cycles {
        lines.push(Line::Note(format!("Charged {cycles} times so far.")));
    }
    Section {
        name: "Battery".into(),
        value: format!("{:.0}% {word}", battery.charge.get())
            .trim_end()
            .into(),
        tone: Tone::Ink.bold(),
        lines,
        trend: None,
    }
}

fn short(name: &str, percent: f32) -> Section<'static> {
    Section {
        name: name.into(),
        value: format!("{percent:.0}%"),
        tone: Tone::Ink.bold(),
        lines: vec![Line::Meter(percent)],
        trend: None,
    }
}

fn sections<'a>(world: &'a World, shown: &[Subject]) -> Vec<Section<'a>> {
    let system = &world.snapshot.system;
    let left = |subject| !shown.contains(&subject);
    let mut all = Vec::new();
    if let Some(memory) = system.memory.as_ref().filter(|_| left(Subject::Memory)) {
        let taken = Percent::from_ratio(memory.used.0, memory.total.0);
        all.push(short("Memory", taken.get()));
    }
    if let Some(cpu) = system.cpu.as_ref().filter(|_| left(Subject::Processor)) {
        all.push(short("Processor", cpu.usage.get()));
    }
    all.extend(heat(world));
    match &system.gpus[..] {
        [] => {}
        [gpu] => all.push(graphics(world, gpu)),
        gpus => all.push(several_graphics(gpus)),
    }
    if left(Subject::Battery) {
        all.extend(system.power.as_ref().and_then(|p| power(world, p)));
        all.extend(system.battery.as_ref().map(battery));
    }
    if let Some(network) = &system.network {
        all.push(Section {
            name: "Network".into(),
            value: String::new(),
            tone: Tone::Ink.into(),
            lines: vec![
                Line::Pair("↓ Coming in", rate(network.rx.0)),
                Line::Pair("↑ Going out", rate(network.tx.0)),
            ],
            trend: None,
        });
    }
    all
}

fn columns<'a>(mut sections: Vec<Section<'a>>, width: u16) -> Vec<Vec<Section<'a>>> {
    let wanted = usize::from(((width + 4) / (COLUMN_MIN + 4)).clamp(1, 3));
    let height = |sections: &[Section]| sections.iter().map(|s| s.rows() + 1).sum::<u16>();
    let mut columns = Vec::new();
    for left in (1..=wanted).rev() {
        let goal = height(&sections) / u16::try_from(left).unwrap_or(1);
        let mut take = 1.min(sections.len());
        while left > 1 && take < sections.len() && height(&sections[..take + 1]) <= goal + 1 {
            take += 1;
        }
        let rest = sections.split_off(if left == 1 { sections.len() } else { take });
        columns.push(std::mem::replace(&mut sections, rest));
    }
    columns.retain(|column| !column.is_empty());
    columns
}

const FRAME: u16 = 4;

pub fn need(world: &World, shown: &[Subject], width: u16, flow: bool) -> Need {
    let inner = width.saturating_sub(4);
    let sections = sections(world, shown);
    if sections.is_empty() {
        return Need { least: 0, most: 0 };
    }
    let charts = sections.iter().filter(|section| section.trend.is_some());
    let charts = u16::try_from(charts.count()).unwrap_or(0);
    let flowed = columns(sections, if flow { inner } else { 0 });
    let tallest = flowed
        .iter()
        .map(|column| column.iter().map(|s| s.rows() + 1).sum::<u16>() - 1);
    let least = FRAME + tallest.max().unwrap_or(0);
    let most = least + charts * CHART_MAX;
    Need { least, most }
}

pub fn draw(ui: &mut Ui, area: Rect, world: &World, shown: &[Subject], flow: bool) {
    let inner = ui.card(area, Surface::Card);
    let title = format!("The rest of this {}", noun(&world.snapshot.host));
    ui.text(layout::row(inner, 0), &title, Tone::Ink.bold());
    let body = layout::top(inner, 2).1;
    let columns = columns(sections(world, shown), if flow { inner.width } else { 0 });
    let count = u16::try_from(columns.len()).unwrap_or(1);
    for (column, slot) in columns.iter().zip(layout::columns(body, count, 4)) {
        draw_column(ui, slot, column);
    }
}

fn draw_column(ui: &mut Ui, area: Rect, sections: &[Section]) {
    let fixed: u16 = sections
        .iter()
        .map(|s| s.rows() + 1)
        .sum::<u16>()
        .saturating_sub(1);
    let mut spare = area.height.saturating_sub(fixed);
    let charts = sections.iter().filter(|s| s.trend.is_some()).count();
    let mut charts = u16::try_from(charts).unwrap_or(0).min(spare / CHART_MIN);
    let mut rest = area;
    for (index, section) in sections.iter().enumerate() {
        let mut rows = section.rows();
        if section.trend.is_some() && charts > 0 {
            let chart = (spare / charts).min(CHART_MAX);
            (spare, charts, rows) = (spare - chart, charts - 1, rows + chart);
        }
        let (at, below) = layout::top(rest, rows);
        section.draw(ui, at);
        let (gap, below) = layout::top(below, 1);
        if index + 1 < sections.len() {
            ui.rule(gap);
        }
        rest = below;
    }
}

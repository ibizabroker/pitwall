use pitwall_core::snapshot::{CoreClass, CoreClassUsage, Cpu, ProcScope};
use pitwall_core::units::Percent;
use ratatui::layout::Rect;

use super::panel::{Need, Panels, Rows, SIDE_MIN, WHO, list, list_and_side, list_rows};
use super::trend::Trend;
use super::users::{Resource, most};
use super::verdict::processor_is_hot;
use crate::tui::ui::text::{self, width};
use crate::tui::ui::{Kind, Slim, Surface, Tone, Ui, layout};

impl Panels<'_> {
    pub fn processor_need(&self, cpu: &Cpu, width: u16, lead: bool) -> Need {
        let inner = width.saturating_sub(4);
        let users = list_rows(most(self.users, Resource::Processor).len());
        let short = if inner >= SIDE_MIN {
            11
        } else {
            2 + 2 + 5 + 1 + u16::try_from(cpu.classes.len()).unwrap_or(0)
        };
        let least = match (lead, inner >= SIDE_MIN) {
            (true, true) => 18,
            (true, false) => short + 1 + users.min(8),
            (false, _) => short,
        };
        Need {
            least,
            most: (short + 1 + users + 10).max(least),
        }
    }

    pub fn processor(&self, ui: &mut Ui, area: Rect, cpu: &Cpu, surface: Surface) {
        let mut rows = Rows(ui.card(area, surface));
        let wide = rows.0.width >= SIDE_MIN;
        let listed = rows.left() >= if wide { 16 } else { 15 };
        let title = rows.take(1);
        let used = ui.text(title, "Processor", Tone::Ink.bold()) + 2;
        let title = layout::left(title, used).1;
        let busy = format!("{:.0}% busy", cpu.usage.get());
        let used = ui.text(title, &busy, Tone::Ink) + 3;
        if matches!(surface, Surface::Flagged | Surface::Alarm)
            && processor_is_hot(self.world)
            && let Some(thermal) = &self.world.snapshot.system.thermal
            && let Some(heat) = thermal.cpu
        {
            ui.right(
                layout::left(title, used).1,
                &format!("{:.0}° Hot", heat.0),
                Tone::Red.bold(),
            );
        } else if !listed {
            let line = if wide {
                layout::left(title, used).1
            } else {
                rows.take(1)
            };
            self.busiest(ui, line);
        }
        let trend = Trend {
            series: &self.world.history.cpu,
            floor: 0.0,
            ceiling: 100.0,
            tone: Tone::Mint,
            unit: "%",
        };
        let users = most(self.users, Resource::Processor).len();
        let listed_rows = if listed {
            (rows.left() / 2)
                .min(list_rows(users))
                .max(8.min(rows.left() / 2))
        } else {
            0
        };
        if wide && area.width >= 110 && listed {
            rows.take(1);
            let chart = rows.take(rows.left() - listed_rows.max(rows.left() / 2) - 1);
            trend.draw(ui, chart);
            rows.take(1);
            let column = area.width / 3;
            list_and_side(
                ui,
                rows.0,
                column,
                |ui, at| list(ui, at, self, Resource::Processor, WHO),
                |ui, at| cores(ui, at, cpu),
            );
            return;
        }
        let class_rows = u16::try_from(cpu.classes.len()).unwrap_or(0);
        let upper = rows.take(rows.left() - listed_rows - u16::from(listed));
        if wide {
            let (chart, cores_at) = layout::right(upper, 28);
            trend.draw(ui, layout::right(chart, 3).0);
            cores(ui, cores_at, cpu);
        } else {
            let (chart, averages) = layout::bottom(upper, class_rows);
            trend.draw(ui, chart);
            for (row, class) in (0..).zip(classes(cpu)) {
                let line = layout::row(averages, row);
                let (name, rest) = layout::left(line, 13);
                let (meter, value) = layout::right(rest, 5);
                ui.text(name, class_words(class.class).0, Tone::Mute);
                ui.slim(meter, Slim::Percent(class.usage.get()), Tone::Mint);
                ui.right(value, &percent(class.usage), Tone::Ink);
            }
        }
        if listed {
            rows.take(1);
            list(ui, rows.0, self, Resource::Processor, WHO);
        }
    }

    fn busiest(&self, ui: &mut Ui, line: Rect) {
        let everything = self.world.snapshot.processes.scope == ProcScope::All;
        let most = most(self.users, Resource::Processor);
        let Some(first) = most.first().filter(|_| everything) else {
            return;
        };
        let (says, label) = if first.leftover {
            (" are using the most", "Stop them")
        } else {
            (" is using the most", "See it")
        };
        let (text_at, _) = layout::right(line, width(label) + 2);
        let name = text::fit(&first.name, text_at.width.saturating_sub(width(says)));
        let text = format!("{name}{says}");
        let used = ui.text(text_at, &text, Tone::Mute);
        let link = layout::left(layout::left(line, used + 2).1, width(label)).0;
        ui.button(link, label, Kind::Link, first.open.clone());
    }
}

fn class_words(class: CoreClass) -> (&'static str, &'static str) {
    match class {
        CoreClass::Performance => ("Fast cores", "heavy work"),
        CoreClass::Efficiency => ("Saver cores", "light work"),
        CoreClass::Uniform => ("Cores", "all the same"),
        CoreClass::Unknown => ("Other cores", ""),
    }
}

fn classes(cpu: &Cpu) -> Vec<&CoreClassUsage> {
    let mut classes: Vec<_> = cpu.classes.iter().collect();
    classes.sort_by_key(|usage| usage.class != CoreClass::Performance);
    classes
}

fn percent(value: Percent) -> String {
    format!("{:.0}%", value.get())
}

fn cores(ui: &mut Ui, area: Rect, cpu: &Cpu) {
    const LEVELS: [&str; 7] = ["▁", "▂", "▃", "▄", "▅", "▆", "▇"];
    let area = layout::left(area, 56).0;
    let count = u16::try_from(cpu.classes.len()).unwrap_or(1);
    let columns = layout::columns(area, count, 2);
    let body_rows = area.height.saturating_sub(3);
    let width_each = columns.first().map_or(0, |column| column.width);
    let across = ((width_each + 2) / 15).max(1);
    let largest = cpu
        .classes
        .iter()
        .map(|class| class.core_ids.len())
        .max()
        .unwrap_or(0);
    let meters = largest <= usize::from(across) * usize::from(body_rows);
    for (class, column) in classes(cpu).into_iter().zip(columns) {
        let (name, work) = class_words(class.class);
        ui.text(layout::row(column, 0), name, Tone::Ink.bold());
        ui.text(layout::row(column, 1), work, Tone::Mute);
        let body = layout::top(column, 3).1;
        let busy: Vec<Percent> = class
            .core_ids
            .iter()
            .filter_map(|id| cpu.cores.get(usize::from(*id)))
            .copied()
            .collect();
        if !meters {
            meter_line(ui, layout::row(body, 0), class.usage);
            let line: Vec<&str> = busy
                .iter()
                .map(|busy| LEVELS[(busy.get() / 100.0 * 6.0).round() as usize])
                .collect();
            for (row, chunk) in (1..body.height).zip(line.chunks(usize::from(column.width.max(1))))
            {
                ui.text(layout::row(body, row), &chunk.concat(), Tone::Mint);
            }
            continue;
        }
        let slots = layout::columns(body, across, 2);
        let down = busy.len().div_ceil(usize::from(across)).max(1);
        for (index, busy) in busy.into_iter().enumerate() {
            let row = u16::try_from(index % down).unwrap_or(0);
            meter_line(ui, layout::row(slots[index / down], row), busy);
        }
    }
}

fn meter_line(ui: &mut Ui, line: Rect, busy: Percent) {
    let (meter, value) = layout::right(line, 5);
    ui.slim(meter, Slim::Percent(busy.get()), Tone::Mint);
    ui.right(value, &percent(busy), Tone::Ink);
}

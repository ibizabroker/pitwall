use pitwall_cli::clock::{self, Clock};
use pitwall_core::snapshot::Threshold;
use ratatui::layout::Rect;

use super::rows::Row;
use crate::tui::screens::{World, words};
use crate::tui::ui::{Slim, Surface, Tone, Ui, layout};

const DAYS: i64 = 7;
const NAMES: usize = 8;
const LABEL: u16 = 24;

pub fn draw(ui: &mut Ui, area: Rect, rows: &[Row], clock: Clock, world: &World) {
    let today = clock.local(world.now()).day;
    let count = |day: i64| -> usize {
        let times = rows.iter().flat_map(|row| &row.times);
        times.filter(|at| clock.local(**at).day == day).count()
    };
    let days: Vec<(String, usize)> = (0..=DAYS)
        .map(|back| today - back)
        .filter(|day| today - day < DAYS || count(*day) > 0)
        .map(|day| {
            let name: String = match today - day {
                0 => "Today".into(),
                1 => "Yesterday".into(),
                DAYS => clock::date(day),
                _ => clock::weekday(day).into(),
            };
            (name, count(day))
        })
        .collect();
    let rest = bars(ui, area, "The last 7 days", &days);

    let mut agents: Vec<(String, usize)> = Vec::new();
    for row in rows.iter().filter(|row| row.waited) {
        match agents.iter_mut().find(|(name, _)| *name == row.who) {
            Some((_, times)) => *times += row.times.len(),
            None => agents.push((row.who.clone(), row.times.len())),
        }
    }
    agents.sort_by_key(|(_, times)| std::cmp::Reverse(*times));
    agents.truncate(NAMES);
    let once = agents.iter().all(|(_, times)| *times == 1);
    let rest = if once {
        rest
    } else {
        bars(ui, rest, "Who waited for you most", &agents)
    };
    if rest.height >= what_rows(world, rest.width) {
        what_shows_up(ui, rest, world);
    }
}

fn bars(ui: &mut Ui, area: Rect, title: &str, lines: &[(String, usize)]) -> Rect {
    let height = u16::try_from(2 * lines.len()).unwrap_or(0) + 3;
    let (at, rest) = layout::top(area, height);
    if at.height < height {
        return area;
    }
    let inner = ui.card(at, Surface::Card);
    ui.text(layout::row(inner, 0), title, Tone::Ink.bold());
    let most = lines
        .iter()
        .map(|(_, count)| *count)
        .max()
        .unwrap_or(0)
        .max(1);
    for (i, (name, count)) in (2..).step_by(2).zip(lines) {
        let line = layout::row(inner, i);
        let (label, line) = layout::left(line, LABEL);
        ui.text(layout::right(label, 2).0, name, Tone::Ink);
        let (bar, number) = layout::right(line, 5);
        if *count > 0 {
            ui.right(number, &count.to_string(), Tone::Ink);
            let share = Slim::OfLargest(*count as f32 / most as f32);
            ui.slim(bar, share, Tone::Mint);
        } else {
            ui.text(bar, "Nothing", Tone::Mute);
        }
    }
    layout::top(rest, 1).1
}

fn shows_up(world: &World) -> Vec<String> {
    let levels = &world.config.daemon.thresholds;
    let levels = levels.iter().filter_map(|level| Threshold::percent(*level));
    let levels: Vec<String> = levels.map(|level| format!("{:.0}%", level.get())).collect();
    let limit = match levels.split_last() {
        Some((last, [])) => format!("A limit passes {last}, or renews."),
        Some((last, more)) => format!("A limit passes {} or {last}, or renews.", more.join(", ")),
        None => "A limit renews.".into(),
    };
    vec![
        "An agent asks for permission or finishes its turn.".into(),
        limit,
        "Memory gets tight, or goes back to normal.".into(),
        "A session ends and leaves programs on.".into(),
        "A session opens a port that other devices can reach.".into(),
    ]
}

const KEPT: &str = "pitwall keeps 7 days, and notes only what happens while it runs.";

fn what_rows(world: &World, width: u16) -> u16 {
    let inside = width.saturating_sub(4);
    let lines = shows_up(world);
    let rows = lines
        .iter()
        .map(|line| words::rows(line, inside.saturating_sub(2)));
    5 + rows.sum::<u16>() + words::rows(KEPT, inside)
}

pub fn what_shows_up(ui: &mut Ui, area: Rect, world: &World) {
    let area = layout::top(area, what_rows(world, area.width)).0;
    let inner = ui.card(area, Surface::Card);
    ui.text(
        layout::row(inner, 0),
        "What shows up here",
        Tone::Ink.bold(),
    );
    let mut rest = layout::top(inner, 2).1;
    for line in shows_up(world) {
        let (dot, words) = layout::left(rest, 2);
        ui.text(layout::row(dot, 0), "●", Tone::Mint);
        let used = ui.paragraph(words, &line, Tone::Ink);
        rest = layout::top(rest, used).1;
    }
    ui.paragraph(layout::top(rest, 1).1, KEPT, Tone::Mute);
}

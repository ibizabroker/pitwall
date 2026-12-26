use pitwall_core::snapshot::UsagePoint;
use pitwall_core::units::{Percent, UnixMillis};
use ratatui::layout::Rect;
use ratatui::style::Color;

use super::braille::{Cells, Point, Stroke};
use super::model::{Limit, Outlook};
use crate::tui::graphics::{Mark, TINT};
use crate::tui::ui::{Fill, Pen, Tier, Tone, Ui, Underlay, layout, text};
use pitwall_cli::clock::{self, Clock};

const MINUTE_MS: u64 = 60_000;
const HOUR_MS: u64 = 60 * MINUTE_MS;
const AXIS: u16 = 6;
const GAP_MS: u64 = 30 * MINUTE_MS;
const GAPS_ACROSS: u64 = 66;
const KNOWN: f32 = 0.2;
const DRY: f32 = 0.12;
const GRID: f32 = 0.5;

struct Scale {
    from: u64,
    to: u64,
}

impl Scale {
    fn of(limit: &Limit, points: &[UsagePoint], now: UnixMillis) -> Option<Self> {
        let newest = points.last()?.at.0;
        let from = limit.start().map_or(points.first()?.at.0, |start| start.0);
        let to = match (limit.renewal, limit.outlook) {
            (Some(renewal), _) => renewal.at.0,
            (None, Outlook::RunsOut(at)) => at.0.max(now.0) + at.0.saturating_sub(from) / 8,
            (None, _) => now.0.max(newest),
        };
        (to > from + MINUTE_MS).then_some(Self { from, to })
    }

    fn across(&self, at: UnixMillis) -> f32 {
        let span = (self.to - self.from) as f32;
        (at.0.saturating_sub(self.from) as f32 / span).clamp(0.0, 1.0)
    }

    fn place(&self, point: &UsagePoint) -> Point {
        (self.across(point.at), point.used.get())
    }

    fn gap(&self, a: &UsagePoint, b: &UsagePoint) -> bool {
        let limit = GAP_MS.max((self.to - self.from) / GAPS_ACROSS);
        b.at.0.saturating_sub(a.at.0) > limit
    }
}

fn path(limit: &Limit, points: &[UsagePoint]) -> Vec<UsagePoint> {
    let start = limit.start().map(|at| UsagePoint {
        at,
        used: Percent::ZERO,
    });
    start.into_iter().chain(points.iter().copied()).collect()
}

pub fn has_gaps(limit: &Limit, now: UnixMillis) -> bool {
    let points = limit.points();
    let Some(scale) = Scale::of(limit, &points, now) else {
        return false;
    };
    let path = path(limit, &points);
    path.windows(2).any(|pair| scale.gap(&pair[0], &pair[1]))
}

fn settled(points: &[UsagePoint], now: UnixMillis) -> UnixMillis {
    let first = points.first().map_or(now.0, |point| point.at.0);
    let step = (now.0.saturating_sub(first) / 512)
        .max(1)
        .next_power_of_two();
    UnixMillis(now.0.div_ceil(step) * step)
}

pub fn draw(ui: &mut Ui, area: Rect, limit: &Limit, clock: Clock, now: UnixMillis) {
    let points = limit.points();
    let end = if ui.tier == Tier::Rich {
        settled(&points, now)
    } else {
        now
    };
    let scale = Scale::of(limit, &points, end);
    let (Some(scale), true) = (scale, area.height >= 4 && area.width > AXIS + 12) else {
        ui.text(
            layout::row(area, 0),
            "Not enough readings to draw yet.",
            Tone::Mute,
        );
        return;
    };
    let (body, days) = layout::bottom(area, 1);
    let (axis, plot) = layout::left(body, AXIS);
    let mut cells = Cells::new(plot);
    let levels: &[f32] = if plot.height >= 16 {
        &[0.0, 25.0, 50.0, 75.0, 100.0]
    } else {
        &[0.0, 50.0, 100.0]
    };
    for level in levels {
        cells.line((0.0, *level), (1.0, *level), ui.theme.line(), Stroke::Solid);
        let y = cells.cell((0.0, *level)).1;
        let label = layout::right(
            Rect {
                y,
                height: 1,
                ..axis
            },
            1,
        );
        ui.right(label.0, &format!("{level:.0}%"), Tone::Mute);
    }
    cells.forget();
    if limit.start().is_some() {
        let mute = ui.theme.pen(Tone::Mute);
        cells.line((0.0, 0.0), (1.0, 100.0), mute, Stroke::Solid);
    }

    let (tone, here) = (limit.tone(), points[points.len() - 1]);
    let strong = ui.theme.pen(tone.bold());
    let end = forecast_end(limit, &scale, &here);
    if let Some(end) = end {
        cells.line(scale.place(&here), end, strong, Stroke::Dashed);
    }
    let (runs, gaps) = runs(&scale, &path(limit, &points));
    for (from, to) in &gaps {
        cells.line(*from, *to, strong, Stroke::Dotted);
    }
    for run in &runs {
        for pair in run.windows(2) {
            cells.line(pair[0], pair[1], strong, Stroke::Bold);
        }
    }
    let alone = alone(&scale, &points);
    for point in &alone {
        cells.dot(*point, strong);
    }

    let out = match limit.outlook {
        Outlook::RunsOut(at) => Some(scale.across(at)),
        Outlook::UsedUp => Some(scale.across(here.at)),
        _ => None,
    };
    let ran_out = out.filter(|_| matches!(limit.outlook, Outlook::RunsOut(_)));
    let here = scale.place(&here);
    let shapes = Shapes {
        levels,
        runs: &runs,
        gaps: &gaps,
        alone: &alone,
        pace: limit.start().is_some(),
        forecast: end.map(|end| (here, end)),
        out,
        renews: limit.renewal.is_some(),
        here,
        ran_out,
    };
    let marks = shapes.marks(plot, tone, ui);
    let edge = layout::right(plot, 1).1;
    let (x, y) = cells.cell(here);
    let end = ran_out.map(|out| cells.cell((out, 100.0)).0);
    ui.plot(plot, marks, |ui| {
        shade(ui, plot, plot, &runs, tone, out);
        cells.paint(ui);
        if limit.renewal.is_some() {
            for y in edge.top()..edge.bottom() {
                ui.put(edge.x, y, "│", ui.theme.pen(Tone::Ink.bold()));
            }
        }
        ui.put(x, y, "●", strong);
        if let Some(x) = end {
            ui.put(x, plot.y, "●", ui.theme.pen(Tone::Red.bold()));
        }
    });
    time_labels(ui, days, &scale, clock, now);
    if limit.renewal.is_some() {
        cells.block(edge);
    }
    cells.block(Rect::new(x, y, 1, 1));
    if let (Outlook::RunsOut(at), Some(x)) = (limit.outlook, end) {
        cells.block(Rect::new(x, plot.y, 1, 1));
        label_end(ui, &mut cells, limit, x, &runs_out(at, clock, now));
    }
    label_now(ui, &mut cells, limit, (x, y), now);
    if limit.start().is_some() {
        label_pace(ui, &mut cells);
    }
    if ui.tier == Tier::Rich {
        for label in &cells.labels {
            shade(ui, plot, *label, &runs, tone, out);
            ui.under.push(Underlay::Cover { area: *label });
        }
    }
}

type Stretch = (Point, Point);

fn runs(scale: &Scale, path: &[UsagePoint]) -> (Vec<Vec<Point>>, Vec<Stretch>) {
    let mut gaps = Vec::new();
    let runs = path
        .chunk_by(|a, b| {
            let gap = scale.gap(a, b);
            if gap {
                gaps.push((scale.place(a), scale.place(b)));
            }
            !gap
        })
        .map(|run| run.iter().map(|point| scale.place(point)).collect())
        .collect();
    (runs, gaps)
}

fn alone(scale: &Scale, points: &[UsagePoint]) -> Vec<Point> {
    let groups = points.chunk_by(|a, b| !scale.gap(a, b));
    groups
        .filter(|group| group.len() == 1)
        .map(|group| scale.place(&group[0]))
        .collect()
}

struct Shapes<'a> {
    levels: &'a [f32],
    runs: &'a [Vec<Point>],
    gaps: &'a [Stretch],
    alone: &'a [Point],
    pace: bool,
    forecast: Option<Stretch>,
    out: Option<f32>,
    renews: bool,
    here: Point,
    ran_out: Option<f32>,
}

impl Shapes<'_> {
    fn marks(&self, plot: Rect, tone: Tone, ui: &Ui) -> Vec<Mark> {
        let colour = |tone| ui.colour(tone);
        let card = ui.theme.fill(Fill::Card).bg.unwrap_or_default();
        let tint = |tone, amount| blend(card, Some(colour(tone)), amount / TINT);
        let (known, dry) = (tint(tone, KNOWN), tint(Tone::Red, DRY));
        let tone = colour(tone);
        let at = |(x, y): Point| (x, y / 100.0);
        let line = |points: Vec<Point>, color, dashed| Mark::Line {
            points: points.into_iter().map(at).collect(),
            color,
            dashed,
        };
        let area = |points: Vec<Point>, color| Mark::Area {
            points: points.into_iter().map(at).collect(),
            color,
        };
        let grid = blend(card, ui.theme.line().fg, GRID).unwrap_or(card);
        let level = |level: &f32| line(vec![(0.0, *level), (1.0, *level)], grid, false);
        let mut marks: Vec<_> = self.levels.iter().map(level).collect();
        for run in self.runs {
            marks.extend(known.map(|known| area(run.clone(), known)));
        }
        let dry = self.out.zip(dry);
        marks.extend(dry.map(|(out, dry)| area(vec![(out, 100.0), (1.0, 100.0)], dry)));
        if self.pace {
            marks.push(line(
                vec![(0.0, 0.0), (1.0, 100.0)],
                colour(Tone::Mute),
                true,
            ));
        }
        marks.extend(self.forecast.map(|(a, b)| line(vec![a, b], tone, true)));
        for (a, b) in self.gaps {
            let columns = (b.0 - a.0) * f32::from(plot.width);
            let rows = (b.1 - a.1) / 100.0 * f32::from(plot.height) * 2.0;
            let dots = columns.hypot(rows).max(1.0) as u16;
            for dot in 0..=dots {
                let along = f32::from(dot) / f32::from(dots);
                let on = (a.0 + (b.0 - a.0) * along, a.1 + (b.1 - a.1) * along);
                marks.push(line(vec![on, on], tone, false));
            }
        }
        for run in self.runs {
            marks.push(line(run.clone(), tone, false));
        }
        if self.renews {
            marks.push(line(
                vec![(1.0, 0.0), (1.0, 100.0)],
                colour(Tone::Ink),
                false,
            ));
        }
        let near = |pair: &[Point]| (pair[1].0 - pair[0].0) * f32::from(plot.width) < 4.0;
        let alone = match self.alone.windows(2).any(near) {
            true => &[],
            false => self.alone,
        };
        marks.extend(alone.iter().chain([&self.here]).map(|point| Mark::Dot {
            at: at(*point),
            color: tone,
        }));
        marks.extend(self.ran_out.map(|out| Mark::Dot {
            at: at((out, 100.0)),
            color: colour(Tone::Red),
        }));
        marks
    }
}

fn forecast_end(limit: &Limit, scale: &Scale, here: &UsagePoint) -> Option<Point> {
    match limit.outlook {
        Outlook::RunsOut(at) => Some((scale.across(at), 100.0)),
        Outlook::Lasts => {
            let left = limit.renewal?.at.0.saturating_sub(here.at.0);
            let more = limit.burn_per_hour()? * left as f32 / HOUR_MS as f32;
            Some((1.0, here.used.get() + more))
        }
        _ => None,
    }
}

fn runs_out(at: UnixMillis, clock: Clock, now: UnixMillis) -> String {
    let about = clock::rough(at);
    let time = clock.time(about);
    match clock.day_name(about, now).as_str() {
        _ if at <= now => "May have run out by now".into(),
        "today" => format!("Runs out around {time}"),
        day => format!("Runs out {day}, {time}"),
    }
}

fn label_end(ui: &mut Ui, cells: &mut Cells, limit: &Limit, x: u16, says: &str) {
    let before = -i32::from(text::width(says)) - 4;
    let spots = [(3, 1), (3, 2), (2, 1), (before, 1), (before, 0)];
    let top = (x, cells.area.y);
    let under = cells.label(ui, top, &spots, says, Tone::Red.bold());
    if let Some(under) = under.filter(|_| limit.renewal.is_some()) {
        let without = format!("No {} until it renews", limit.name.agent);
        cells.label(ui, under, &[(0, 1)], &without, Tone::Mute.into());
    }
}

fn label_now(ui: &mut Ui, cells: &mut Cells, limit: &Limit, here: (u16, u16), now: UnixMillis) {
    let share = limit.share().unwrap_or_default();
    let says = match limit.stale(now) {
        Some(stale) => format!("{share}. {stale}"),
        None => format!("Now, {share}"),
    };
    let before = -i32::from(text::width(&says)) - 2;
    let after = [(3, 1), (3, 2), (3, 3), (2, 0), (3, -1), (3, -2)];
    let spots: Vec<_> = after
        .into_iter()
        .chain([(before, -1), (before, 0), (before, -2)])
        .collect();
    cells.label(ui, here, &spots, &says, limit.tone().bold());
}

fn label_pace(ui: &mut Ui, cells: &mut Cells) {
    for share in [0.72, 0.6, 0.85, 0.5, 0.4, 0.3] {
        let on = cells.cell((share, share * 100.0));
        let spots = [(1, 1), (2, 1), (3, 1), (1, 2)];
        let placed = cells.label(ui, on, &spots, "Even pace", Tone::Mute.into());
        if placed.is_some() {
            return;
        }
    }
}

fn time_labels(ui: &mut Ui, area: Rect, scale: &Scale, clock: Clock, now: UnixMillis) {
    let plot = layout::left(area, AXIS).1;
    let mut free = plot.x;
    for (at, label, today) in ticks(scale, clock, now, plot.width) {
        let x = plot.x + (scale.across(at) * f32::from(plot.width)) as u16;
        let width = text::width(&label);
        if x < free || x + width > plot.right() {
            continue;
        }
        let pen: Pen = if today {
            Tone::Ink.bold()
        } else {
            Tone::Mute.into()
        };
        ui.text(Rect { x, width, ..plot }, &label, pen);
        free = x + width + 2;
    }
}

fn ticks(
    scale: &Scale,
    clock: Clock,
    now: UnixMillis,
    width: u16,
) -> Vec<(UnixMillis, String, bool)> {
    let span = scale.to - scale.from;
    let room = u64::from(width / 9).max(1);
    if span > 48 * HOUR_MS {
        let first = clock.local(UnixMillis(scale.from)).day;
        let last = clock.local(UnixMillis(scale.to)).day;
        let today = clock.local(now).day;
        let step = (last - first) / i64::try_from(room).unwrap_or(1) + 1;
        let name = |day: i64| {
            if last - first > 8 {
                clock::date(day)
            } else {
                clock::weekday(day)[..3].to_string()
            }
        };
        return (first..=last)
            .step_by(usize::try_from(step).unwrap_or(1))
            .map(|day| (clock.start_of(day), name(day), day == today))
            .filter(|(at, _, _)| (scale.from..scale.to).contains(&at.0))
            .collect();
    }
    let hours = span / HOUR_MS / room + 1;
    let step = [1, 2, 3, 6, 12].into_iter().find(|step| *step >= hours);
    let step = step.unwrap_or(12);
    let quarter = 15 * MINUTE_MS;
    (scale.from.div_ceil(quarter)..scale.to.div_ceil(quarter))
        .map(|quarters| UnixMillis(quarters * quarter))
        .filter(|at| {
            let local = clock.local(*at);
            local.minute == 0 && u64::from(local.hour) % step == 0
        })
        .map(|at| (at, clock.time(at), false))
        .collect()
}

fn shade(ui: &mut Ui, plot: Rect, part: Rect, runs: &[Vec<Point>], tone: Tone, out: Option<f32>) {
    let (fill, dry) = (ui.theme.pen(tone).fg, ui.theme.pen(Tone::Red).fg);
    let mark = ui.theme.pen(Tone::Mute).fg.unwrap_or(Color::Reset);
    for column in part.left() - plot.x..part.right() - plot.x {
        let x = (f32::from(column) + 0.5) / f32::from(plot.width);
        let mut pairs = runs.iter().flat_map(|run| run.windows(2));
        let level = pairs.find(|pair| pair[0].0 <= x && x <= pair[1].0);
        let level = level.map_or(0.0, |pair| {
            let (a, b) = (pair[0], pair[1]);
            a.1 + (b.1 - a.1) * (x - a.0) / (b.0 - a.0).max(f32::EPSILON)
        });
        let after = out.is_some_and(|out| x > out);
        for row in part.top() - plot.y..part.bottom() - plot.y {
            let height = 100.0 * (1.0 - (f32::from(row) + 0.5) / f32::from(plot.height));
            let (tint, amount) = match (height < level, after) {
                (true, _) => (fill, KNOWN),
                (false, true) => (dry, DRY),
                (false, false) => continue,
            };
            let cell = &mut ui.buf[(plot.x + column, plot.y + row)];
            match blend(cell.bg, tint, amount) {
                Some(mixed) => {
                    cell.bg = mixed;
                }
                None if after && (column + row) % 2 == 0 => {
                    cell.set_symbol("·").set_fg(mark);
                }
                None => {}
            }
        }
    }
}

fn blend(under: Color, over: Option<Color>, amount: f32) -> Option<Color> {
    let (Color::Rgb(r, g, b), Some(Color::Rgb(x, y, z))) = (under, over) else {
        return None;
    };
    let mix = |a: u8, b: u8| (f32::from(a) + (f32::from(b) - f32::from(a)) * amount) as u8;
    Some(Color::Rgb(mix(r, x), mix(g, y), mix(b, z)))
}

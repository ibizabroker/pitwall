use pitwall_core::snapshot::{ProcKey, Session};
use ratatui::layout::Rect;

use super::super::{World, words};
use super::who::Who;
use crate::tui::actions::Action;
use crate::tui::ui::text::width;
use crate::tui::ui::{Cols, Fill, List, Slim, Surface, Tone, Ui, layout};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Col {
    Branch,
    Agent,
    Model,
    Doing,
    Terminal,
    Started,
    Meter,
    Processor,
    Memory,
    Cost,
    Port,
}

const LEFT_TO_RIGHT: [Col; 11] = [
    Col::Branch,
    Col::Agent,
    Col::Model,
    Col::Doing,
    Col::Terminal,
    Col::Started,
    Col::Meter,
    Col::Processor,
    Col::Memory,
    Col::Cost,
    Col::Port,
];

const KEEP: [Col; 11] = [
    Col::Doing,
    Col::Processor,
    Col::Memory,
    Col::Agent,
    Col::Branch,
    Col::Cost,
    Col::Port,
    Col::Terminal,
    Col::Meter,
    Col::Started,
    Col::Model,
];

const GAP: u16 = 2;
const DOT: u16 = 2;
const FULL_BAR: f32 = 10.0;

struct Cell {
    text: String,
    pen: Tone,
}

impl Col {
    fn head(self, metered: bool) -> &'static str {
        match self {
            Self::Branch => "Branch",
            Self::Agent => "Agent",
            Self::Model => "Model",
            Self::Doing => "Doing",
            Self::Terminal => "Terminal",
            Self::Started => "Open for",
            Self::Processor if metered => "",
            Self::Meter | Self::Processor => "Processor",
            Self::Memory => "Memory",
            Self::Cost => "Cost",
            Self::Port => "Port",
        }
    }

    fn on_the_right(self) -> bool {
        matches!(
            self,
            Self::Processor | Self::Memory | Self::Cost | Self::Port
        )
    }

    fn floor(self) -> u16 {
        match self {
            Self::Doing => 18,
            Self::Meter => 9,
            Self::Processor => 4,
            Self::Memory => 7,
            Self::Port => 5,
            _ => 0,
        }
    }

    fn cell(self, who: &Who, world: &World) -> Cell {
        let (cpu, mem) = world.load(who.session);
        let (text, pen) = match self {
            Self::Branch => (who.place(28), Tone::Mute),
            Self::Agent => (words::agent_name(who.session.harness).into(), Tone::Ink),
            Self::Model => {
                let transcript = who.session.transcript.as_ref();
                (
                    transcript.and_then(|t| t.model.clone()).unwrap_or_default(),
                    Tone::Mute,
                )
            }
            Self::Doing => words::doing(who.session, world.now()),
            Self::Terminal => (who.terminal().unwrap_or_default().into(), Tone::Mute),
            Self::Started => (who.age(world).unwrap_or_default(), Tone::Mute),
            Self::Meter => (String::new(), Tone::Mint),
            Self::Processor => (world.processor(cpu), Tone::Ink),
            Self::Memory => (words::memory(mem), Tone::Ink),
            Self::Cost => (cost(who.session), Tone::Ink),
            Self::Port => (ports(who), Tone::Sky),
        };
        Cell { text, pen }
    }
}

fn cost(session: &Session) -> String {
    match words::cost(session) {
        Some(_) if words::spent(session).is_none() && !session.reading_transcript => {
            "No price".into()
        }
        cost => cost.unwrap_or_default(),
    }
}

fn ports(who: &Who) -> String {
    match who.ports().as_slice() {
        [] => String::new(),
        [one] => format!(":{}", one.port),
        [first, rest @ ..] => format!(":{} +{}", first.port, rest.len()),
    }
}

struct Columns {
    name: u16,
    shown: Vec<(Col, u16, u16)>,
}

impl Columns {
    fn has(&self, col: Col) -> bool {
        self.shown.iter().any(|(shown, ..)| *shown == col)
    }

    fn of(room: u16, large: bool, agents: &[Who], world: &World) -> Self {
        let longest = |measure: &dyn Fn(&Who) -> u16| agents.iter().map(measure).max().unwrap_or(0);
        let wants = |col: Col, metered: bool, steady: bool| {
            let content = longest(&|who| width(&col.cell(who, world).text));
            let floor = if steady { col.floor() } else { 0 };
            content.max(width(col.head(metered))).max(floor).min(28)
        };
        let named = longest(&|who| width(&who.name));
        let titled = longest(&|who| who.title_width());
        let shared = if agents.iter().any(Who::has_twin) {
            20
        } else {
            13
        };
        let needs = |cols: &[Col], steady: bool| {
            let metered = cols.contains(&Col::Meter);
            let split = cols.contains(&Col::Branch);
            let name = if split { named.clamp(10, 24) } else { shared };
            let others: u16 = cols
                .iter()
                .map(|col| wants(*col, metered, steady) + GAP)
                .sum();
            DOT + name + others
        };
        let mut kept = vec![Col::Doing];
        let last = if large { KEEP.len() } else { KEEP.len() - 2 };
        for col in &KEEP[1..last] {
            kept.push(*col);
            if needs(&kept, false) > room {
                kept.pop();
                break;
            }
        }
        let metered = kept.contains(&Col::Meter);
        let split = kept.contains(&Col::Branch);
        let steady = needs(&kept, true) <= room;
        let others = needs(&kept, steady) - DOT - if split { named.clamp(10, 24) } else { shared };
        let left = room.saturating_sub(DOT + others);
        let name = left.min(if split {
            named.clamp(10, 40)
        } else {
            titled.max(shared).min(48)
        });
        let count = kept.len() as u16;
        let (each, mut odd) = ((left - name) / count, (left - name) % count);
        let mut x = DOT + name;
        let mut shown = Vec::new();
        for col in LEFT_TO_RIGHT.into_iter().filter(|col| kept.contains(col)) {
            x += GAP + each + u16::from(odd > 0);
            odd = odd.saturating_sub(1);
            let wide = wants(col, metered, steady).min(room.saturating_sub(x));
            shown.push((col, x, wide));
            x += wide;
        }
        Self { name, shown }
    }
}

pub fn outset(area: Rect) -> Rect {
    Rect {
        x: area.x.saturating_sub(1),
        width: area.width + 2,
        ..area
    }
}

pub fn one_line(ui: &mut Ui, row: Rect) -> Rect {
    let (line, below) = layout::top(row, 1);
    if !below.is_empty() {
        ui.fill(outset(below), Fill::Card);
    }
    line
}

fn height(count: usize, pitch: u16) -> u16 {
    let rows = u16::try_from(count).unwrap_or(u16::MAX);
    3 + rows.saturating_mul(pitch) + u16::from(pitch == 1)
}

pub fn least(count: usize) -> u16 {
    if count == 0 {
        0
    } else {
        height(count.min(5), 1)
    }
}

fn pitch(ui: &Ui, room: u16, count: usize) -> u16 {
    let fits = |pitch: &u16| height(count, *pitch) < room;
    let spaced = !ui.theme.outlined();
    let choices = [(4, ui.size.tall), (2, spaced)];
    let choices = choices.iter().filter(|(_, allowed)| *allowed);
    choices.map(|(pitch, _)| *pitch).find(fits).unwrap_or(1)
}

pub fn rows(ui: &Ui, room: u16, count: usize) -> u16 {
    if count == 0 {
        return 0;
    }
    let natural = height(count, pitch(ui, room, count));
    natural.min(room.saturating_sub(1))
}

pub fn draw(ui: &mut Ui, area: Rect, agents: &[Who], picked: Option<ProcKey>, world: &World) {
    if area.is_empty() || agents.is_empty() {
        return;
    }
    let pitch = pitch(ui, area.height + 1, agents.len());
    let inner = ui.card(area, Surface::Card);
    let mut body = layout::top(inner, if pitch == 4 { 1 } else { 2 }).1;
    body.height += u16::from(pitch == 2);
    let scrolls = usize::from(body.height / pitch) < agents.len();
    let room = inner.width - u16::from(scrolls);
    let columns = Columns::of(room, ui.size.cols == Cols::Large, agents, world);
    let at = |line: Rect, x: u16, width: u16| layout::left(layout::left(line, x).1, width).0;

    let busiest = agents
        .iter()
        .map(|who| world.share(world.load(who.session).0));
    let top = busiest.fold(FULL_BAR, f32::max);
    let head = layout::row(inner, 0);
    ui.text(at(head, 0, DOT + columns.name), "Running", Tone::Ink.bold());
    if scrolls && pitch < 4 {
        ui.rule(layout::row(inner, 1));
    }
    let metered = columns.has(Col::Meter);
    for (col, x, width) in &columns.shown {
        let slot = at(head, *x, *width);
        if col.on_the_right() {
            ui.right(slot, col.head(metered), Tone::Mute);
        } else {
            ui.text(slot, col.head(metered), Tone::Mute);
        }
    }

    let rows = agents.iter().map(|who| Action::Session(who.session.agent));
    let list = List {
        id: "agents-running",
        row_height: pitch,
        rows: rows.collect(),
        selected: agents
            .iter()
            .position(|who| Some(who.session.agent) == picked),
    };
    for (index, row) in ui.list(outset(body), list) {
        let who = &agents[index];
        let line = if pitch == 4 {
            layout::row(row, 1)
        } else {
            one_line(ui, row)
        };
        let (_, tone) = words::doing(who.session, world.now());
        ui.text(at(line, 0, 1), "●", tone);
        let name = at(line, DOT, columns.name);
        if columns.has(Col::Branch) {
            ui.text(name, &who.name, Tone::Ink.bold());
        } else {
            who.title(ui, name);
        }
        for (col, x, width) in &columns.shown {
            let slot = at(line, *x, *width);
            let cell = col.cell(who, world);
            if *col == Col::Meter {
                let share = world.share(world.load(who.session).0);
                ui.slim(slot, Slim::OfLargest(share / top), Tone::Mint);
            } else if col.on_the_right() {
                ui.right(slot, &cell.text, cell.pen);
            } else {
                ui.text(slot, &cell.text, cell.pen);
            }
        }
        if pitch == 4 {
            let below = layout::left(layout::row(row, 2), DOT).1;
            ui.text(below, &who.started(world), Tone::Mute);
        }
    }
}

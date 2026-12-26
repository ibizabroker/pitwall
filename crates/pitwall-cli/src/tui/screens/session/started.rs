use pitwall_core::names::{self, ProcessKind, ProcessLabel};
use pitwall_core::snapshot::{Harness, ProcKey, Process, Session, SessionState};
use pitwall_core::units::{Bytes, Cores};
use ratatui::layout::Rect;

use super::kit::{self, Item};
use super::{Msg, State};
use crate::tui::actions::Action;
use crate::tui::screens::{World, words};
use crate::tui::ui::{Fill, Surface, Tone, Ui, layout, text};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fold {
    Tools,
    Shells,
}

impl Fold {
    fn of(kind: ProcessKind) -> Option<Self> {
        match kind {
            ProcessKind::Mcp => Some(Self::Tools),
            ProcessKind::Shell => Some(Self::Shells),
            _ => None,
        }
    }

    fn title(self, count: usize) -> String {
        match self {
            Self::Tools => format!("{count} tool servers"),
            Self::Shells => format!("{count} helper shells"),
        }
    }

    fn detail(self) -> &'static str {
        match self {
            Self::Tools => "extra abilities for the agent (MCP)",
            Self::Shells => "short commands, grouped",
        }
    }
}

enum Line<'a> {
    Process {
        process: &'a Process,
        label: ProcessLabel,
        inside: bool,
    },
    Fold {
        fold: Fold,
        count: usize,
        cpu: Cores,
        mem: Bytes,
        open: bool,
    },
    Agent {
        process: &'a Process,
        name: &'static str,
    },
    Nothing(&'static str),
}

impl Line<'_> {
    fn title(&self) -> String {
        match self {
            Self::Process { label, inside, .. } => {
                format!("{}{}", if *inside { "  " } else { "" }, label.title())
            }
            Self::Fold {
                fold, count, open, ..
            } => format!("{} {}", fold.title(*count), if *open { "▾" } else { "▸" }),
            Self::Agent { name, .. } => format!("{name} itself"),
            Self::Nothing(why) => (*why).into(),
        }
    }

    fn detail(&self) -> &str {
        match self {
            Self::Process { label, .. } => label.detail().unwrap_or_default(),
            Self::Fold { fold, .. } => fold.detail(),
            Self::Agent { .. } | Self::Nothing(_) => "",
        }
    }

    fn load(&self) -> Option<(Cores, Bytes)> {
        match self {
            Self::Process { process, .. } | Self::Agent { process, .. } => {
                Some((process.cpu, process.mem))
            }
            Self::Fold { cpu, mem, .. } => Some((*cpu, *mem)),
            Self::Nothing(_) => None,
        }
    }

    fn process(&self) -> Option<&Process> {
        match self {
            Self::Process { process, .. } | Self::Agent { process, .. } => Some(process),
            Self::Fold { .. } | Self::Nothing(_) => None,
        }
    }

    fn action(&self) -> Option<Action> {
        let msg = match self {
            Self::Fold { fold, .. } => Msg::Unfold(*fold),
            _ => Msg::Pick(self.process()?.key),
        };
        Some(Action::OneSession(msg))
    }

    fn about(&self, world: &World, aged: bool) -> String {
        let Some(process) = self.process() else {
            return String::new();
        };
        let about = match self {
            Self::Agent { .. } => Some("This is the agent. Stop the session to stop it."),
            Self::Process { label, .. } => label.about(),
            _ => None,
        };
        let age = (!aged).then(|| format!("On for {}.", age(process, world)));
        let power = process.power.filter(|power| power.0 >= 0.1);
        let power = power.map(|power| format!("Uses {:.1} W.", power.0));
        let parts = [age, about.map(str::to_owned), power];
        parts.into_iter().flatten().collect::<Vec<_>>().join(" ")
    }
}

fn lines<'a>(session: &Session, state: &State, world: &World<'a>) -> Vec<Line<'a>> {
    let mut started: Vec<(&Process, ProcessLabel)> = session
        .descendants
        .iter()
        .filter_map(|key| world.snapshot.processes.get(*key))
        .map(|process| (process, names::describe(process)))
        .collect();
    started.sort_by_key(|(process, label)| (rank(label.kind()), process.key.start));
    let mut lines = Vec::new();
    let mut rest = started.into_iter().peekable();
    while let Some((process, label)) = rest.next() {
        let fold = Fold::of(label.kind());
        let mut members = vec![(process, label)];
        while let Some(next) = rest.next_if(|(_, l)| fold.is_some() && Fold::of(l.kind()) == fold) {
            members.push(next);
        }
        let group = fold.filter(|_| members.len() > 1);
        let open = group.is_none_or(|fold| state.unfolded.contains(&fold));
        if let Some(fold) = group {
            lines.push(Line::Fold {
                fold,
                count: members.len(),
                cpu: Cores(members.iter().map(|(p, _)| p.cpu.0).sum()),
                mem: Bytes(members.iter().map(|(p, _)| p.mem.0).sum()),
                open,
            });
        }
        if open {
            let inside = group.is_some();
            lines.extend(members.into_iter().map(|(process, label)| Line::Process {
                process,
                label,
                inside,
            }));
        }
    }
    if lines.is_empty() {
        lines.push(Line::Nothing(match session.harness {
            Harness::OpenCode => "pitwall can't tell what this session started.",
            _ => "No programs of its own.",
        }));
    }
    if let Some(process) = world.snapshot.processes.get(session.agent) {
        let name = words::agent_name(session.harness);
        lines.push(Line::Agent { process, name });
    }
    lines
}

fn age(process: &Process, world: &World) -> String {
    words::duration(world.now().0.saturating_sub(process.started_at.0))
}

fn rank(kind: ProcessKind) -> u8 {
    match kind {
        ProcessKind::DevServer => 0,
        ProcessKind::TestRunner => 1,
        ProcessKind::Build => 2,
        ProcessKind::Agent => 3,
        ProcessKind::Mcp => 5,
        ProcessKind::Shell => 6,
        _ => 4,
    }
}

const WIDE: u16 = 96;
const HEAD: u16 = 2;
pub const LIST: &str = "session";

pub struct Started<'a> {
    lines: Vec<Line<'a>>,
    picked: Option<ProcKey>,
    ended: bool,
    ports: Vec<(ProcKey, u16)>,
}

impl<'a> Started<'a> {
    pub fn new(session: &Session, state: &State, world: &World<'a>) -> Self {
        let lines = lines(session, state, world);
        let shown = |key: &ProcKey| {
            let mut keys = lines.iter().filter_map(|line| line.process());
            keys.any(|process| process.key == *key)
        };
        let first = || Some(lines.iter().find_map(|line| line.process())?.key);
        let picked = state.picked.filter(shown).or_else(first);
        Self {
            picked,
            lines,
            ended: matches!(session.state, SessionState::Ended { .. }),
            ports: session.ports.iter().map(|p| (p.owner, p.port)).collect(),
        }
    }

    fn is_picked(&self, line: &Line) -> bool {
        self.picked.is_some() && line.process().map(|process| process.key) == self.picked
    }

    fn line_rows(&self, line: &Line, roomy: bool, wide: bool, world: &World) -> u16 {
        if !self.is_picked(line) {
            return 1;
        }
        let about = !line.about(world, wide).is_empty();
        1 + u16::from(about) + if roomy { 2 } else { 0 }
    }

    fn rows(&self, roomy: bool, wide: bool, world: &World) -> u16 {
        let lines = self.lines.iter();
        let rows = lines.map(|line| self.line_rows(line, roomy, wide, world) + u16::from(roomy));
        let rows = rows.fold(0, u16::saturating_add);
        rows - u16::from(roomy)
    }

    pub fn height(&self, room: u16, width: u16, world: &World) -> u16 {
        let frame = HEAD + 2;
        let wide = width >= WIDE;
        let roomy = self.rows(true, wide, world).saturating_add(frame) <= room;
        let rows = self.rows(roomy, wide, world);
        rows.saturating_add(frame).min(room)
    }

    pub fn draw(&self, ui: &mut Ui, area: Rect, world: &World) {
        let inner = ui.card(area, Surface::Card);
        let list = layout::top(inner, HEAD).1;
        let list = Rect {
            x: list.x.saturating_sub(1),
            width: list.width + 2,
            ..list
        };
        let wide = area.width >= WIDE;
        let roomy = self.rows(true, wide, world) <= list.height;
        let columns = Columns::of(&self.lines, list.width.saturating_sub(4), wide);
        let title = if self.ended {
            "Still running"
        } else {
            "What it started"
        };
        let head = layout::row(inner, 0);
        let used = ui.text(head, title, Tone::Ink.bold());
        let numbers = layout::left(layout::right(head, 1).0, used + 1).1;
        columns.headings(ui, numbers);
        let items = self.lines.iter().map(|line| {
            let picked = self.is_picked(line);
            Item {
                rows: self.line_rows(line, roomy, wide, world),
                action: line.action(),
                picked,
            }
        });
        let items: Vec<Item> = items.collect();
        let gap = u16::from(roomy);
        kit::stack(ui, list, LIST, gap, items, |ui, index, row| {
            let line = &self.lines[index];
            let picked = self.is_picked(line);
            let row = layout::right(layout::left(row, 2).1, 2).0;
            let row = layout::top(row, u16::from(picked && roomy)).1;
            let first = layout::row(row, 0);
            columns.draw(ui, first, line, picked, world, &self.ports);
            if !picked {
                return;
            }
            let mut about = layout::row(row, 1);
            let beside = if columns.stop > 0 { first } else { about };
            if stop(ui, beside, line) && columns.stop == 0 {
                about = layout::right(about, STOP + 1).0;
            }
            ui.text(about, &line.about(world, columns.wide), Tone::Mute);
        });
    }
}

fn stop(ui: &mut Ui, row: Rect, line: &Line) -> bool {
    let Line::Process { process, .. } = line else {
        return false;
    };
    let ask = Action::AskStop(vec![process.key]);
    kit::quiet_danger(ui, layout::right(row, STOP).1, "Stop", Fill::Card, ask);
    true
}

const STOP: u16 = 10;
const PROCESSOR: u16 = 11;
const MEMORY: u16 = 10;
const AGE: u16 = 15;
const PORT: u16 = 8;

struct Columns {
    title: u16,
    stop: u16,
    wide: bool,
}

impl Columns {
    fn of(lines: &[Line], width: u16, wide: bool) -> Self {
        let stop = if width >= 60 { STOP + 2 } else { 0 };
        let longest = lines.iter().map(|line| text::width(&line.title())).max();
        let more = if wide { AGE + PORT } else { 0 };
        let room = width.saturating_sub(stop + PROCESSOR + MEMORY + more);
        let title = (longest.unwrap_or(0) + 3).max(18).min(room);
        Self { title, stop, wide }
    }

    fn numbers(&self, row: Rect) -> (Rect, Rect, Rect) {
        let row = layout::right(row, self.stop).0;
        let (row, memory) = layout::right(row, MEMORY);
        let (row, processor) = layout::right(row, PROCESSOR);
        (row, processor, memory)
    }

    fn extras(&self, words: Rect) -> (Rect, Rect) {
        let (rest, port) = layout::right(words, PORT);
        (layout::right(rest, AGE).1, port)
    }

    fn headings(&self, ui: &mut Ui, row: Rect) {
        let (rest, processor, memory) = self.numbers(row);
        if self.wide {
            let (age, port) = self.extras(rest);
            ui.text(age, "On for", Tone::Mute);
            ui.right(port, "Port", Tone::Mute);
        }
        if processor.width == PROCESSOR && memory.width == MEMORY {
            ui.right(processor, "Processor", Tone::Mute);
            ui.right(memory, "Memory", Tone::Mute);
        }
    }

    fn draw(
        &self,
        ui: &mut Ui,
        row: Rect,
        line: &Line,
        picked: bool,
        world: &World,
        ports: &[(ProcKey, u16)],
    ) {
        let (mut words, processor, memory) = self.numbers(row);
        let Some((cpu, mem)) = line.load() else {
            ui.text(row, &line.title(), Tone::Mute);
            return;
        };
        if self.wide {
            let (age_at, port_at) = self.extras(words);
            words = layout::right(words, AGE + PORT).0;
            if let Some(process) = line.process() {
                ui.text(age_at, &age(process, world), Tone::Mute);
                let port = ports.iter().find(|(owner, _)| *owner == process.key);
                if let Some((_, port)) = port {
                    ui.right(port_at, &format!(":{port}"), Tone::Sky);
                }
            }
        }
        let (title, detail) = layout::left(words, self.title);
        ui.text(layout::right(title, 1).0, &line.title(), Tone::Ink.bold());
        let least = match line {
            Line::Fold { fold, .. } => text::width(fold.detail()),
            _ => 12,
        };
        if detail.width >= least {
            ui.text(detail, line.detail(), Tone::Mute);
        }
        ui.right(processor, &world.processor(cpu), Tone::Ink);
        ui.right(memory, &words::memory(mem), Tone::Ink);
        if let (Line::Fold { open, .. }, true) = (line, self.stop > 0 && !picked) {
            let word = if *open { "Hide" } else { "Show" };
            ui.right(layout::right(row, self.stop).1, word, Tone::Sky);
        }
    }
}

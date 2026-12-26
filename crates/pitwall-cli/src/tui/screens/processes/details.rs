use pitwall_core::names::{self, ProcessKind};
use pitwall_core::snapshot::{BindScope, Port, ProcKey, Process};
use pitwall_core::units::{Bytes, BytesPerSec, Cores, UnixMillis, Watts};
use ratatui::layout::{Margin, Rect};

use super::head::{here, mint_edge};
use super::rows::{self, By, Entry, Item, Owner, RowId, Show};
use super::{Msg, Picked, act, table};
use crate::tui::actions::Action;
use crate::tui::screens::{World, words};
use crate::tui::ui::{Corner, Kind, Pen, Surface, Tone, Ui, layout, text};

const MOST_PORTS: usize = 3;

pub struct Facts<'t, 'a> {
    id: RowId,
    title: String,
    detail: Option<String>,
    items: Vec<&'t Item<'a>>,
    cpu: Cores,
    mem: Bytes,
    power: Option<Watts>,
    disk: Option<BytesPerSec>,
    started: UnixMillis,
    ports: Vec<&'a Port>,
}

impl<'t, 'a> Facts<'t, 'a> {
    pub fn of(entry: &Entry<'t, 'a>) -> Self {
        Self {
            id: entry.id.clone(),
            title: entry.name().to_string(),
            detail: entry.detail(),
            items: entry.items.clone(),
            cpu: entry.cpu,
            mem: entry.mem,
            power: entry.power,
            disk: entry.disk,
            started: entry.started,
            ports: entry
                .items
                .iter()
                .flat_map(|item| item.ports.clone())
                .collect(),
        }
    }

    fn lead(&self) -> &'t Item<'a> {
        self.items[0]
    }

    fn is_app(&self) -> bool {
        self.items.len() > 1
    }
}

pub fn stoppable(entry: &Entry, world: &World) -> Vec<ProcKey> {
    let can = entry
        .items
        .iter()
        .filter(|item| refusal(item, world).is_none());
    can.map(|item| item.process.key).collect()
}

pub fn refusal(item: &Item, world: &World) -> Option<String> {
    let process = item.process;
    let pid = process.key.pid;
    let own = pid == world.snapshot.pitwall.pid || pid.0 == std::process::id();
    if own || item.label.title() == "pitwall" {
        return Some("This is pitwall itself. Press q to close it.".into());
    }
    if process.uid != world.me || pid.0 <= 1 {
        return Some(match item.owner {
            Owner::OtherAccount => format!(
                "Someone else on {} started this, so only they can stop it.",
                here(world)
            ),
            _ => "This belongs to the system, so pitwall leaves it alone.".into(),
        });
    }
    let system = item.label.kind() == ProcessKind::System && item.owner.session().is_none();
    system.then(|| "The system or an app needs this, so pitwall leaves it alone.".into())
}

fn parent<'a>(process: &Process, world: &World<'a>) -> Option<&'a Process> {
    let rows = &world.snapshot.processes.rows;
    let found = rows.iter().find(|row| row.key.pid == process.ppid)?;
    (found.key.start <= process.key.start && found.key != process.key).then_some(found)
}

fn runs_pitwall(items: &[&Item], world: &World) -> bool {
    let rows = &world.snapshot.processes.rows;
    let mut at = rows.iter().find(|row| row.key.pid.0 == std::process::id());
    for _ in 0..rows.len() {
        let Some(process) = at else { break };
        if items.iter().any(|item| item.process.key == process.key) {
            return true;
        }
        at = parent(process, world);
    }
    false
}

enum Piece {
    Text(Vec<(String, Pen)>),
    Pair(&'static str, String),
}

struct Block {
    rank: u8,
    ruled: bool,
    lines: Vec<Piece>,
}

fn plain(text: &str, pen: impl Into<Pen>) -> Piece {
    Piece::Text(vec![(text.to_string(), pen.into())])
}

fn wrapped(line: &str, width: u16, most: usize, pen: impl Into<Pen>) -> Vec<Piece> {
    let pen = pen.into();
    let mut lines = vec![String::new()];
    for word in text::clean(line).split_whitespace() {
        let full = lines.len() == most;
        let Some(last) = lines.last_mut() else { break };
        if last.is_empty() {
            last.push_str(word);
        } else if text::width(last) + 1 + text::width(word) <= width {
            last.push(' ');
            last.push_str(word);
        } else if full {
            last.push_str(" …");
            break;
        } else {
            lines.push(word.to_string());
        }
    }
    lines.iter().map(|line| plain(line, pen)).collect()
}

fn about(facts: &Facts, world: &World) -> String {
    let lead = facts.lead();
    if lead.label.kind() == ProcessKind::Agent
        && let Some(session) = lead.owner.session()
    {
        return format!(
            "An AI coding agent working in {}.",
            words::session_name(session)
        );
    }
    if let Some(about) = lead.label.about() {
        return about.into();
    }
    let project = lead.owner.session().map(words::session_name);
    let project = project.as_deref().unwrap_or("a project");
    match lead.label.kind() {
        ProcessKind::DevServer => {
            format!("Lets you see {project} in your browser while it is being built.")
        }
        ProcessKind::TestRunner => format!("Checks that {project} works as it should."),
        ProcessKind::Build => format!("Builds {project}."),
        ProcessKind::Shell => "A small command-line tool.".into(),
        ProcessKind::Editor => "An app for writing code or text.".into(),
        ProcessKind::Browser => "A web browser.".into(),
        ProcessKind::App => format!("An app on {}.", here(world)),
        ProcessKind::System => "Part of the system.".into(),
        ProcessKind::Agent | ProcessKind::Mcp | ProcessKind::Other => {
            format!("A program called {}.", names::program(lead.process))
        }
    }
}

fn started_by(facts: &Facts, world: &World) -> Option<Piece> {
    let lead = facts.lead();
    match lead.owner {
        Owner::Agent(session) if session.agent == lead.process.key => return None,
        Owner::Agent(session) => {
            let branch = session
                .repo
                .as_ref()
                .and_then(|repo| repo.branch.as_deref());
            let branch = branch
                .map(|branch| format!(", {branch}"))
                .unwrap_or_default();
            let place = format!(" in {}{branch}", words::session_name(session));
            let agent = words::agent_name(session.harness).to_string();
            return Some(Piece::Text(vec![
                (agent, Tone::Ink.bold()),
                (place, Tone::Ink.into()),
            ]));
        }
        Owner::Left(session) => {
            let agent = words::agent_name(session.harness);
            let place = format!("{agent} in {}, now ended", words::session_name(session));
            return Some(plain(&place, Tone::Flag));
        }
        Owner::User | Owner::OtherAccount | Owner::System => {}
    }
    let mut above = parent(lead.process, world)?;
    let mut label = names::describe(above);
    for _ in 0..world.snapshot.processes.rows.len() {
        if label.kind() != ProcessKind::Shell {
            break;
        }
        above = parent(above, world)?;
        label = names::describe(above);
    }
    if above.key.pid.0 == 1 {
        return Some(plain("The system", Tone::Ink.bold()));
    }
    Some(plain(label.title(), Tone::Ink.bold()))
}

fn address(port: &Port, kind: ProcessKind, width: u16, world: &World) -> Vec<Piece> {
    let (title, at) = match kind {
        ProcessKind::DevServer if port.scope != BindScope::OneInterface => {
            ("Web address", format!("http://localhost:{}", port.port))
        }
        _ => ("Port", format!(":{}", port.port)),
    };
    let mut lines = vec![plain(title, Tone::Mute), plain(&at, Tone::Sky)];
    match port.scope {
        BindScope::Loopback => {
            let reach = format!("Only {} can open it.", here(world));
            lines.extend(wrapped(&reach, width, 2, Tone::Mute));
        }
        BindScope::AllInterfaces | BindScope::OneInterface => {
            let reach = "Other devices on your network can open it.";
            lines.extend(wrapped(reach, width, 2, Tone::Flag));
        }
        BindScope::Unknown => {}
    }
    lines
}

fn command(facts: &Facts, width: u16, world: &World) -> Vec<Piece> {
    let process = facts.lead().process;
    let args = process.shown_args().filter(|args| !args.is_empty());
    let program = names::program(process);
    let mut lines = vec![plain("Command", Tone::Mute)];
    match args {
        Some(args) if world.config.view.full_cmd => {
            let line = format!("{} {args}", process.exe);
            lines.extend(wrapped(&line, width, 3, Tone::Ink));
        }
        _ if args.is_some() || !process.exe.ends_with(&program) => {
            lines.push(plain(&program, Tone::Ink));
            let why = "The rest is hidden: it can hold passwords.";
            lines.extend(wrapped(why, width, 2, Tone::Mute));
        }
        _ => lines.push(plain(&program, Tone::Ink)),
    }
    lines
}

fn consequence(facts: &Facts, world: &World) -> String {
    let lead = facts.lead();
    if runs_pitwall(&facts.items, world) {
        return "pitwall runs inside this, so stopping it closes pitwall too.".into();
    }
    let what = words::if_stopped(lead.label.kind());
    match lead.owner {
        Owner::Agent(session) if session.agent != lead.process.key => {
            let agent = words::agent_name(session.harness);
            format!("{what} {agent} itself keeps running.")
        }
        _ => what.into(),
    }
}

fn blocks(facts: &Facts, width: u16, refused: Option<&str>, world: &World) -> Vec<Block> {
    let mut blocks = Vec::new();
    let mut add = |rank, ruled, lines| blocks.push(Block { rank, ruled, lines });
    add(1, false, wrapped(&about(facts, world), width, 3, Tone::Ink));
    if let Some(by) = started_by(facts, world) {
        add(4, true, vec![plain("Started by", Tone::Mute), by]);
    }
    for port in facts.ports.iter().take(MOST_PORTS) {
        let kind = facts.lead().label.kind();
        add(3, false, address(port, kind, width, world));
    }
    let mut numbers = vec![
        Piece::Pair("Processor", world.processor(facts.cpu)),
        Piece::Pair("Memory", words::memory(facts.mem)),
    ];
    numbers.extend(facts.power.map(|w| Piece::Pair("Power", table::power(w.0))));
    numbers.extend(facts.disk.map(|d| Piece::Pair("Disk", table::disk(d))));
    add(0, true, numbers);
    let mut more = vec![Piece::Pair(
        "Started",
        table::ago(facts.started, world.now()),
    )];
    if !facts.is_app() {
        let pid = facts.lead().process.key.pid.0.to_string();
        more.push(Piece::Pair("Process ID", pid));
    }
    add(6, false, more);
    if !facts.is_app() {
        add(5, true, command(facts, width, world));
    }
    match refused {
        Some(why) => add(0, false, wrapped(why, width, 3, Tone::Mute)),
        None => {
            let note = consequence(facts, world);
            add(2, false, wrapped(&note, width, 3, Tone::Mute));
        }
    }
    blocks
}

fn trim(blocks: &mut Vec<Block>, room: u16) {
    while height(blocks) > room && blocks.len() > 1 {
        let last = blocks.iter().map(|block| block.rank).max();
        if let Some(at) = blocks.iter().rposition(|b| Some(b.rank) == last) {
            blocks.remove(at);
        }
    }
}

fn height(blocks: &[Block]) -> u16 {
    let rows: usize = blocks.iter().map(|block| block.lines.len() + 1).sum();
    u16::try_from(rows).unwrap_or(u16::MAX)
}

fn stack(ui: &mut Ui, area: Rect, blocks: Vec<Block>) {
    let mut y = 0;
    for block in blocks {
        if block.ruled {
            ui.rule(layout::row(area, y));
        }
        y += 1;
        for line in block.lines {
            let row = layout::row(area, y);
            match line {
                Piece::Text(spans) => {
                    let spans: Vec<(&str, Pen)> = spans
                        .iter()
                        .map(|(text, pen)| (text.as_str(), *pen))
                        .collect();
                    ui.spans(row, &spans);
                }
                Piece::Pair(key, value) => {
                    ui.key_values(layout::left(row, 46).0, &[(key, &value)]);
                }
            }
            y += 1;
        }
    }
}

struct Sheet<'a> {
    title: (String, String),
    blocks: Vec<Block>,
    buttons: Vec<(String, Kind, Action)>,
    button_height: u16,
    stacked: bool,
    asks: bool,
    children: Vec<&'a Process>,
    more_children: usize,
}

impl<'a> Sheet<'a> {
    fn of(
        picked: &Picked,
        facts: Option<&Facts>,
        room: Rect,
        beside: bool,
        world: &World<'a>,
    ) -> Self {
        let mut sheet = Self {
            title: (picked.name.clone(), String::new()),
            blocks: Vec::new(),
            buttons: Vec::new(),
            button_height: if room.height >= 24 { 3 } else { 1 },
            stacked: false,
            asks: false,
            children: Vec::new(),
            more_children: 0,
        };
        let Some(facts) = facts else {
            let gone = "It has ended, so there is nothing left to show.";
            sheet.blocks.push(Block {
                rank: 0,
                ruled: false,
                lines: wrapped(gone, room.width, 3, Tone::Mute),
            });
            return sheet;
        };
        let detail = facts.detail.as_deref().map(|detail| format!(" {detail}"));
        sheet.title = (facts.title.clone(), detail.unwrap_or_default());
        let refused = sheet.offer(facts, beside, world);
        let needs = |(label, ..): &(String, Kind, Action)| text::width(label) + 4;
        sheet.stacked = sheet.buttons.iter().map(needs).sum::<u16>() > room.width;
        sheet.asks = refused.is_none() && sheet.button_height == 3;
        sheet.blocks = blocks(facts, room.width, refused.as_deref(), world);
        let left = room.height.saturating_sub(1 + sheet.foot());
        trim(&mut sheet.blocks, left);
        if !facts.is_app() {
            sheet.children = children(facts.lead().process, world);
            let left = room
                .height
                .saturating_sub(sheet.height_without_children() + 3);
            let (all, fit) = (sheet.children.len(), usize::from(left.min(8)));
            if all > fit {
                sheet.children.truncate(fit.saturating_sub(1));
                sheet.more_children = all - sheet.children.len();
            }
        }
        sheet
    }

    fn offer(&mut self, facts: &Facts, beside: bool, world: &World) -> Option<String> {
        let refusals: Vec<String> = facts
            .items
            .iter()
            .filter_map(|item| refusal(item, world))
            .collect();
        let targets = facts.items.len() - refusals.len();
        if facts.is_app() && !beside {
            let label = format!("Show all {}", facts.items.len());
            let show = act(Msg::ShowInside(facts.id.clone()));
            self.buttons.push((label, Kind::Plain, show));
        }
        if let Some(session) = facts.lead().owner.session() {
            let go = Action::Session(session.agent);
            self.buttons.push(("Go to session".into(), Kind::Plain, go));
        }
        if targets == 0 {
            return refusals.into_iter().next();
        }
        let label = match targets {
            1 => "Stop it".to_string(),
            n => format!("Stop all {n}"),
        };
        let stop = act(Msg::Stop(facts.id.clone()));
        self.buttons.push((label, Kind::Danger, stop));
        None
    }

    fn button_rows(&self) -> u16 {
        let count = u16::try_from(self.buttons.len()).unwrap_or(0);
        match (count, self.stacked) {
            (0, _) => 0,
            (_, false) => self.button_height,
            (_, true) => count * self.button_height + (count - 1),
        }
    }

    fn foot(&self) -> u16 {
        let gap = u16::from(!self.buttons.is_empty());
        gap + self.button_rows() + if self.asks { 2 } else { 0 }
    }

    fn height_without_children(&self) -> u16 {
        1 + height(&self.blocks) + self.foot()
    }

    fn height(&self) -> u16 {
        let children = u16::try_from(self.children.len()).unwrap_or(0);
        let more = u16::from(self.more_children > 0);
        let titled = if children > 0 { children + more + 3 } else { 0 };
        self.height_without_children() + titled
    }

    fn draw(self, ui: &mut Ui, title: Rect, body: Rect, world: &World) {
        let (rows, foot) = (height(&self.blocks), self.foot());
        let (count, button_rows) = (
            u16::try_from(self.buttons.len()).unwrap_or(0),
            self.button_rows(),
        );
        let (name, detail) = &self.title;
        ui.spans(
            title,
            &[(name, Tone::Ink.bold()), (detail, Tone::Mute.into())],
        );
        let (text_at, rest) = layout::top(body, rows);
        stack(ui, text_at, self.blocks);
        let (foot_at, rest) = layout::top(rest, foot);
        let at = layout::top(layout::top(foot_at, 1).1, button_rows).0;
        let slots = if self.stacked {
            layout::bands(at, count, 1)
        } else {
            layout::columns(layout::left(at, 23 * count).0, count, 2)
        };
        for ((label, kind, action), slot) in self.buttons.into_iter().zip(slots) {
            ui.button(slot, &label, kind, action);
        }
        if self.asks {
            let ask = "It asks you before stopping.";
            ui.text(layout::bottom(foot_at, 1).1, ask, Tone::Mute);
        }
        if self.children.is_empty() {
            return;
        }
        ui.rule(layout::row(rest, 1));
        ui.text(layout::row(rest, 2), "What it started", Tone::Mute);
        let list = layout::top(rest, 3).1;
        let shown = u16::try_from(self.children.len()).unwrap_or(0);
        for (i, child) in (0..list.height).zip(self.children) {
            let label = names::describe(child);
            let (row, cpu) = (layout::row(list, i), world.processor(child.cpu));
            let name = (label.title(), label.detail());
            link(ui, row, name, &cpu, RowId::One(child.key));
        }
        if self.more_children > 0 {
            let more = format!("and {} more", self.more_children);
            ui.text(layout::row(list, shown), &more, Tone::Mute);
        }
    }
}

fn children<'a>(process: &Process, world: &World<'a>) -> Vec<&'a Process> {
    let key = process.key;
    let rows = world.snapshot.processes.rows.iter();
    rows.filter(|row| row.ppid == key.pid && row.key.start >= key.start && row.key != key)
        .collect()
}

pub fn panel(
    ui: &mut Ui,
    area: Rect,
    picked: &Picked,
    facts: Option<&Facts>,
    world: &World,
) -> u16 {
    let room = area.inner(Margin::new(2, 1));
    let sheet = Sheet::of(picked, facts, room, true, world);
    let area = layout::top(area, sheet.height() + 2).0;
    let inner = ui.card(area, Surface::Card);
    mint_edge(ui, area, Corner::Card);
    let (head, body) = layout::top(inner, 1);
    let (title, close) = layout::right(head, 5);
    ui.button(close, "Close", Kind::Link, act(Msg::Close));
    sheet.draw(ui, layout::right(title, 2).0, body, world);
    area.height
}

pub fn page(ui: &mut Ui, area: Rect, picked: &Picked, facts: Option<&Facts>, world: &World) {
    let area = ui.at_least(area, 14);
    let (top, rest) = layout::top(area, if area.height >= 18 { 2 } else { 1 });
    let back = layout::left(layout::row(top, 0), 19).0;
    ui.button(back, "← All processes", Kind::Plain, act(Msg::Close));
    ui.prefer(act(Msg::Close));
    let room = rest.inner(Margin::new(2, 1));
    let sheet = Sheet::of(picked, facts, room, false, world);
    let inner = ui.card(layout::top(rest, sheet.height() + 2).0, Surface::Card);
    let (title, body) = layout::top(inner, 1);
    sheet.draw(ui, title, body, world);
}

fn link(ui: &mut Ui, row: Rect, name: (&str, Option<&str>), value: &str, id: RowId) {
    let action = act(Msg::Pick(id));
    let (left, right) = layout::right(row, 8);
    let pen = if ui.touch(&action).hover {
        Tone::Sky.bold()
    } else {
        Tone::Ink.into()
    };
    let detail = name.1.map(|detail| format!(" {detail}"));
    let detail = (detail.as_deref().unwrap_or_default(), Tone::Mute.into());
    ui.spans(layout::right(left, 1).0, &[(name.0, pen), detail]);
    ui.right(right, value, Tone::Ink);
    let reach = Rect {
        x: row.x - 1,
        width: row.width + 2,
        ..row
    };
    ui.target(reach, action);
}

struct Linked {
    id: RowId,
    name: String,
    detail: Option<String>,
    value: String,
}

pub struct Summary {
    owners: Vec<(&'static str, Cores, Bytes)>,
    lists: [(&'static str, Vec<Linked>); 2],
}

impl Summary {
    pub fn of(groups: &[Entry], items: &[Item]) -> Self {
        let total = |name, wanted: fn(&Item) -> bool| {
            let mine = || {
                let mine = items.iter().filter(move |item| wanted(item));
                mine.map(|item| item.process)
            };
            let cpu = Cores(mine().map(|p| p.cpu.0).sum());
            (name, cpu, Bytes(mine().map(|p| p.mem.0).sum()))
        };
        let owners = [
            total("Your agents", |item| item.shown_by(Show::Agents)),
            total("Leftovers", |item| item.shown_by(Show::Leftovers)),
            total("Your apps", |item| matches!(item.owner, Owner::User)),
            total("The system", |item| matches!(item.owner, Owner::System)),
            total("Other accounts", |item| {
                matches!(item.owner, Owner::OtherAccount)
            }),
        ];
        let memory = rows::most(groups, By::Memory, 10)
            .into_iter()
            .map(|entry| Linked {
                id: entry.id.clone(),
                name: entry.name().into(),
                detail: entry.detail(),
                value: words::memory(entry.mem),
            })
            .collect();
        let mut on_ports: Vec<(u16, &Item)> = items
            .iter()
            .flat_map(|item| item.ports.iter().map(move |port| (port.port, item)))
            .collect();
        on_ports.sort_by_key(|(port, item)| (*port, item.process.key));
        let ports = on_ports
            .into_iter()
            .map(|(port, item)| Linked {
                id: RowId::One(item.process.key),
                name: item.label.title().to_string(),
                detail: Some(item.owner.text()),
                value: format!(":{port}"),
            })
            .collect();
        Self {
            owners: owners.into_iter().filter(|owner| owner.2.0 > 0).collect(),
            lists: [
                ("Using the most memory", memory),
                ("Ports your agents opened", ports),
            ],
        }
    }

    pub fn draw(&self, ui: &mut Ui, area: Rect, hint: bool, world: &World) {
        let owners = u16::try_from(self.owners.len()).unwrap_or(0);
        let foot = if hint { 2 } else { 0 };
        let mut height = 2 + 2 + owners + foot;
        if area.height < height {
            return;
        }
        let lists = self.lists.each_ref().map(|(title, rows)| {
            let room = area.height.saturating_sub(height + 2);
            let shown = u16::try_from(rows.len()).unwrap_or(u16::MAX).min(room);
            let shown = if room < 3 { 0 } else { shown };
            height += if shown > 0 { shown + 2 } else { 0 };
            (*title, &rows[..usize::from(shown)])
        });
        let inner = ui.card(layout::top(area, height).0, Surface::Card);
        let title = format!("Who is using {}", here(world));
        ui.text(layout::row(inner, 0), &title, Tone::Ink.bold());
        let mut at = layout::top(inner, 2).1;
        for (name, cpu, mem) in &self.owners {
            let (label, values) = layout::left(layout::row(at, 0), 15);
            ui.text(label, name, Tone::Mute);
            let (cpu_at, mem_at) = layout::right(values, 9);
            ui.right(cpu_at, &world.processor(*cpu), Tone::Ink.bold());
            ui.right(mem_at, &words::memory(*mem), Tone::Ink.bold());
            at = layout::top(at, 1).1;
        }
        for (title, rows) in lists.into_iter().filter(|(_, rows)| !rows.is_empty()) {
            ui.rule(layout::row(at, 0));
            ui.text(layout::row(at, 1), title, Tone::Mute);
            at = layout::top(at, 2).1;
            for row in rows {
                let name = (row.name.as_str(), row.detail.as_deref());
                link(ui, layout::row(at, 0), name, &row.value, row.id.clone());
                at = layout::top(at, 1).1;
            }
        }
        if hint {
            let how = "Click a row to see what it is.";
            ui.text(layout::row(at, 1), how, Tone::Mute);
        }
    }
}

use pitwall_core::snapshot::{Os, ProcScope};
use pitwall_core::units::Cores;
use ratatui::layout::Rect;
use ratatui::style::Color;

use super::rows::{self, By, Entry, Item, Show};
use super::{Msg, State, act};
use crate::tui::actions::{self, Action};
use crate::tui::screens::{World, words};
use crate::tui::ui::{Corner, Kind, Tier, Tone, Ui, Underlay, layout, text};

pub fn here(world: &World) -> &'static str {
    match world.snapshot.host.os {
        Os::Macos => "this Mac",
        _ => "this computer",
    }
}

pub struct Headline {
    pub title: Option<String>,
    pub notes: Vec<String>,
    pub tone: Tone,
}

impl Headline {
    pub fn of(state: &State, groups: &[Entry], items: &[Item], world: &World) -> Self {
        let say = |title: String, notes: &[&str]| Self {
            title: Some(title),
            notes: notes.iter().map(|note| note.to_string()).collect(),
            tone: Tone::Ink,
        };
        if world.snapshot.processes.scope != ProcScope::All {
            let title = format!("Looking at {}", here(world));
            return say(title, &["The full list arrives in a moment."]);
        }
        if !state.find.trim().is_empty() {
            return Self {
                title: None,
                ..say(String::new(), &["Clear the search to see everything."])
            };
        }
        let count = items
            .iter()
            .filter(|item| item.shown_by(state.show))
            .count();
        match (state.show, count) {
            (Show::Agents, 0) => say(
                "No agent is running anything".into(),
                &["Anything they start shows up here."],
            ),
            (Show::Agents, n) => say(
                format!("Your agents are running {}", actions::count(n)),
                &["Agents and everything they started."],
            ),
            (Show::Leftovers, 0) => say(
                "Nothing is left over".into(),
                &["Anything left running shows up here."],
            ),
            (Show::Leftovers, n) => Self {
                tone: Tone::Flag,
                ..say(
                    format!("{} left running", actions::count(n)),
                    &["The sessions they came from ended."],
                )
            },
            (Show::Ports, 0) => say(
                "No agent has a port open".into(),
                &["Their servers will show up here."],
            ),
            (Show::Ports, n) => say(
                format!("{} using a port", actions::count(n)),
                &["A port lets other programs reach it."],
            ),
            (Show::All, _) if state.sort(world).by == By::Memory => Self::memory(groups, world),
            (Show::All, _) => Self::processor(groups, world),
        }
    }

    fn processor(groups: &[Entry], world: &World) -> Self {
        let (mut title, mut notes) = ("Nothing is running".to_string(), Vec::new());
        if let Some(top) = rows::most(groups, By::Processor, 1).first() {
            title = format!("{} is using the most", top.name());
            let percent = world.processor(top.cpu);
            notes = vec![
                format!("{percent} of the processor{}.", in_cores(top.cpu)),
                "100% would be the whole computer.".into(),
            ];
        }
        Self {
            title: Some(title),
            notes,
            tone: Tone::Ink,
        }
    }

    fn memory(groups: &[Entry], world: &World) -> Self {
        let (mut title, mut notes) = ("Nothing is running".to_string(), Vec::new());
        if let Some(top) = rows::most(groups, By::Memory, 1).first() {
            title = format!("{} is using the most memory", top.name());
            let used = words::memory(top.mem);
            notes.push(match &world.snapshot.system.memory {
                Some(memory) => {
                    let total = words::memory(memory.total);
                    format!("{used} of the {total} in {}.", here(world))
                }
                None => format!("{used} right now."),
            });
        }
        Self {
            title: Some(title),
            notes,
            tone: Tone::Ink,
        }
    }
}

fn in_cores(used: Cores) -> String {
    match used.0.round() {
        cores if cores < 2.0 => String::new(),
        cores => format!(", about {cores:.0} cores"),
    }
}

pub fn controls(ui: &mut Ui, area: Rect, state: &State, items: &[Item], roomy: bool) -> u16 {
    let count = |show| words::whole(items.iter().filter(|item| item.shown_by(show)).count());
    let shows = [
        (Show::All, format!("All {}", count(Show::All))),
        (Show::Agents, format!("From agents {}", count(Show::Agents))),
        (
            Show::Leftovers,
            format!("Leftovers {}", count(Show::Leftovers)),
        ),
        (Show::Ports, format!("Using a port {}", count(Show::Ports))),
    ];
    let labels: u16 = shows.iter().map(|(_, label)| text::width(label)).sum();
    let height = if roomy { 3 } else { 1 };
    let row = layout::top(area, height).0;
    let beside = |pad: u16| 26 + 2 + labels + 4 * 2 * pad + 3;
    let Some(pad) = [2, 1].into_iter().find(|pad| beside(*pad) <= area.width) else {
        search(ui, row, state);
        let chips: Vec<(&str, Action)> = shows
            .iter()
            .map(|(show, label)| (label.as_str(), act(Msg::Show(*show))))
            .collect();
        let active = shows.iter().position(|(show, _)| *show == state.show);
        return height + 1 + ui.chips(layout::top(area, height + 1).1, &chips, active);
    };
    let field = 26 + (area.width - beside(pad)).min(14);
    search(ui, layout::left(row, field).0, state);
    let mut x = field + 2;
    for (show, label) in &shows {
        let width = text::width(label) + 2 * pad;
        let at = layout::left(layout::left(row, x).1, width).0;
        ui.button(at, label, Kind::Plain, act(Msg::Show(*show)));
        if *show == state.show {
            mint_edge(ui, at, Corner::Button);
        }
        x += width + 1;
    }
    height
}

fn search(ui: &mut Ui, area: Rect, state: &State) {
    let clear = if state.find.is_empty() { 0 } else { 7 };
    let (field, button) = layout::right(area, clear);
    ui.text_field(field, &state.find, "Find an app or project", |edit| {
        act(Msg::Find(edit))
    });
    if clear > 0 {
        let button = layout::left(button, 1).1;
        ui.button(button, "Clear", Kind::Plain, act(Msg::ClearFind));
    }
}

pub fn mint_edge(ui: &mut Ui, area: Rect, corner: Corner) {
    let pen = ui.theme.pen(Tone::Mint.bold());
    if area.height > 1 && !ui.theme.outlined() {
        if ui.tier == Tier::Standard {
            ui.put(area.x, area.y, &"▔".repeat(usize::from(area.width)), pen);
        }
    } else {
        ui.put(area.x, area.y + area.height / 2, "▎", pen);
    }
    let edge = pen.fg.unwrap_or(Color::Reset);
    let boxes = ui.under.iter_mut().rev();
    for under in boxes {
        if let Underlay::Box {
            area: at,
            border,
            corner: shape,
            ..
        } = under
            && (*at, *shape) == (area, corner)
        {
            *border = Some(edge);
            break;
        }
    }
}

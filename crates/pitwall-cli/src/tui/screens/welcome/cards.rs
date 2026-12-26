use pitwall_core::snapshot::{Harness, LiveCheckState};

use ratatui::layout::Rect;
use ratatui::style::Modifier;

use super::page::{Msg, Pressed, State};

use crate::tui::actions::{self, Action};
use crate::tui::screens::{Overlay, View, World, words};
use crate::tui::ui::text::width;
use crate::tui::ui::{Cols, Fill, Kind, Surface, Tone, Ui, layout};

const BUTTON: u16 = 40;

const KEYS: [(&str, &str); 8] = [
    ("Move", "↑ ↓ or Tab"),
    ("Open or press", "Enter"),
    ("Go back", "Esc"),
    ("Switch tab", "1 to 5"),
    ("Search", "/"),
    ("Settings", ","),
    ("This page again", "?"),
    ("Quit", "q"),
];

fn plural(n: usize, one: &str) -> String {
    match n {
        1 => format!("1 {one}"),
        n => format!("{n} {one}s"),
    }
}

pub fn draw_counts(ui: &mut Ui, slots: &[Rect], world: &World) {
    let agents = [
        ("Claude Code", Harness::ClaudeCode),
        ("Codex", Harness::Codex),
        ("OpenCode", Harness::OpenCode),
    ];
    for ((name, harness), slot) in agents.into_iter().zip(slots) {
        let inner = ui.card(*slot, Surface::Card);
        let sessions = world.snapshot.sessions.iter();
        let open = sessions.filter(|s| s.harness == harness && actions::is_live(s));
        let used = ui.text(inner, name, Tone::Ink.bold());
        let looking = world.snapshot.processes.at.is_none();
        let count = match open.count() {
            0 if looking => ("Looking…".to_string(), Tone::Mute),
            0 => ("None open".to_string(), Tone::Mute),
            n => (plural(n, "session"), Tone::Ink),
        };
        ui.right(layout::left(inner, used + 2).1, &count.0, count.1);
    }
}

fn titled(ui: &mut Ui, area: Rect, title: &str) -> Rect {
    let inner = ui.card(area, Surface::Card);
    ui.text(layout::row(inner, 0), title, Tone::Ink.bold());
    layout::top(inner, 2).1
}

pub fn draw_mouse(ui: &mut Ui, area: Rect, state: &State, world: &World) {
    let inner = titled(ui, area, "Does your mouse work here?");
    if !world.config.mouse {
        let off = "The mouse is off. Turn it on in Settings.";
        ui.paragraph(layout::top(inner, 2).0, off, Tone::Ink);
        let at = layout::left(layout::row(inner, 3), BUTTON).0;
        ui.button(at, "Settings", Kind::Plain, Action::Open(Overlay::Settings));
        return;
    }
    let button = layout::left(layout::top(inner, 3).0, BUTTON).0;
    let (click, key) = (Msg::Test(Pressed::ByMouse), Msg::Test(Pressed::ByKey));
    ui.button(button, "Click here", Kind::Plain, Action::Welcome(key));
    let click = Action::Welcome(click);
    if ui.touch(&click).hover {
        let style = ui
            .theme
            .fill(Fill::Hover)
            .add_modifier(Modifier::BOLD | Modifier::UNDERLINED);
        ui.fill(button, Fill::Hover);
        let label = layout::left(layout::row(button, 1), button.width.saturating_sub(10) / 2).1;
        ui.put(label.x, label.y, "Click here", style);
    }
    ui.hits.backdrop(ui.clip(button), click);
    let answer = layout::top(inner, 4).1;
    let (says, pen) = match state.pressed {
        Some(Pressed::ByMouse) => ("✓ Your mouse works", Tone::Mint.bold()),
        Some(Pressed::ByKey) => ("Your keys work. Try the mouse.", Tone::Ink.into()),
        None => ("It should say: your mouse works", Tone::Mute.into()),
    };
    ui.paragraph(answer, says, pen);
}

pub fn draw_reads(ui: &mut Ui, area: Rect, world: &World) {
    let mut rest = titled(ui, area, "What pitwall reads");
    let title = layout::row(ui.clip(area), 1);
    let link = layout::right(layout::right(title, 2).0, 11).1;
    let settings = Action::Open(Overlay::Settings);
    ui.button(link, "Change this", Kind::Link, settings);
    let usage = &world.snapshot.usage;
    let online = if usage.is_empty() {
        world.config.daemon.live_checks
    } else {
        let mut checks = usage.iter().map(|account| &account.live_check);
        checks.any(|check| *check != LiveCheckState::Off)
    };
    let asks = if online {
        "For fresh limits it runs Claude and Codex, which ask online."
    } else {
        "Fresh limits are off, so it shows the last saved ones."
    };
    let what = format!("Files and programs on {}.", world.place());
    for (text, tone) in [
        (what.as_str(), Tone::Ink),
        ("pitwall sends nothing anywhere.", Tone::Ink),
        (asks, Tone::Mute),
    ] {
        let used = ui.paragraph(rest, text, tone);
        rest = layout::top(rest, used).1;
    }
    let cost = "Costs are counted from the conversation files. \
                Claude Code's own total is used once it is saved.";
    if words::rows(cost, rest.width) <= rest.height {
        ui.paragraph(rest, cost, Tone::Mute);
    }
}

pub fn draw_start(ui: &mut Ui, area: Rect) {
    let inner = titled(ui, area, "That is all you need");
    if ui.size.cols < Cols::Wide {
        let title = layout::right(layout::row(ui.clip(area), 1), 2).0;
        let settings = Action::Open(Overlay::Settings);
        ui.button(layout::right(title, 8).1, "Settings", Kind::Link, settings);
    }
    let button = layout::left(layout::top(inner, 3).0, BUTTON).0;
    ui.button(button, "Start", Kind::Main, Action::Back);
    let keys = "↑ ↓ move  Enter open  Esc back  / find";
    let short = "↑ ↓ move  Enter open  Esc back";
    let fits = width(keys) <= inner.width;
    ui.text(
        layout::row(inner, 4),
        if fits { keys } else { short },
        Tone::Mute,
    );
}

pub fn draw_tabs(ui: &mut Ui, area: Rect) {
    let inner = titled(ui, area, "Where things are");
    for (index, (view, name)) in (0..).zip(View::ALL) {
        let row = layout::row(inner, index);
        let link = layout::left(row, 10).0;
        ui.button(link, name, Kind::Link, Action::Go(view));
        let text = if row.width >= 48 {
            words::shows(view)
        } else {
            match view {
                View::Machine => "This computer",
                View::Agents => "Who is waiting",
                View::Processes => "What is running",
                View::Limits => "How much is used",
                View::Activity => "What happened",
            }
        };
        ui.text(layout::left(row, 12).1, text, Tone::Mute);
    }
}

pub fn draw_keys(ui: &mut Ui, area: Rect) {
    let inner = titled(ui, area, "Keys, if you like them");
    ui.key_values(layout::left(inner, 44).0, &KEYS);
}

use pitwall_cli::clock::{Clock, rough};
use pitwall_core::names::{self, ProcessKind};
use pitwall_core::snapshot::{
    Account, Activity, ForecastOutcome, Harness, LiveCheckState, Process, ResetTime, SessionState,
    UsageWindow, WindowState,
};
use pitwall_core::units::{Bytes, UnixMillis};
use ratatui::layout::Rect;
use ratatui::style::Modifier;

use super::page::{Msg, Pressed, State};

use crate::tui::actions::{self, Action};
use crate::tui::screens::{Overlay, View, World, words};
use crate::tui::ui::text::width;
use crate::tui::ui::{Cols, Fill, Kind, Surface, Tier, Tone, Ui, Underlay, layout};

const BUTTON: u16 = 40;
const AT_PACE: &str = " at this pace";
const FRAME_ROWS: u16 = 8;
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

fn step(ui: &mut Ui, area: Rect, number: &str, titles: [&str; 2], says: &str) -> Rect {
    let inner = ui.card(area, Surface::Card);
    let line = layout::row(inner, 0);
    let title = titles[usize::from(width(titles[0]) + 2 > line.width)];
    ui.spans(
        line,
        &[
            (number, Tone::Mute.into()),
            (" ", Tone::Ink.into()),
            (title, Tone::Ink.bold()),
        ],
    );
    let (text, rest) = layout::bottom(layout::top(inner, 1).1, FRAME_ROWS);
    ui.paragraph(text, says, Tone::Mute);
    framed(ui, rest)
}

fn framed(ui: &mut Ui, area: Rect) -> Rect {
    let inner = ui.card(area, Surface::Card);
    ui.fill(area, Fill::Page);
    if ui.tier == Tier::Standard {
        ui.outline(area, ui.theme.line());
    }
    if let Some(Underlay::Box { fill, border, .. }) = ui.under.last_mut() {
        *fill = ui.theme.fill(Fill::Page).bg.unwrap_or_default();
        *border = ui.theme.line().fg;
    }
    inner
}

fn button_at(area: Rect) -> Rect {
    layout::left(layout::bottom(area, 3).1, BUTTON).0
}

fn example(ui: &mut Ui, area: Rect, says: &str) {
    ui.right(layout::row(area, 0), "An example", Tone::Sky);
    ui.paragraph(layout::top(area, 3).1, says, Tone::Mute);
}

pub fn draw_waiting(ui: &mut Ui, area: Rect, world: &World) {
    let says = "The number on the Agents tab counts them. One click opens the terminal.";
    let inner = step(
        ui,
        area,
        "1",
        ["Answer the agent that waits", "Answer who waits"],
        says,
    );
    let waiting = world.snapshot.waiting();
    let Some(session) = waiting.first() else {
        let line = layout::right(layout::row(inner, 0), 11).0;
        let branch = if line.width >= 23 {
            " checkout-fix"
        } else {
            ""
        };
        ui.spans(
            line,
            &[
                ("storefront", Tone::Ink.bold()),
                (branch, Tone::Mute.into()),
            ],
        );
        ui.text(
            layout::row(inner, 1),
            "Asking for permission",
            Tone::Flag.bold(),
        );
        example(
            ui,
            inner,
            "Nobody is waiting for you now. When an agent is, its button is here.",
        );
        return;
    };
    let branch = session
        .repo
        .as_ref()
        .and_then(|repo| repo.branch.as_deref());
    let branch = format!(" {}", branch.unwrap_or_default());
    let name = words::session_name(session);
    let line = layout::row(inner, 0);
    ui.spans(
        line,
        &[(&name, Tone::Ink.bold()), (&branch, Tone::Mute.into())],
    );
    let now = world.now();
    let (doing, tone) = words::doing(session, now);
    let line = layout::row(inner, 1);
    let used = ui.text(line, &doing, tone.bold());
    if let SessionState::Live {
        activity: Activity::Waiting { since, .. },
    } = &session.state
    {
        let rest = layout::left(line, used + 1).1;
        let full = match now.0.saturating_sub(since.0) {
            0..60_000 => "just now".into(),
            ms => words::duration(ms),
        };
        let hours = full
            .split_once(" h ")
            .map(|(hours, _)| format!("{hours} h"));
        let fits = |text: &String| width(text) <= rest.width;
        if let Some(since) = [Some(full), hours].into_iter().flatten().find(fits) {
            ui.right(rest, &since, Tone::Mute);
        }
    }
    let (label, action) = match session.terminal {
        Some(_) => ("Go to it", Action::Jump(session.agent)),
        None => ("Details", Action::Session(session.agent)),
    };
    ui.button(button_at(inner), label, Kind::Main, action);
}

fn telling<'w>(world: &'w World) -> Option<(&'w Account, &'w UsageWindow)> {
    let accounts = world.snapshot.usage.iter();
    let windows = accounts.flat_map(|account| account.windows.iter().map(move |w| (account, w)));
    let order = |window: &UsageWindow, used: f32| match outlook(window, used, world.now()) {
        Outlook::UsedUp => (0, 0),
        Outlook::RunsOut(at) => (1, at.0),
        Outlook::Lasts | Outlook::Unknown => (2, 0),
    };
    windows
        .filter_map(|(account, window)| {
            let used = window.used()?.get();
            Some((order(window, used), used, account, window))
        })
        .min_by(|a, b| a.0.cmp(&b.0).then(b.1.total_cmp(&a.1)))
        .map(|(_, _, account, window)| (account, window))
}

#[derive(Clone, Copy)]
enum Outlook {
    UsedUp,
    RunsOut(UnixMillis),
    Lasts,
    Unknown,
}

fn outlook(window: &UsageWindow, used: f32, now: UnixMillis) -> Outlook {
    let WindowState::Known { forecast, .. } = &window.state else {
        return Outlook::Unknown;
    };
    match forecast.as_ref().map(|forecast| &forecast.outcome) {
        _ if used >= 100.0 => Outlook::UsedUp,
        Some(ForecastOutcome::RunsOutAt { at }) => Outlook::RunsOut((*at).max(now)),
        Some(ForecastOutcome::LastsUntilReset) => Outlook::Lasts,
        _ => Outlook::Unknown,
    }
}

pub fn draw_limit(ui: &mut Ui, area: Rect, world: &World) {
    let says = "The tick is an even pace. A bar past the tick is being used too fast.";
    let inner = step(
        ui,
        area,
        "2",
        ["See a limit before it stops you", "See limits coming"],
        says,
    );
    let Some((account, window)) = telling(world) else {
        ui.text(layout::row(inner, 1), "Claude week, 43% used", Tone::Ink);
        ui.meter(layout::row(inner, 2), 43.0, Tone::Flag, Some(11.0));
        ui.right(layout::row(inner, 0), "An example", Tone::Sky);
        let none = "No limits have been seen yet. Yours show up here.";
        ui.paragraph(layout::top(inner, 4).1, none, Tone::Mute);
        return;
    };
    let WindowState::Known { reading, pace, .. } = &window.state else {
        return;
    };
    let used = reading.used.get();
    let line = layout::row(inner, 0);
    let share = format!("{used:.0}% used");
    ui.right(line, &share, Tone::Ink.bold());
    let line = layout::right(line, width(&share) + 2).0;
    let usage = &world.snapshot.usage;
    let name = words::limit_name(usage, &account.id, window.kind, window.length_s);
    let name = if width(&name.title()) > line.width {
        name.span
    } else {
        name.title()
    };
    ui.text(line, &name, Tone::Ink);
    let now = world.now();
    let outlook = outlook(window, used, now);
    let tone = match outlook {
        Outlook::UsedUp | Outlook::RunsOut(_) => Tone::Flag,
        Outlook::Lasts => Tone::Mint,
        Outlook::Unknown => Tone::Ink,
    };
    let pace = pace.as_ref().map(|pace| pace.elapsed.get());
    let bar = layout::row(inner, 1);
    ui.meter(bar, used, tone, pace);
    if let Some(pace) = pace {
        let at = (pace / 100.0 * f32::from(bar.width.saturating_sub(1))).round() as u16;
        let row = layout::row(inner, 2);
        let says = format!("an even pace is {pace:.0}% by now");
        let wide = width(&says) + 2;
        if at + wide <= row.width {
            ui.text(layout::left(row, at).1, &format!("↑ {says}"), Tone::Mute);
        } else if wide <= at + 1 {
            ui.right(
                layout::left(row, at + 1).0,
                &format!("{says} ↑"),
                Tone::Mute,
            );
        } else {
            ui.text(row, &says, Tone::Mute);
        }
    }
    let clock = Clock::default();
    let says = match outlook {
        Outlook::UsedUp => "Used up".into(),
        Outlook::RunsOut(at) if at <= now => "About to run out".into(),
        Outlook::RunsOut(at) => match clock.day_name(rough(at), now) {
            day if day == "today" => format!("Runs out about {}", clock.time(rough(at))),
            day => format!("Runs out {day}"),
        },
        Outlook::Lasts => "Not about to run out".into(),
        Outlook::Unknown => "Too early to say if it lasts".into(),
    };
    let tone = match outlook {
        Outlook::Lasts | Outlook::Unknown => Tone::Ink,
        _ => Tone::Flag,
    };
    let line = layout::row(inner, 4);
    let used = ui.text(line, &says, tone);
    let ahead = matches!(outlook, Outlook::RunsOut(at) if at > now);
    if ahead && used + width(AT_PACE) <= line.width {
        ui.text(layout::left(line, used).1, AT_PACE, tone);
    }
    let resets = match reading.resets_at {
        Some(ResetTime::Reported { at } | ResetTime::Inferred { at }) => at,
        _ => return,
    };
    let when = match clock.day_name(resets, now) {
        day if day == "today" => format!("at {}", clock.time(resets)),
        day => day,
    };
    ui.text(layout::row(inner, 5), &format!("Renews {when}"), Tone::Mute);
}

pub fn draw_leftovers(ui: &mut Ui, area: Rect, world: &World) {
    let says = "Agents can leave programs on. You see the list before anything is stopped.";
    let inner = step(
        ui,
        area,
        "3",
        ["Clean up what was left running", "Clean up leftovers"],
        says,
    );
    let left = world.snapshot.orphans();
    ui.text(
        layout::right(layout::row(inner, 0), 11).0,
        "Leftovers",
        Tone::Ink.bold(),
    );
    if left.is_empty() {
        ui.text(
            layout::row(inner, 1),
            "2 dev servers, using 1.1 GB",
            Tone::Mute,
        );
        example(
            ui,
            inner,
            "Nothing is left over now. When something is, its button is here.",
        );
        return;
    }
    let using = left.iter().map(|process| process.mem.0).sum();
    let what = format!(
        "{}, using {}",
        kind_words(&left),
        words::memory(Bytes(using))
    );
    ui.text(layout::row(inner, 1), &what, Tone::Mute);
    let keys = left.iter().map(|process| process.key).collect();
    ui.button(
        button_at(inner),
        "Clean up",
        Kind::Plain,
        Action::AskStop(keys),
    );
}

fn kind_words(left: &[&Process]) -> String {
    let servers = left
        .iter()
        .all(|p| names::describe(p).kind() == ProcessKind::DevServer);
    plural(left.len(), if servers { "dev server" } else { "program" })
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

use pitwall_cli::clock::Clock;
use pitwall_core::snapshot::{Activity, CostBasis, Session, SessionState, WaitReason};
use pitwall_core::units::UnixMillis;
use ratatui::layout::Rect;

use super::place::Viewer;
use super::{State, place};
use crate::tui::actions::Action;
use crate::tui::errands::{About, News};
use crate::tui::screens::{World, words};
use crate::tui::ui::{Kind, Surface, Tone, Ui, layout, text};

fn activity(session: &Session) -> Option<&Activity> {
    match &session.state {
        SessionState::Live { activity } => Some(activity),
        _ => None,
    }
}

fn started(session: &Session, world: &World) -> usize {
    let running = |key: &&_| world.snapshot.processes.get(**key).is_some();
    session.descendants.iter().filter(running).count()
}

fn quiet(session: &Session, world: &World) -> Option<String> {
    let still = world
        .now()
        .0
        .saturating_sub(session.transcript.as_ref()?.last_write.0);
    (still >= 60_000).then(|| words::duration(still))
}

fn headline(session: &Session, world: &World) -> (String, Tone, String) {
    let stuck = "It stopped and can't go on without you.";
    let (says, tone, why) = match (&session.state, activity(session)) {
        (_, Some(Activity::Waiting { reason, .. })) => match reason {
            WaitReason::Permission => (" is asking for permission".into(), Tone::Flag, stuck),
            WaitReason::TurnDone => (
                " finished its turn".into(),
                Tone::Flag,
                "It's your turn to say what comes next.",
            ),
            WaitReason::Unknown => (" is waiting for you".into(), Tone::Flag, stuck),
        },
        (_, Some(Activity::Working { .. })) => (
            " is working".into(),
            Tone::Mint,
            "It doesn't need you right now.",
        ),
        (SessionState::Ended { .. }, _) => {
            let left = match started(session, world) {
                1 => "It left 1 program on.".into(),
                count => format!("It left {count} programs on."),
            };
            return (" has ended".into(), Tone::Ink, left);
        }
        _ => match quiet(session, world) {
            Some(still) => (
                format!(" has been quiet for {still}"),
                Tone::Ink,
                "It may be waiting for you. pitwall can't tell.",
            ),
            None => (
                " is open".into(),
                Tone::Ink,
                "pitwall can't tell yet if it's working or waiting.",
            ),
        },
    };
    (says, tone, why.into())
}

pub fn draw_headline(ui: &mut Ui, area: Rect, session: &Session, world: &World) -> Rect {
    let (says, tone, why) = headline(session, world);
    let room = area.width.saturating_sub(text::width(&says));
    let name = words::session_name(session);
    let title = format!("{}{says}", text::fit(&name, room));
    let agent = words::agent_name(session.harness);
    let branch = session.repo.as_ref().and_then(|r| r.branch.as_deref());
    let who = match branch {
        Some(branch) => format!("{agent}, on the {branch} branch."),
        None => format!("{agent}, in {}.", place::folder(session)),
    };
    ui.headline(area, &title, tone, &[&who, &why])
}

struct Fact {
    label: &'static str,
    value: String,
    note: String,
    tone: Tone,
}

impl Fact {
    fn new(label: &'static str, value: String, note: impl Into<String>) -> Self {
        Self {
            label,
            value,
            note: note.into(),
            tone: Tone::Ink,
        }
    }
}

fn facts(session: &Session, world: &World, inner: u16) -> Vec<Fact> {
    let clock = Clock::default();
    let started = |at: UnixMillis| match clock.day_name(at, world.now()).as_str() {
        "today" if inner >= 120 => format!("since {}", clock.time(at)),
        _ => "for you".into(),
    };
    let since = |at: u64| match world.now().0.saturating_sub(at) {
        ..60_000 => "<1 min".into(),
        ms => words::duration(ms),
    };
    let mut facts = Vec::new();
    match (&session.state, activity(session)) {
        (_, Some(Activity::Waiting { since: at, .. })) => facts.push(Fact {
            tone: Tone::Flag,
            ..Fact::new("Waiting", since(at.0), started(*at))
        }),
        (_, Some(Activity::Working { since: at })) => {
            facts.push(Fact::new("Working", since(at.0), "so far"));
        }
        (SessionState::Ended { ended_at }, _) => {
            facts.push(Fact::new("Ended", since(ended_at.0), "ago"));
        }
        _ => facts.extend(quiet(session, world).map(|still| Fact::new("Quiet", still, "so far"))),
    }
    let (cpu, mem) = world.load(session);
    let use_note = match world.share(cpu) {
        ..1.0 => "resting",
        ..10.0 => "light use",
        ..40.0 => "busy",
        _ => "working hard",
    };
    facts.push(Fact::new("Processor", world.processor(cpu), use_note));
    let total = world.snapshot.system.memory.as_ref().map(|m| m.total);
    let of = total.map(|total| format!("of {}", words::memory(total).replace(".0 ", " ")));
    let of = of.unwrap_or_default();
    facts.push(Fact::new("Memory", words::memory(mem), of));
    if let Some(spent) = words::spent(session) {
        let (full, short) = if spent.today {
            ("Cost today", "Est. today")
        } else {
            ("Cost so far", "Est. cost")
        };
        let (label, note) = match spent.basis {
            CostBasis::Reported => {
                let from = format!("from {}", words::agent_name(session.harness));
                (full, from)
            }
            _ if inner >= BESIDE => (full, "an estimate".into()),
            _ => (short, String::new()),
        };
        facts.push(Fact::new(label, spent.amount(), note));
    }
    facts
}

const BUTTON: u16 = 3;
const BESIDE: u16 = 88;

struct Offer {
    button: Option<(String, Kind, Action)>,
    note: String,
    tone: Tone,
    told: bool,
}

fn offer(session: &Session, state: &State, world: &World) -> Offer {
    if matches!(session.state, SessionState::Ended { .. }) {
        let stop = Action::AskStop(vec![session.agent]);
        return Offer {
            button: Some(("Stop what it left".into(), Kind::Danger, stop)),
            note: "Asks you first. Your files stay.".into(),
            tone: Tone::Mute,
            told: false,
        };
    }
    let waiting = matches!(activity(session), Some(Activity::Waiting { .. }));
    let way = place::way(session, &Viewer::current(world.snapshot.host.os), waiting);
    let go = Action::Jump(session.agent);
    let jump = |news: &&News| news.about == About::Jump(session.agent);
    let told = state.told.as_ref().filter(jump);
    let (note, tone) = match told {
        Some(news) => (news.said.clone(), Tone::Ink),
        None => (way.note, Tone::Mute),
    };
    Offer {
        button: way.button.map(|label| (label, Kind::Main, go)),
        note,
        tone,
        told: told.is_some(),
    }
}

fn beside_facts(inner: u16) -> u16 {
    (inner / 4).clamp(28, 36)
}

pub fn height(session: &Session, state: &State, world: &World, width: u16) -> u16 {
    let inner = width.saturating_sub(4);
    let offer = offer(session, state, world);
    if inner >= BESIDE {
        return match offer.button {
            Some(_) => 2 + BUTTON + 1 + words::rows(&offer.note, inner),
            None => 2 + words::rows(&offer.note, beside_facts(inner)).max(5),
        };
    }
    let button = if offer.button.is_some() { BUTTON } else { 0 };
    let facts = if inner >= 50 {
        2
    } else {
        u16::try_from(facts(session, world, inner).len()).unwrap_or(0)
    };
    2 + button + words::rows(&offer.note, inner) + 1 + facts
}

fn says(ui: &mut Ui, area: Rect, offer: &Offer) -> u16 {
    if offer.told {
        let height = words::rows(&offer.note, area.width);
        ui.told(Rect { height, ..area });
    }
    ui.paragraph(area, &offer.note, offer.tone)
}

pub fn draw(ui: &mut Ui, area: Rect, session: &Session, state: &State, world: &World) {
    let waiting = matches!(activity(session), Some(Activity::Waiting { .. }));
    let surface = if waiting {
        Surface::Flagged
    } else {
        Surface::Card
    };
    let inner = ui.card(area, surface);
    let beside = inner.width >= BESIDE;
    let facts = facts(session, world, inner.width);
    let count = u16::try_from(facts.len()).unwrap_or(1).max(1);
    let mut offer = offer(session, state, world);
    let button = offer.button.take();
    let wide = if beside {
        beside_facts(inner.width)
    } else {
        44
    };
    let button_rows = if button.is_some() { BUTTON } else { 0 };
    if let Some((label, kind, action)) = button {
        let at = layout::left(layout::top(inner, BUTTON).0, wide).0;
        ui.button(at, &label, kind, action);
    }
    if beside {
        let words = if button_rows > 0 {
            layout::top(inner, 4).1
        } else {
            layout::left(inner, wide).0
        };
        says(ui, words, &offer);
        let gap = if inner.width >= 120 { 8 } else { 2 };
        let room = layout::left(layout::top(inner, 3).0, wide + gap).1;
        let widest = if inner.width >= 160 { 38 } else { 26 };
        let each = (room.width / count).min(widest);
        for (fact, i) in facts.iter().zip(0..) {
            let at = layout::left(layout::left(room, i * each).1, each).0;
            let at = layout::right(at, 1).0;
            ui.text(layout::row(at, 0), fact.label, Tone::Mute);
            ui.text(layout::row(at, 1), &fact.value, fact.tone.bold());
            ui.text(layout::row(at, 2), &fact.note, Tone::Mute);
        }
        return;
    }
    let below = layout::top(inner, button_rows).1;
    let used = says(ui, below, &offer);
    let rest = layout::top(below, used + 1).1;
    if inner.width >= 50 {
        for (fact, at) in facts.iter().zip(layout::columns(rest, count, 1)) {
            ui.text(layout::row(at, 0), fact.label, Tone::Mute);
            ui.text(layout::row(at, 1), &fact.value, fact.tone.bold());
        }
    } else {
        let lines: Vec<(&str, &str)> = facts.iter().map(|f| (f.label, &*f.value)).collect();
        ui.key_values(rest, &lines);
    }
}

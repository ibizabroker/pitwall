mod cards;
mod empty;
mod extras;
mod leftovers;
mod panel;
mod table;
pub(super) mod who;

use std::cell::Cell;

use pitwall_core::snapshot::ProcKey;
use pitwall_core::units::UnixMillis;
use ratatui::layout::Rect;

use super::{Demand, World, words};
use crate::tui::actions::Action;
use crate::tui::errands::{About, News};
use crate::tui::ui::{Cols, Tone, Touch, Ui, layout};
use leftovers::Leftovers;
use who::{Agents, Who};

const RESULT_STAYS_MS: u64 = 60_000;
const WARM_UP_MS: u64 = 600_000;

#[derive(Default)]
pub struct State {
    picked: Cell<Option<ProcKey>>,
    touched: Cell<[Option<ProcKey>; 2]>,
    jumped: Option<Jumped>,
}

struct Jumped {
    agent: ProcKey,
    said: String,
    busy: bool,
    at: UnixMillis,
}

impl Jumped {
    fn stays(&self, world: &World) -> bool {
        self.busy || world.now().0.saturating_sub(self.at.0) < RESULT_STAYS_MS
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Msg {
    Shown,
    Told(News),
    CloseResult,
    Program { program: ProcKey, agent: ProcKey },
}

pub fn demand(_state: &State) -> Demand {
    Demand::SESSIONS
}

pub fn update(state: &mut State, msg: Msg, world: &World) -> Option<Action> {
    match msg {
        Msg::Shown => {
            state.jumped.take_if(|jumped| !jumped.busy);
            state.picked.set(Agents::of(world).busiest(world));
            state.touched.take();
        }
        Msg::Told(news) => {
            state.jumped = match news.about {
                About::Jump(agent) => Some(Jumped {
                    agent,
                    busy: news.is_busy(),
                    said: news.said,
                    at: world.now(),
                }),
                About::Visit(..) => None,
            };
        }
        Msg::CloseResult => state.jumped = None,
        Msg::Program { agent, .. } => return Some(Action::Session(agent)),
    }
    None
}

fn go_to(agent: ProcKey) -> Action {
    Action::Jump(agent)
}

fn plural(n: usize, one: &str, many: &str) -> String {
    match n {
        1 => format!("1 {one}"),
        n => format!("{n} {many}"),
    }
}

fn spaced(rows: u16) -> u16 {
    if rows == 0 { 0 } else { rows + 1 }
}

pub fn draw(ui: &mut Ui, area: Rect, state: &State, world: &World) {
    let agents = Agents::of(world);
    let left = Leftovers::of(world);
    let body = headline(ui, area, &agents, world);
    let left_rows = spaced(left.rows(ui.size));
    if agents.is_empty() {
        let body = ui.at_least(body, left_rows + empty::rows(ui.size));
        let (at, rest) = layout::top(body, left_rows);
        left.draw(ui, layout::bottom(at, 1).0, world);
        empty::draw(ui, rest, world);
        return;
    }
    let cards = cards::Cards::plan(ui.size, body, &agents, state, world);
    let least = table::least(agents.running.len());
    let body = ui.at_least(body, (cards.rows() + spaced(least) + left_rows).max(1) - 1);

    let side = ui.size.cols == Cols::Large;
    let split = |area: Rect| {
        let thirds = layout::columns(area, 3, 2);
        let main = layout::left(area, thirds[1].right() - area.x).0;
        (main, thirds[2])
    };
    let (full, main, right) = if !side {
        (body, body, Rect::default())
    } else if cards.per_row() < 3 {
        let (main, right) = split(body);
        (main, main, right)
    } else {
        let below = layout::top(body, cards.band_rows()).1;
        let (main, right) = split(below);
        (body, main, right)
    };
    let (bands, rest) = layout::top(full, cards.band_rows());
    cards.draw_bands(ui, bands, &agents, world);
    let main = Rect {
        y: rest.y,
        height: rest.height,
        ..main
    };
    let main = cards.draw_rest(ui, main, &agents, world);

    let shown = shown(ui, state, &agents);
    let picked = shown.filter(|_| side).map(|who| who.session.agent);
    let room = (main.height + 1).saturating_sub(left_rows);
    let table_rows = table::rows(ui, room, agents.running.len());
    let (at, rest) = layout::top(main, spaced(table_rows));
    table::draw(
        ui,
        layout::top(at, table_rows).0,
        &agents.running,
        picked,
        world,
    );
    let (at, rest) = layout::top(rest, left_rows);
    left.draw(ui, layout::top(at, left_rows.max(1) - 1).0, world);

    if side {
        let used = shown.map_or(0, |who| panel::draw(ui, right, who, world));
        extras::lately(ui, layout::top(right, spaced(used)).1, &agents, world);
    }
    extras::programs(ui, rest, &agents, world);
}

fn shown<'w, 'a>(ui: &Ui, state: &State, agents: &'w Agents<'a>) -> Option<&'w Who<'a>> {
    let touch = |who: &Who| {
        let agent = who.session.agent;
        [Action::Session(agent), go_to(agent)].map(|action| ui.touch(&action))
    };
    let on = |wanted: fn(&Touch) -> bool| {
        let mut all = agents.all();
        let who = all.find(|who| touch(who).iter().any(wanted));
        who.map(|who| who.session.agent)
    };
    let now = [on(|touch| touch.hover), on(|touch| touch.focus)];
    let before = state.touched.replace(now);
    let moved = now
        .into_iter()
        .zip(before)
        .find(|(now, was)| now.is_some() && now != was);
    if let Some((agent, _)) = moved {
        state.picked.set(agent);
    }
    let picked = state.picked.get().and_then(|agent| agents.find(agent));
    picked
        .or_else(|| agents.running.first())
        .or_else(|| agents.waiting.first())
}

fn headline(ui: &mut Ui, area: Rect, agents: &Agents, world: &World) -> Rect {
    if agents.is_empty() {
        let notes = [
            "Start one and it shows up here by itself.",
            "There is nothing to set up or connect.",
        ];
        return ui.headline(area, "No agents are running", Tone::Ink, &notes);
    }
    let (waiting, running) = (agents.waiting.len(), agents.running.len());
    let working = agents.running.iter().filter(|who| who.works(world)).count();
    let unsure = agents
        .running
        .iter()
        .filter(|who| who.unsure(world))
        .count();
    let warming = world.snapshot.pitwall.uptime_ms < WARM_UP_MS;
    if waiting == 0 && unsure * 2 > running && warming {
        let title = format!("Checking on {}…", plural(running, "agent", "agents"));
        let note = "It takes a moment to read what they did last.";
        return ui.headline(area, &title, Tone::Ink, &[note]);
    }
    let guess = waiting == 0 && agents.running.iter().any(Who::unknown);
    let (title, tone) = match waiting {
        0 if guess => {
            let title = plural(running, "agent is running", "agents are running");
            (title, Tone::Ink)
        }
        0 => ("No agent needs you".to_string(), Tone::Ink),
        n => (plural(n, "agent needs you", "agents need you"), Tone::Flag),
    };
    let roomy = ui.size.cols >= Cols::Wide;
    let more = if waiting == 0 { "" } else { " more" };
    let verb = if running == 1 { "is" } else { "are" };
    let doubt = if roomy { "not sure yet" } else { "unsure" };
    let states = [
        (working, "working"),
        (running - working - unsure, "quiet"),
        (unsure, doubt),
    ];
    let states: Vec<String> = states
        .into_iter()
        .filter(|(n, _)| *n > 0)
        .map(|(n, what)| format!("{n} {what}"))
        .collect();
    let states = states.join(", ");
    let first = match running {
        0 => "No others are running.".to_string(),
        n if n == working => format!("{n}{more} {verb} working now."),
        n if roomy && !guess => format!("{n}{more} {verb} running: {states}."),
        _ => format!("{states}."),
    };
    let reading = agents.still_reading();
    let basis = if reading {
        "still adding up"
    } else {
        "an estimate"
    };
    let cost = agents.spent().map(|spent| {
        let (usd, when) = (words::dollars(spent.usd), spent.when());
        match (roomy, spent.at_least) {
            (true, false) => format!("Cost {when} is about {usd}, an estimate."),
            (true, true) => format!("Cost {when} is at least {usd}, {basis}."),
            (false, false) => format!("About {usd} {when}, an estimate."),
            (false, true) => format!("At least {usd} {when}, {basis}."),
        }
    });
    let cost = cost.or_else(|| reading.then(|| "The cost is still adding up.".into()));
    let notes: Vec<&str> = [Some(first.as_str()), cost.as_deref()]
        .into_iter()
        .flatten()
        .collect();
    ui.headline(area, &title, tone, &notes)
}

#[cfg(test)]
mod tests;

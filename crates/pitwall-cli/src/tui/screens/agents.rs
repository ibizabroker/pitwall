mod empty;
mod table;
pub(super) mod who;

use pitwall_core::snapshot::ProcKey;
use ratatui::layout::Rect;

use super::{Demand, World, words};
use crate::tui::actions::Action;
use crate::tui::ui::{Cols, Tone, Ui, layout};
use who::{Agents, Who};

const WARM_UP_MS: u64 = 600_000;

pub fn demand() -> Demand {
    Demand::SESSIONS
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

pub fn draw(ui: &mut Ui, area: Rect, world: &World) {
    let agents = Agents::of(world);
    let body = headline(ui, area, &agents, world);
    if agents.is_empty() {
        let body = ui.at_least(body, empty::rows(ui.size));
        empty::draw(ui, body, world);
        return;
    }
    let all: Vec<Who> = agents.waiting.into_iter().chain(agents.running).collect();
    let body = ui.at_least(body, table::least(all.len()));
    let rows = table::rows(ui, body.height + 1, all.len());
    table::draw(ui, layout::top(body, rows).0, &all, world);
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

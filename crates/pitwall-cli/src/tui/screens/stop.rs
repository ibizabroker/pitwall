use std::collections::BTreeSet;

use pitwall_core::names::ProcessKind;
use pitwall_core::snapshot::ProcKey;
use pitwall_core::units::Bytes;
use ratatui::layout::Rect;

use super::{Demand, World, words};
use crate::tui::actions::{self, Action, StopPlan, Target};
use crate::tui::ui::{Kind, List, Surface, Tone, Ui, layout};

#[derive(Default)]
pub struct State {
    pub plan: Option<StopPlan>,
    agent_too: bool,
    skip: BTreeSet<ProcKey>,
    pub busy: Option<StopPlan>,
    follows: bool,
    pub said: Option<String>,
}

impl State {
    pub fn follows(&self) -> bool {
        self.busy.is_some() && self.follows
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Msg {
    Shown,
    AgentToo,
    Toggle(ProcKey),
    Confirm,
}

pub fn demand(_state: &State) -> Demand {
    Demand::SESSIONS
}

struct Row<'p> {
    first: &'p Target,
    keys: Vec<ProcKey>,
    mem: Bytes,
}

fn rows(plan: &StopPlan) -> Vec<Row<'_>> {
    let mut rows: Vec<Row> = Vec::new();
    for target in plan.targets() {
        let same =
            |row: &&mut Row| (&row.first.name, &row.first.detail) == (&target.name, &target.detail);
        match rows.iter_mut().find(same) {
            Some(row) => {
                row.keys.push(target.key);
                row.mem = Bytes(row.mem.0 + target.mem.0);
            }
            None => rows.push(Row {
                first: target,
                keys: vec![target.key],
                mem: target.mem,
            }),
        }
    }
    rows
}

fn chosen(state: &State) -> Option<StopPlan> {
    state.plan.as_ref()?.without(&state.skip)
}

fn title(plan: &StopPlan, chosen: Option<&StopPlan>) -> String {
    format!("Stop {}?", what(plan, chosen))
}

pub fn stopping(plan: &StopPlan) -> String {
    format!("Stopping {}", what(plan, Some(plan)))
}

pub fn what(plan: &StopPlan, chosen: Option<&StopPlan>) -> String {
    let all = plan.targets().len();
    let whole = |plan: &StopPlan| match plan.subject() {
        Some(subject) => subject.full(),
        None => actions::count(all),
    };
    match chosen.map(StopPlan::targets) {
        None => whole(plan),
        Some([one]) => one.full(),
        Some(some) if some.len() == all => whole(plan),
        Some(some) => actions::count(some.len()),
    }
}

fn progress(ui: &mut Ui, title: &str, said: &str) {
    let inner = ui.dialog(WIDTH, 9);
    let (head, body) = layout::top(inner, 2);
    ui.text(head, title, Tone::Ink.bold());
    let (words_at, close_at) = layout::top(body, 3);
    ui.paragraph(words_at, said, Tone::Mute);
    ui.prefer(Action::Back);
    let close_at = layout::left(layout::row(close_at, 0), 11).0;
    ui.button(close_at, "Close", Kind::Plain, Action::Back);
}

fn stop_label(chosen: &StopPlan) -> String {
    match chosen.targets() {
        [one] => format!("Stop {}", one.short()),
        many => format!("Stop {}", actions::count(many.len())),
    }
}

const UNSAVED: &[ProcessKind] = &[ProcessKind::App, ProcessKind::Browser, ProcessKind::Editor];

fn cost(target: &Target, whole: bool) -> Option<&'static str> {
    let started = matches!(
        target.kind,
        ProcessKind::Agent | ProcessKind::Shell | ProcessKind::System | ProcessKind::Other
    );
    match (target.is_live_agent(), target.ends_an_agent(), whole) {
        (true, _, true) => Some(words::if_stopped(ProcessKind::Agent)),
        (true, _, false) => Some("Stopping it ends the session. What you unticked stays on."),
        (false, true, _) => Some("Stopping it also closes the agent running in it."),
        (false, false, false) if started => None,
        (false, false, _) if target.kind == ProcessKind::Agent => {
            Some(words::if_stopped(ProcessKind::Other))
        }
        (false, false, _) => Some(words::if_stopped(target.kind)),
    }
}

fn explanation(plan: &StopPlan, chosen: Option<&StopPlan>) -> String {
    let targets = chosen.map_or(&[][..], StopPlan::targets);
    let whole = targets.len() == plan.targets().len();
    let mut said: Vec<&str> = match plan.subject() {
        Some(subject) if whole => {
            let unsaved = targets.iter().find(|target| UNSAVED.contains(&target.kind));
            let lost = unsaved.and_then(|target| cost(target, true));
            let mut costs: Vec<&str> = cost(subject, true).into_iter().collect();
            costs.extend(lost.filter(|lost| !costs.contains(lost)));
            costs
        }
        _ => {
            let urgent =
                |target: &&Target| !(UNSAVED.contains(&target.kind) || target.ends_an_agent());
            let mut ordered: Vec<&Target> = targets.iter().collect();
            ordered.sort_by_key(urgent);
            if let Some(agent) = targets.iter().find(|target| target.is_live_agent()) {
                ordered = vec![agent];
            }
            let mut costs: Vec<&str> = Vec::new();
            for sentence in ordered.into_iter().filter_map(|target| cost(target, whole)) {
                if !costs.contains(&sentence) && costs.len() < 2 {
                    costs.push(sentence);
                }
            }
            costs
        }
    };
    said.push(if targets.len() == 1 {
        "pitwall asks it to close, and force closes it if it's still open after 3 seconds."
    } else {
        "pitwall asks each one to close, and force closes any still open after 3 seconds."
    });
    said.join(" ")
}

const WIDTH: u16 = 72;

fn wrapped(text: &str, width: u16) -> u16 {
    let (mut lines, mut used) = (0, 0);
    for word in text.split_whitespace() {
        let wide = crate::tui::ui::text::width(word);
        if lines == 0 || used + 1 + wide > width {
            (lines, used) = (lines + 1, wide);
        } else {
            used += 1 + wide;
        }
    }
    lines
}

fn stays_on(plan: &StopPlan) -> Option<String> {
    match plan.not_yours() {
        0 => None,
        1 => Some("1 more belongs to the system and will stay on.".into()),
        n => Some(format!("{n} more belong to the system and will stay on.")),
    }
}

fn row(ui: &mut Ui, at: Rect, row: &Row, ticked: bool) {
    let (at, mem_at) = layout::right(at, 9);
    ui.right(mem_at, &words::memory(row.mem), Tone::Ink);
    let toggle = Action::StopDialog(Msg::Toggle(row.first.key));
    let name_width = crate::tui::ui::text::width(&row.first.name) + 6;
    let (name_at, rest) = layout::left(at, name_width.min(at.width));
    ui.checkbox(name_at, &row.first.name, ticked, toggle);
    let which = match row.keys.as_slice() {
        [one] => format!("{}", one.pid.0),
        many => format!("{} of them", many.len()),
    };
    let quiet = match &row.first.detail {
        Some(detail) => format!("{detail}  {which}"),
        None => which,
    };
    ui.text(layout::left(rest, 1).1, &quiet, Tone::Mute);
}

pub fn draw(ui: &mut Ui, _area: Rect, state: &State, world: &World) {
    let Some(plan) = &state.plan else {
        return;
    };
    if let Some(said) = &state.said {
        return progress(
            ui,
            &actions::begin(&what(plan, chosen(state).as_ref())),
            said,
        );
    }
    if let Some(busy) = state.busy.as_ref().filter(|_| state.follows) {
        let wait = "You can close this and go on. pitwall will say how it went.";
        return progress(ui, &format!("{}…", stopping(busy)), wait);
    }
    let (rows, chosen) = (rows(plan), chosen(state));
    let screen = ui.buf.area;
    let spare = screen
        .height
        .saturating_sub(if plan.live_agent() { 13 } else { 11 });
    let wide = WIDTH.min(screen.width.saturating_sub(2)).saturating_sub(4);
    let (told, stays) = (explanation(plan, chosen.as_ref()), stays_on(plan));
    let told_high = wrapped(&told, wide);
    let stays_high = stays.as_deref().map_or(0, |stays| wrapped(stays, wide));
    let words_high = 3 + told_high + stays_high;
    let room = spare.saturating_sub(2 + words_high);
    let listed = u16::try_from(rows.len())
        .unwrap_or(u16::MAX)
        .min(8)
        .min(if room >= 2 { room } else { spare / 2 });
    let explained = spare >= listed + 2 + words_high;
    let tall = spare >= listed + 6 + words_high;
    let height = 3
        + [0, listed + 3][usize::from(listed > 0)]
        + [0, words_high][usize::from(explained)]
        + [0, 2][usize::from(plan.live_agent())]
        + [1, 3][usize::from(tall)]
        + 2;
    let inner = ui.dialog(WIDTH, height);
    let (head, mut body) = layout::top(inner, 2);
    let close_at = layout::right(head, 5).1;
    ui.quietly(|ui| ui.button(close_at, "Close", Kind::Link, Action::Back));
    ui.text(
        layout::right(head, 6).0,
        &title(plan, chosen.as_ref()),
        Tone::Ink.bold(),
    );
    if listed > 0 {
        let (list_at, rest) = layout::top(body, listed + 3);
        body = rest;
        let card = ui.card(layout::bottom(list_at, 1).0, Surface::Raised);
        let toggles = rows
            .iter()
            .map(|row| Action::StopDialog(Msg::Toggle(row.first.key)));
        let list = List {
            id: "stop",
            row_height: 1,
            rows: toggles.collect(),
            selected: None,
        };
        for (index, at) in ui.list(card, list) {
            let ticked = rows[index].keys.iter().any(|key| !state.skip.contains(key));
            row(ui, at, &rows[index], ticked);
        }
    }
    if explained {
        let (words_at, rest) = layout::top(body, words_high);
        body = rest;
        let (frees_at, explain_at) = layout::top(words_at, 2);
        let frees = chosen.as_ref().map_or(Bytes(0), StopPlan::frees);
        let freed = format!("Frees about {} of memory", words::memory(frees));
        let used = ui.text(layout::row(frees_at, 0), &freed, Tone::Mint.bold());
        if let Some(memory) = &world.snapshot.system.memory {
            let after = Bytes(memory.used.0.saturating_sub(frees.0));
            let (now, after) = (words::memory(memory.used), words::memory(after));
            let then = format!("{now} used now, about {after} after");
            let then_at = layout::left(layout::row(frees_at, 0), used + 2).1;
            if crate::tui::ui::text::width(&then) <= then_at.width {
                ui.right(then_at, &then, Tone::Mute);
            }
        }
        ui.paragraph(explain_at, &told, Tone::Mute);
        if let Some(stays) = stays {
            ui.paragraph(layout::top(explain_at, told_high).1, &stays, Tone::Mute);
        }
    }
    let agents = chosen.as_ref().map_or(0, StopPlan::live_agents);
    let agent = agents > 0;
    if plan.live_agent() {
        let (tick, rest) = layout::top(body, 2);
        body = rest;
        let label = match agents {
            0 | 1 => "Yes, stop this agent's session.".to_string(),
            n => format!("Yes, stop these {n} agent sessions."),
        };
        let toggle = Action::StopDialog(Msg::AgentToo);
        if agent {
            ui.checkbox(layout::row(tick, 0), &label, state.agent_too, toggle);
        }
    }
    let keep = Action::Back;
    ui.prefer(keep.clone());
    let buttons = layout::top(body, if tall { 3 } else { 1 }).0;
    let (stop_at, keep_at) = layout::left(buttons, buttons.width * 3 / 5);
    let stop_at = layout::right(stop_at, 1).0;
    let confirm = Action::StopDialog(Msg::Confirm);
    match &chosen {
        None => ui.button_off(stop_at, "Nothing is ticked"),
        Some(chosen) => {
            let label = stop_label(chosen);
            if state.busy.is_some() {
                ui.button_off(stop_at, "Still stopping…");
            } else if agent && !state.agent_too {
                ui.button_off(stop_at, &label);
            } else {
                ui.button(stop_at, &label, Kind::Danger, confirm);
            }
        }
    }
    let one = chosen.as_ref().unwrap_or(plan).targets().len() == 1;
    let keep_label = if one { "Keep it" } else { "Keep them" };
    ui.button(keep_at, keep_label, Kind::Plain, keep);
}

pub fn update(state: &mut State, msg: Msg, _world: &World) -> Option<Action> {
    match msg {
        Msg::Shown => {
            state.agent_too = false;
            state.skip.clear();
            state.said = None;
            let keys = |plan: &StopPlan| plan.keys();
            state.follows = state.busy.as_ref().map(keys) == state.plan.as_ref().map(keys);
        }
        Msg::AgentToo => state.agent_too = !state.agent_too,
        Msg::Toggle(key) => {
            let plan = state.plan.as_ref()?;
            let rows = rows(plan);
            let row = rows.iter().find(|row| row.keys.contains(&key))?;
            state.agent_too = false;
            if row.keys.iter().any(|key| !state.skip.contains(key)) {
                state.skip.extend(&row.keys);
            } else {
                state.skip.retain(|key| !row.keys.contains(key));
            }
        }
        Msg::Confirm if state.busy.is_some() || state.said.is_some() => {}
        Msg::Confirm => {
            let chosen = chosen(state)?;
            if chosen.live_agent() && !state.agent_too {
                return None;
            }
            state.follows = true;
            return Some(Action::Stop(chosen));
        }
    }
    None
}

#[cfg(test)]
mod tests;

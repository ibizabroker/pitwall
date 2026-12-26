mod about;
mod charts;
mod cost;
mod kit;
mod page;
mod place;
mod started;
mod top;
mod web;

use std::cell::Cell;
use std::path::PathBuf;

use pitwall_core::snapshot::ProcKey;
use ratatui::layout::Rect;

use self::started::Fold;
use super::{Demand, View, World};
use crate::tui::actions::Action;
use crate::tui::errands::News;
use crate::tui::screens::words::session_name;
use crate::tui::ui::{Kind, Tone, Ui, layout, text};

#[derive(Default)]
pub struct State {
    pub agent: Option<ProcKey>,
    name: Option<String>,
    picked: Option<ProcKey>,
    unfolded: Vec<Fold>,
    browser: Option<PathBuf>,
    told: Option<News>,
    opened: Cell<bool>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Msg {
    Shown,
    Pick(ProcKey),
    Unfold(Fold),
    Visit(u16),
    Told(News),
}

pub fn demand(_state: &State) -> Demand {
    Demand::SESSIONS
}

pub fn draw(ui: &mut Ui, area: Rect, state: &State, world: &World) {
    let Some(session) = state.agent.and_then(|agent| world.session(agent)) else {
        return draw_gone(ui, area, state);
    };
    if state.opened.take() {
        ui.memory.set_scroll(started::LIST, 0);
        ui.memory.set_scroll(web::LIST, 0);
    }
    page::draw(ui, area, session, state, world);
}

fn draw_gone(ui: &mut Ui, area: Rect, state: &State) {
    let (back, area) = layout::top(area, 2);
    page::draw_back(ui, back);
    let name = state.name.as_deref().unwrap_or("This session");
    let says = " has ended";
    let room = area.width.saturating_sub(text::width(says));
    let title = format!("{}{says}", text::fit(name, room));
    let notes = ["It closed, and pitwall sees nothing left running."];
    let area = ui.headline(area, &title, Tone::Ink, &notes);
    let button = layout::left(layout::top(area, 3).0, 28).0;
    let agents = Action::Go(View::Agents);
    ui.button(button, "See all agents", Kind::Main, agents);
}

pub fn update(state: &mut State, msg: Msg, world: &World) -> Option<Action> {
    let session = state.agent.and_then(|agent| world.session(agent));
    state.told.take_if(|news| !news.is_busy());
    match msg {
        Msg::Shown => {
            *state = State {
                agent: state.agent,
                name: session.map(session_name),
                told: state.told.take(),
                browser: web::browser(world.snapshot.host.os, |name| std::env::var(name).ok()),
                opened: Cell::new(true),
                ..State::default()
            }
        }
        Msg::Pick(key) => state.picked = Some(key),
        Msg::Unfold(fold) => match state.unfolded.iter().position(|open| *open == fold) {
            Some(at) => {
                state.unfolded.remove(at);
            }
            None => state.unfolded.push(fold),
        },
        Msg::Visit(port) => {
            let (browser, session) = (state.browser.clone()?, session?);
            let open = session.ports.iter().any(|open| open.port == port);
            return open.then_some(Action::Visit(session.agent, port, browser));
        }
        Msg::Told(news) => state.told = Some(news),
    }
    None
}

#[cfg(test)]
mod tests;

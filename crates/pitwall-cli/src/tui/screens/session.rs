mod page;
mod place;
mod top;

use pitwall_core::snapshot::ProcKey;
use ratatui::layout::Rect;

use super::{Demand, View, World};
use crate::tui::actions::Action;
use crate::tui::errands::News;
use crate::tui::screens::words::session_name;
use crate::tui::ui::{Kind, Tone, Ui, layout, text};

#[derive(Default)]
pub struct State {
    pub agent: Option<ProcKey>,
    name: Option<String>,
    told: Option<News>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Msg {
    Shown,
    Told(News),
}

pub fn demand(_state: &State) -> Demand {
    Demand::SESSIONS
}

pub fn draw(ui: &mut Ui, area: Rect, state: &State, world: &World) {
    let Some(session) = state.agent.and_then(|agent| world.session(agent)) else {
        return draw_gone(ui, area, state);
    };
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
            }
        }
        Msg::Told(news) => state.told = Some(news),
    }
    None
}

#[cfg(test)]
mod tests;

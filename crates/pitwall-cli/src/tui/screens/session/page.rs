use pitwall_core::names::ProcessKind::App;
use pitwall_core::snapshot::Session;
use ratatui::layout::Rect;

use super::started::Started;
use super::{State, about, charts, cost, kit, top, web};
use crate::tui::actions::{self, Action, StopPlan, Target};
use crate::tui::screens::{World, words};
use crate::tui::ui::{Fill, Kind, Surface, Tone, Ui, layout};

const PAGE_ROWS: u16 = 64;
const DONE: u16 = 5;
const DONE_NARROW: u16 = 9;

fn take(area: &mut Rect, rows: u16) -> Rect {
    let (head, rest) = layout::top(*area, rows);
    *area = layout::top(rest, 1).1;
    head
}

pub fn draw(ui: &mut Ui, area: Rect, session: &Session, state: &State, world: &World) {
    let page = Page {
        session,
        state,
        world,
        started: Started::new(session, state, world),
        gap: u16::from(ui.size.height >= 30),
    };
    if area.width >= 116 {
        page.draw_columns(ui, area);
    } else {
        page.draw_stacked(ui, area);
    }
}

struct Page<'a, 'w> {
    session: &'a Session,
    state: &'a State,
    world: &'a World<'w>,
    started: Started<'w>,
    gap: u16,
}

impl Page<'_, '_> {
    fn head_rows(&self, area: Rect) -> u16 {
        1 + self.gap + 4 + top::height(self.session, self.state, self.world, area.width) + 1
    }

    fn draw_head(&self, ui: &mut Ui, area: Rect) -> Rect {
        let (back, area) = layout::top(area, 1 + self.gap);
        draw_back(ui, back);
        let mut area = top::draw_headline(ui, area, self.session, self.world);
        let rows = top::height(self.session, self.state, self.world, area.width);
        let card = take(&mut area, rows);
        top::draw(ui, card, self.session, self.state, self.world);
        area
    }

    fn done_rows(&self, area: Rect) -> u16 {
        match (actions::is_live(self.session), area.width >= 76) {
            (false, _) => 0,
            (true, true) => DONE,
            (true, false) => DONE_NARROW,
        }
    }

    fn draw_stacked(&self, ui: &mut Ui, area: Rect) {
        let done = self.done_rows(area);
        let pair = area.width >= 76;
        let web = web::height(self.session).min(if pair { 12 } else { 8 });
        let half = if pair { area.width / 2 - 1 } else { area.width };
        let cost = cost::height(self.session, half);
        let side = if pair { web.max(cost) } else { web + 1 + cost };
        let others = self.head_rows(area) + side + 1 + done + 1;
        let room = PAGE_ROWS.max(area.height).saturating_sub(others);
        let list = self.started.height(room, area.width, self.world);
        let area = ui.at_least(area, others + list);
        let mut area = self.draw_head(ui, area);
        self.started.draw(ui, take(&mut area, list), self.world);
        let (web, cost) = if pair {
            let both = layout::columns(take(&mut area, side), 2, 2);
            (both[0], both[1])
        } else {
            (take(&mut area, web), take(&mut area, cost))
        };
        web::draw(ui, web, self.session, self.state, self.world);
        cost::draw(ui, cost, self.session);
        if done > 0 {
            draw_done(ui, take(&mut area, done), self.session, self.world);
        }
        if pair {
            self.draw_charts(ui, area);
        }
    }

    fn draw_columns(&self, ui: &mut Ui, area: Rect) {
        let done = self.done_rows(area);
        let web = web::height(self.session);
        let three = area.width >= 166;
        let side = if three { 46 } else { area.width * 38 / 128 };
        let cost = cost::height(self.session, side);
        let left = self.started.height(14, 0, self.world) + 1 + done;
        let right = web.min(11) + 1 + cost;
        let area = ui.at_least(area, self.head_rows(area) + left.max(right));
        let area = self.draw_head(ui, area);

        let charts = if ui.size.tall {
            charts::MIN_ROWS + 1
        } else {
            0
        };
        let room = area.height.saturating_sub(done + 1 + charts);
        let (rest, mut right) = layout::right(area, side);
        let mut left = layout::right(rest, 2).0;
        let mut third = None;
        if three {
            let (rest, column) = layout::right(left, side);
            left = layout::right(rest, 2).0;
            third = Some(right);
            right = column;
        }
        let list = self.started.height(room, left.width, self.world);
        self.started.draw(ui, take(&mut left, list), self.world);
        if done > 0 {
            draw_done(ui, take(&mut left, done), self.session, self.world);
        }
        let web = web.min(right.height.saturating_sub(cost + 1));
        let web = take(&mut right, web);
        web::draw(ui, web, self.session, self.state, self.world);
        cost::draw(ui, take(&mut right, cost), self.session);
        let column = third.as_mut().unwrap_or(&mut right);
        self.draw_extras(ui, column);
        let free = left.y.max(right.y).max(third.map_or(0, |column| column.y));
        let (_, spare) = layout::top(area, free - area.y);
        self.draw_charts(ui, spare);
    }

    fn draw_charts(&self, ui: &mut Ui, spare: Rect) {
        if spare.height >= charts::MIN_ROWS {
            let area = layout::top(spare, charts::MAX_ROWS).0;
            charts::draw(ui, area, self.session, self.world);
        }
    }

    fn draw_extras(&self, ui: &mut Ui, area: &mut Rect) {
        let about = about::height(self.session, self.world);
        if area.height < about {
            return;
        }
        about::draw(ui, take(area, about), self.session, self.world);
        let events = about::events_height(self.session, self.world);
        if events > 0 && area.height >= events {
            about::draw_events(ui, take(area, events), self.session, self.world);
        }
    }
}

pub fn draw_back(ui: &mut Ui, area: Rect) {
    let at = layout::left(layout::row(area, 0), 10).0;
    ui.button(at, "← Back", Kind::Plain, Action::Back);
}

fn draw_done(ui: &mut Ui, area: Rect, session: &Session, world: &World) {
    let inner = ui.card(area, Surface::Card);
    let agent = words::agent_name(session.harness);
    let what = match actions::plan(world.me, world.snapshot, &[session.agent]) {
        Some(plan) => stops(&plan, agent),
        None => format!("Stops {agent}."),
    };
    let (words, button) = if area.height == DONE {
        let (words, button) = layout::right(inner, 18);
        (layout::right(words, 2).0, button)
    } else {
        layout::bottom(inner, 3)
    };
    let title = layout::row(words, 0);
    ui.text(title, "Done with this session?", Tone::Ink.bold());
    ui.paragraph(layout::top(words, 1).1, &what, Tone::Mute);
    let button = layout::left(button, 18).0;
    let stop = Action::AskStop(vec![session.agent]);
    kit::quiet_danger(ui, button, "Stop session", Fill::Raised, stop);
}

fn stops(plan: &StopPlan, agent: &str) -> String {
    let programs = match plan.targets().len().saturating_sub(1) {
        0 => String::new(),
        1 => " and the 1 program it started".into(),
        count => format!(" and the {count} programs it started"),
    };
    let agents = match plan.live_agents().saturating_sub(1) {
        0 => String::new(),
        1 => ", 1 other agent included".into(),
        count => format!(", {count} other agents included"),
    };
    let unsaved = |target: &Target| words::if_stopped(target.kind) == words::if_stopped(App);
    let files = if plan.targets().iter().any(unsaved) {
        "Unsaved work may be lost."
    } else {
        "Your files stay."
    };
    format!("Stops {agent}{programs}{agents}. {files}")
}

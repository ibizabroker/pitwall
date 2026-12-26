use pitwall_cli::clock::Clock;
use pitwall_core::units::UnixMillis;
use ratatui::layout::Rect;

use super::model::Limit;
use super::{GAP, Msg};
use crate::tui::actions::Action;
use crate::tui::screens::World;
use crate::tui::screens::words::{self};
use crate::tui::ui::{List, Surface, Tone, Ui, layout, text};

const EVEN_PACE: &str = "The tick marks an even pace.";

type Says = (String, Tone);

enum Card {
    Limits,
    Extra(Vec<(String, String)>),
}

pub struct Side<'a> {
    limits: Vec<&'a Limit<'a>>,
    rest: Vec<Card>,
    clock: Clock,
    now: UnixMillis,
}

#[derive(Clone, Copy, PartialEq)]
enum Style {
    Cards,
    List(u16),
}

pub struct Plan {
    listed: bool,
    places: Vec<Rect>,
    pub rows: u16,
}

impl<'a> Side<'a> {
    pub fn new(limits: Vec<&'a Limit<'a>>, world: &World, clock: Clock) -> Self {
        let mut rest = Vec::new();
        let extra = extra(world, clock);
        if !extra.is_empty() {
            rest.push(Card::Extra(extra));
        }
        Self {
            limits,
            rest,
            clock,
            now: world.now(),
        }
    }

    pub fn len(&self) -> usize {
        self.limits.len() + self.rest.len()
    }

    fn cards(&self, listed: bool) -> Vec<&Card> {
        const LIMITS: &Card = &Card::Limits;
        let list = listed.then_some(LIMITS);
        list.into_iter().chain(&self.rest).collect()
    }

    pub fn plan(&self, width: u16, count: u16, most: u16) -> Plan {
        let cards = self.place(width, count, Style::Cards);
        if cards.rows <= most {
            return cards;
        }
        let without = self.place(width, count, Style::List(0)).rows;
        let all = u16::try_from(self.limits.len()).unwrap_or(u16::MAX);
        let all = all.saturating_mul(3).saturating_add(3);
        let room = most.saturating_sub(without).max(6);
        self.place(width, count, Style::List(all.min(room)))
    }

    fn place(&self, width: u16, count: u16, style: Style) -> Plan {
        let (listed, list_rows) = match style {
            Style::List(rows) => (true, rows),
            Style::Cards => (false, 0),
        };
        let area = Rect::new(0, 0, width, u16::MAX);
        let columns = layout::columns(area, count, 2);
        let mut ends = vec![0u16; columns.len()];
        let mut places = Vec::new();
        let limits = self.limits.iter().filter(|_| !listed);
        let rows = |width: u16| {
            let limits = limits.map(move |limit| self.limit_rows(limit, width));
            let rest = self.cards(listed);
            let rest = rest.into_iter().map(move |card| card.rows(list_rows));
            limits.chain(rest).collect::<Vec<u16>>()
        };
        for rows in rows(columns[0].width) {
            let shortest = (0..ends.len()).min_by_key(|i| ends[*i]).unwrap_or(0);
            places.push(Rect {
                y: ends[shortest],
                height: rows,
                ..columns[shortest]
            });
            ends[shortest] = ends[shortest].saturating_add(rows + GAP);
        }
        let rows = ends.into_iter().max().unwrap_or(0).saturating_sub(GAP);
        Plan {
            listed,
            places,
            rows,
        }
    }

    fn limit_rows(&self, limit: &Limit, width: u16) -> u16 {
        let lines = self.lines(limit);
        let rows: u16 = lines
            .iter()
            .map(|(says, _)| words::rows(says, width - 4))
            .sum();
        4 + rows + if limit.reading().is_some() { 2 } else { 0 }
    }

    fn lines(&self, limit: &Limit) -> Vec<Says> {
        let mut lines = vec![limit.verdict(self.clock, self.now)];
        if let Some(stale) = limit.stale(self.now) {
            lines.push((format!("{stale}."), Tone::Mute));
        } else if limit.pace(self.now).is_some() {
            lines.push((EVEN_PACE.into(), Tone::Mute));
        }
        lines
    }

    pub fn draw(&self, ui: &mut Ui, area: Rect, plan: &Plan) {
        let mut places = plan.places.iter().map(|place| {
            let moved = Rect {
                x: area.x + place.x,
                y: area.y + place.y,
                ..*place
            };
            moved.intersection(area)
        });
        for (limit, at) in self.limits.iter().filter(|_| !plan.listed).zip(&mut places) {
            self.limit(ui, at, limit);
        }
        for (card, at) in self.cards(plan.listed).into_iter().zip(places) {
            match card {
                Card::Limits => self.list(ui, at),
                Card::Extra(lines) => {
                    let inner = ui.card(at, Surface::Card);
                    ui.text(layout::row(inner, 0), "Extra spend", Tone::Ink.bold());
                    for (i, (name, spent)) in (1..).zip(lines) {
                        let line = layout::row(inner, i);
                        let width = ui.right(line, spent, Tone::Ink.bold());
                        ui.text(layout::right(line, width + 1).0, name, Tone::Mute);
                    }
                }
            }
        }
    }

    fn limit(&self, ui: &mut Ui, area: Rect, limit: &Limit) {
        let action = Action::Limits(Msg::Show(limit.key.clone()));
        let surface = if ui.touch(&action).hover {
            Surface::Raised
        } else {
            Surface::Card
        };
        let inner = ui.card(area, surface);
        let top = layout::row(inner, 0);
        let share = limit.share().unwrap_or_default();
        ui.right(top, &share, Tone::Ink.bold());
        let title = layout::right(top, text::width(&share) + 1).0;
        ui.text(title, &limit.name.title(), Tone::Ink.bold());
        let mut rest = layout::top(inner, 2).1;
        if limit.reading().is_some() {
            let (at, below) = layout::top(rest, 1);
            ui.meter(at, limit.used(), limit.tone(), limit.pace(self.now));
            rest = layout::top(below, 1).1;
        }
        for (says, tone) in self.lines(limit) {
            let rows = paragraph(ui, rest, &says, tone);
            rest = layout::top(rest, rows).1;
        }
        ui.target(area, action);
    }

    fn list(&self, ui: &mut Ui, area: Rect) {
        let inner = ui.card(area, Surface::Card);
        ui.text(layout::row(inner, 0), "Your other limits", Tone::Ink.bold());
        let show = |limit: &&Limit| Action::Limits(Msg::Show(limit.key.clone()));
        let list = List {
            id: "limits",
            row_height: 3,
            rows: self.limits.iter().map(show).collect(),
            selected: None,
        };
        for (index, row) in ui.list(layout::top(inner, 1).1, list) {
            let limit = self.limits[index];
            let top = layout::row(row, 0);
            let share = limit.share().unwrap_or_default();
            ui.right(top, &share, Tone::Ink.bold());
            let title = layout::right(top, text::width(&share) + 1).0;
            ui.text(title, &limit.name.title(), Tone::Ink.bold());
            let (mut says, tone) = limit.verdict(self.clock, self.now);
            if let Some(stale) = limit.stale(self.now) {
                says = format!("{stale}. {says}");
            }
            paragraph(ui, layout::top(row, 1).1, &says, tone);
        }
    }
}

impl Card {
    fn rows(&self, list_rows: u16) -> u16 {
        match self {
            Card::Limits => list_rows,
            Card::Extra(lines) => 3 + u16::try_from(lines.len()).unwrap_or(0),
        }
    }
}

fn paragraph(ui: &mut Ui, area: Rect, says: &str, tone: Tone) -> u16 {
    let width = words::settle(says, area.width);
    ui.paragraph(Rect { width, ..area }, says, tone)
}

fn extra(world: &World, clock: Clock) -> Vec<(String, String)> {
    let usage = &world.snapshot.usage;
    let several = usage.iter().filter(|a| a.extra.is_some()).count() > 1;
    let mut lines = Vec::new();
    for account in usage.iter() {
        let Some(extra) = &account.extra else {
            continue;
        };
        let agent = words::agent_name(account.id.harness);
        let of = extra
            .limit
            .map(|limit| format!(" of {}", words::dollars(limit)));
        let spent = format!("{}{}", words::dollars(extra.used), of.unwrap_or_default());
        let name = if several { &account.label } else { agent };
        lines.push((name.to_string(), spent));
        if let Some(at) = extra.resets_at.filter(|at| *at > world.now() && !several) {
            lines.push(("Starts again".into(), clock.day_name(at, world.now())));
        }
    }
    lines
}

pub fn nothing_yet(ui: &mut Ui, area: Rect) {
    let how =
        "Limits come from Claude Code and Codex. Use one of them once and its limits show up here.";
    let width = area.width.min(76);
    let at = Rect {
        width,
        ..layout::top(area, 3 + words::rows(how, width - 4)).0
    };
    let inner = ui.card(at, Surface::Card);
    ui.text(
        layout::row(inner, 0),
        "Where do limits come from?",
        Tone::Ink.bold(),
    );
    paragraph(ui, layout::top(inner, 1).1, how, Tone::Ink);
}

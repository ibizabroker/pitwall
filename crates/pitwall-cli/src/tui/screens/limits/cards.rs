use pitwall_cli::clock::{self, Clock};
use pitwall_core::snapshot::{Account, EventKind, LiveCheckError, LiveCheckState, Os};
use pitwall_core::units::UnixMillis;
use ratatui::layout::Rect;

use super::model::{Key, Limit};
use super::{GAP, Msg, chart};
use crate::tui::actions::Action;
use crate::tui::screens::words::{self, limit_news};
use crate::tui::screens::{Overlay, World};
use crate::tui::ui::{Kind, List, Surface, Tone, Ui, layout, text};

const EVEN_PACE: &str = "The tick marks an even pace.";
const SETTINGS: &str = "Open Settings";
const MOST_NEWS: usize = 12;
const SMALL_CHART: u16 = 13;

type Says = (String, Tone);

enum Card {
    Limits,
    Extra(Vec<(String, String)>),
    Fresh { says: Vec<Says>, settings: bool },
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
    Charts,
    List(u16),
}

pub struct Plan {
    listed: bool,
    charts: bool,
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
        let (says, settings) = freshness(world);
        rest.push(Card::Fresh { says, settings });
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

    pub fn plan(&self, width: u16, count: u16, spare: u16, most: u16) -> Plan {
        let charts = self.place(width, count, Style::Charts);
        if charts.rows <= spare {
            return charts;
        }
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
            Style::Cards | Style::Charts => (false, 0),
        };
        let charts = style == Style::Charts;
        let area = Rect::new(0, 0, width, u16::MAX);
        let columns = layout::columns(area, count, 2);
        let mut ends = vec![0u16; columns.len()];
        let mut places = Vec::new();
        let limits = self.limits.iter().filter(|_| !listed);
        let rows = |width: u16| {
            let limits = limits.map(move |limit| self.limit_rows(limit, width, charts));
            let rest = self.cards(listed);
            let rest = rest
                .into_iter()
                .map(move |card| card.rows(width, list_rows));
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
            charts,
            places,
            rows,
        }
    }

    fn limit_rows(&self, limit: &Limit, width: u16, chart: bool) -> u16 {
        let lines = self.lines(limit, chart);
        let rows: u16 = lines
            .iter()
            .map(|(says, _)| words::rows(says, width - 4))
            .sum();
        4 + rows
            + match (limit.reading(), chart) {
                (None, _) => 0,
                (Some(_), false) => 2,
                (Some(_), true) => SMALL_CHART + 1,
            }
    }

    fn lines(&self, limit: &Limit, chart: bool) -> Vec<Says> {
        let mut lines = vec![limit.verdict(self.clock, self.now)];
        if let Some(stale) = limit.stale(self.now) {
            lines.push((format!("{stale}."), Tone::Mute));
        } else if limit.pace(self.now).is_some() && !chart {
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
            self.limit(ui, at, limit, plan.charts);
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
                Card::Fresh { says, settings } => fresh(ui, at, says, *settings),
            }
        }
    }

    fn limit(&self, ui: &mut Ui, area: Rect, limit: &Limit, chart: bool) {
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
            let (at, below) = layout::top(rest, if chart { SMALL_CHART } else { 1 });
            if chart {
                chart::draw(ui, at, limit, self.clock, self.now);
            } else {
                ui.meter(at, limit.used(), limit.tone(), limit.pace(self.now));
            }
            rest = layout::top(below, 1).1;
        }
        for (says, tone) in self.lines(limit, chart) {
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
    fn rows(&self, width: u16, list_rows: u16) -> u16 {
        match self {
            Card::Limits => list_rows,
            Card::Extra(lines) => 3 + u16::try_from(lines.len()).unwrap_or(0),
            Card::Fresh { says, settings } => {
                let rows = says.iter().map(|(says, _)| words::rows(says, width - 4));
                3 + rows.sum::<u16>() + if *settings { 2 } else { 0 }
            }
        }
    }
}

fn paragraph(ui: &mut Ui, area: Rect, says: &str, tone: Tone) -> u16 {
    let width = words::settle(says, area.width);
    ui.paragraph(Rect { width, ..area }, says, tone)
}

fn fresh(ui: &mut Ui, area: Rect, says: &[Says], settings: bool) {
    let inner = ui.card(area, Surface::Card);
    ui.text(
        layout::row(inner, 0),
        "How fresh is this?",
        Tone::Ink.bold(),
    );
    let mut rest = layout::top(inner, 1).1;
    for (says, tone) in says {
        let rows = paragraph(ui, rest, says, *tone);
        rest = layout::top(rest, rows).1;
    }
    if settings {
        let link = layout::left(layout::bottom(inner, 1).1, text::width(SETTINGS)).0;
        ui.button(link, SETTINGS, Kind::Link, Action::Open(Overlay::Settings));
    }
}

fn freshness(world: &World) -> (Vec<Says>, bool) {
    let (now, usage) = (world.now(), &world.snapshot.usage);
    let limits = super::model::limits(world.snapshot);
    let newest = limits
        .iter()
        .filter_map(|l| Some(l.reading()?.observed_at.0));
    let mut says = Vec::new();
    if let Some(newest) = newest.max() {
        let age = words::duration(now.0.saturating_sub(newest));
        says.push((format!("Read {age} ago."), Tone::Ink));
    }
    if !world.config.daemon.live_checks {
        let text = "Checks are off, so this is only what the agents wrote down themselves.";
        says.push((text.into(), Tone::Mute));
        return (says, true);
    }
    let checked: Vec<&Account> = usage
        .iter()
        .filter(|a| !matches!(a.live_check, LiveCheckState::Off | LiveCheckState::Unknown))
        .collect();
    let running = |a: &&Account| matches!(a.live_check, LiveCheckState::Running { .. });
    let next = checked.iter().filter_map(|a| match a.live_check {
        LiveCheckState::Scheduled { next_at } => Some(next_at.0),
        _ => None,
    });
    if checked.iter().any(running) {
        says.push(("Checking now.".into(), Tone::Mute));
    } else if let Some(next) = next.min() {
        let text = format!(
            "Next check in {}.",
            words::duration(next.saturating_sub(now.0))
        );
        says.push((text, Tone::Mute));
    }
    for account in &checked {
        let LiveCheckState::Failed { next_at, error, .. } = &account.live_check else {
            continue;
        };
        let agent = words::agent_name(account.id.harness);
        let twins = checked
            .iter()
            .filter(|a| a.id.harness == account.id.harness);
        let agent = match twins.count() {
            0 | 1 => agent.to_string(),
            _ => format!("{agent} ({})", account.label),
        };
        let wait = words::duration(next_at.0.saturating_sub(now.0));
        let text = format!("{} Next try in {wait}.", failure(&agent, *error));
        says.push((text, Tone::Flag));
    }
    let mut agents: Vec<&str> = Vec::new();
    for account in &checked {
        let agent = words::agent_name(account.id.harness);
        if !agents.contains(&agent) {
            agents.push(agent);
        }
    }
    if !agents.is_empty() {
        let own: Vec<String> = agents.iter().map(|agent| format!("{agent}'s")).collect();
        let here = match world.snapshot.host.os {
            Os::Macos => "this Mac",
            Os::Linux | Os::Unknown => "this computer",
        };
        let text = format!("A check runs {} own command on {here}.", own.join(" and "));
        says.push((text, Tone::Mute));
    }
    (says, false)
}

fn failure(agent: &str, error: LiveCheckError) -> String {
    match error {
        LiveCheckError::CliMissing => format!("{agent}'s command was not found."),
        LiveCheckError::Timeout => format!("{agent} did not answer in time."),
        LiveCheckError::ServedFromCache => format!("{agent} had nothing newer."),
        LiveCheckError::NotLoggedIn => format!("{agent} is not signed in."),
        LiveCheckError::BadOutput | LiveCheckError::Unknown => {
            format!("{agent} gave an answer pitwall can't read.")
        }
    }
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

pub struct News {
    seq: u64,
    at: UnixMillis,
    title: String,
    says: String,
    key: Key,
}

pub fn news(limits: &[Limit], world: &World) -> Vec<News> {
    let events = world.snapshot.events.iter().rev();
    let news = events.filter_map(|event| {
        let (name, says) = limit_news(&world.snapshot.usage, &event.kind)?;
        let (EventKind::UsageThreshold {
            account, window, ..
        }
        | EventKind::UsageRenewed { account, window }) = &event.kind
        else {
            return None;
        };
        let key = (account.clone(), *window);
        limits.iter().find(|limit| limit.key == key)?;
        Some(News {
            seq: event.seq,
            at: event.at,
            title: name.title(),
            says,
            key,
        })
    });
    news.take(MOST_NEWS).collect()
}

pub fn news_rows(news: &[News], most: u16) -> u16 {
    match u16::try_from(news.len()).unwrap_or(u16::MAX) {
        0 => 0,
        lines => GAP + 4 + lines.min(most.saturating_sub(5).max(3)),
    }
}

pub fn draw_news(ui: &mut Ui, area: Rect, news: &[News], clock: Clock, now: UnixMillis) {
    let area = layout::top(area, GAP).1;
    if area.is_empty() {
        return;
    }
    let inner = ui.card(area, Surface::Card);
    let title = "What your limits did lately";
    ui.text(layout::row(inner, 0), title, Tone::Ink.bold());
    let rows = news
        .iter()
        .map(|n| Action::Limits(Msg::News(n.seq, n.key.clone())));
    let list = List {
        id: "limits-news",
        row_height: 1,
        rows: rows.collect(),
        selected: None,
    };
    let area = layout::top(inner, 2).1;
    let area = Rect {
        x: area.x - 1,
        width: area.width + 2,
        ..area
    };
    for (index, row) in ui.list(area, list) {
        let News {
            at, title, says, ..
        } = &news[index];
        let (time, rest) = layout::left(row, 14);
        ui.text(layout::right(time, 1).0, &when(clock, *at, now), Tone::Mute);
        let says = format!(" {says}");
        ui.spans(
            rest,
            &[(title, Tone::Ink.bold()), (&says, Tone::Ink.into())],
        );
    }
}

fn when(clock: Clock, at: UnixMillis, now: UnixMillis) -> String {
    let (day, time) = (clock.local(at).day, clock.stamp(at));
    if day == clock.local(now).day {
        time
    } else {
        format!("{} {time}", &clock::weekday(day)[..3])
    }
}

pub fn nothing_yet(ui: &mut Ui, area: Rect, world: &World) {
    let (mut says, settings) = freshness(world);
    let how =
        "Limits come from Claude Code and Codex. Use one of them once and its limits show up here.";
    says.insert(0, (how.into(), Tone::Ink));
    let width = area.width.min(76);
    let rows = says
        .iter()
        .map(|(says, _)| words::rows(says, width - 4))
        .sum::<u16>();
    let rows = 3 + rows + if settings { 2 } else { 0 };
    let at = Rect {
        width,
        ..layout::top(area, rows).0
    };
    let inner = ui.card(at, Surface::Card);
    ui.text(
        layout::row(inner, 0),
        "Where do limits come from?",
        Tone::Ink.bold(),
    );
    let mut rest = layout::top(inner, 1).1;
    for (says, tone) in &says {
        let rows = paragraph(ui, rest, says, *tone);
        rest = layout::top(rest, rows).1;
    }
    if settings {
        let link = layout::left(layout::bottom(inner, 1).1, text::width(SETTINGS)).0;
        ui.button(link, SETTINGS, Kind::Link, Action::Open(Overlay::Settings));
    }
}

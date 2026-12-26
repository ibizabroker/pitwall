use pitwall_core::snapshot::Session;
use ratatui::layout::Rect;

use super::GAP;
use super::model::Limit;
use crate::tui::actions::Action;
use crate::tui::screens::World;
use crate::tui::screens::agents::who::{Agents, Who};
use crate::tui::screens::words::{self, Spent};
use crate::tui::ui::{List, Slim, Surface, Tone, Ui, layout, text};

const SCOPE: &str = "Only agents that are open now are counted.";
const FEW_ROWS: u16 = 3;
const SPACE: u16 = 2;
const SHORT_BAR: u16 = 6;
const WIDE_NAME: u16 = 27;

pub struct Cost<'a> {
    title: String,
    note: Option<String>,
    total: Option<String>,
    rows: Vec<Row<'a>>,
}

struct Row<'a> {
    who: Who<'a>,
    says: String,
    share: f32,
}

impl<'a> Cost<'a> {
    pub fn of(shown: &Limit, world: &World<'a>) -> Option<Self> {
        let account = &shown.key.0;
        let usage = world.snapshot.usage.iter();
        let accounts = usage.filter(|a| a.id.harness == account.harness);
        let alone = accounts.clone().count() < 2;
        let label = accounts.clone().find(|a| !alone && a.id == *account);
        let label = label.map_or(String::new(), |known| format!(" ({})", known.label));
        let ours = |who: &Who| {
            let own = who.session.account.as_ref();
            own.map_or(alone, |own| own == account)
        };
        let all = Agents::of(world).into_all();
        let (agents, others): (Vec<Who>, Vec<Who>) = all
            .filter(|who| who.session.harness == account.harness)
            .partition(ours);
        let unsure = others.iter().any(|who| who.session.account.is_none());
        let sessions: Vec<&Session> = agents.iter().map(|who| who.session).collect();
        let costs = words::alike(&sessions);
        let told = |s: &&Session| s.reading_transcript || words::no_price(s).is_some();
        let free = costs.iter().all(|cost| cost.is_some_and(|c| c.usd.0 == 0));
        if free || costs.iter().all(Option::is_none) && !sessions.iter().any(told) {
            return None;
        }
        let (total, reading) = (
            words::total(&costs).map(|total| Spent {
                at_least: total.at_least || unsure,
                ..total
            }),
            sessions.iter().any(|s| s.reading_transcript),
        );
        let when = match costs.iter().flatten().next() {
            Some(spent) => spent.when(),
            None => "today",
        };
        let mut rows: Vec<(Who, Option<Spent>)> = agents.into_iter().zip(costs).collect();
        rows.sort_by_key(|(_, spent)| std::cmp::Reverse(spent.map(|spent| spent.usd)));
        let note = total.and_then(|total| over_half(&rows, total));
        let most = rows.first().and_then(|(_, spent)| *spent);
        let most = most.map_or(0, |spent| spent.usd.0).max(1);
        let row = |(who, spent): (Who<'a>, Option<Spent>)| Row {
            says: says(who.session, spent),
            share: spent.map_or(0.0, |spent| spent.usd.0 as f32 / most as f32),
            who,
        };
        let basis = if reading {
            "still adding up"
        } else {
            "an estimate"
        };
        Some(Self {
            title: format!("Where {}{label} went {when}", shown.name.agent),
            note,
            total: match total {
                Some(total) => Some(format!("{}, {basis}", total.amount())),
                None => reading.then(|| "Still adding up".into()),
            },
            rows: rows.into_iter().map(row).collect(),
        })
    }

    fn count(&self) -> u16 {
        u16::try_from(self.rows.len()).unwrap_or(u16::MAX)
    }

    fn beside(&self, inside: u16) -> bool {
        let total = self.total.as_deref().map_or(0, text::width);
        text::width(&self.title) + SPACE + total <= inside
    }

    fn fixed(&self, width: u16) -> u16 {
        let inside = width.saturating_sub(4);
        let head = if self.beside(inside) { 1 } else { 2 };
        GAP + 2 + head + 1 + 1 + words::rows(SCOPE, inside)
    }

    pub fn least(&self, width: u16) -> u16 {
        self.fixed(width) + self.count().min(FEW_ROWS)
    }

    pub fn rows(&self, width: u16, most: u16) -> u16 {
        let all = self.fixed(width).saturating_add(self.count());
        all.min(most).max(self.least(width))
    }

    pub fn draw(&self, ui: &mut Ui, area: Rect) {
        let inner = ui.card(layout::top(area, GAP).1, Surface::Card);
        let widest = |width: fn(&Row) -> u16| self.rows.iter().map(width).max().unwrap_or(0);
        let says = widest(|row| text::width(&row.says));
        let room = inner.width.saturating_sub(says + SPACE);
        let names = widest(|row| row.who.title_width());
        let names = names.min((room / 5 * 2).max(WIDE_NAME));
        let bars = room >= names + 2 * SPACE + SHORT_BAR;
        let names = if bars { names } else { room };
        let from = self.head(ui, inner, names + SPACE);
        let scope = words::rows(SCOPE, inner.width);
        let (list, foot) = layout::bottom(layout::top(inner, from).1, scope);
        ui.paragraph(foot, SCOPE, Tone::Mute);
        let list = Rect {
            x: list.x - 1,
            width: list.width + 2,
            height: list.height.saturating_sub(1),
            ..list
        };
        let open = |row: &Row| Action::Session(row.who.session.agent);
        let rows = List {
            id: "limits-cost",
            row_height: 1,
            rows: self.rows.iter().map(open).collect(),
            selected: None,
        };
        for (index, line) in ui.list(list, rows) {
            let row = &self.rows[index];
            let (name, rest) = layout::left(line, names);
            row.who.title(ui, name);
            let (rest, cost) = layout::right(rest, says);
            ui.right(cost, &row.says, Tone::Ink);
            let bar = layout::right(layout::left(rest, SPACE).1, SPACE).0;
            if bars {
                ui.slim(bar, Slim::OfLargest(row.share), Tone::Mint);
            }
        }
    }

    fn head(&self, ui: &mut Ui, inner: Rect, note_at: u16) -> u16 {
        let top = layout::row(inner, 0);
        let title = ui.text(top, &self.title, Tone::Ink.bold());
        let total = self.total.as_deref().unwrap_or_default();
        if !self.beside(inner.width) {
            ui.text(layout::row(inner, 1), total, Tone::Mute);
            return 3;
        }
        let sum = ui.right(top, total, Tone::Mute);
        let at = note_at.max(title + SPACE);
        let room = layout::right(layout::left(top, at).1, sum + SPACE).0;
        if let Some(note) = self.note.as_ref().filter(|n| text::width(n) <= room.width) {
            ui.text(room, note, Tone::Mute);
        }
        2
    }
}

fn over_half(rows: &[(Who, Option<Spent>)], total: Spent) -> Option<String> {
    let [(who, Some(first)), rest @ ..] = rows else {
        return None;
    };
    let sure = !total.at_least && !rest.is_empty();
    let alone = rest.iter().all(|(other, _)| other.name != who.name);
    (sure && alone && first.usd.0 * 2 > total.usd.0)
        .then(|| format!("{} is over half of it.", who.name))
}

fn says(session: &Session, spent: Option<Spent>) -> String {
    match spent {
        Some(spent) => spent.amount(),
        None if session.reading_transcript => "Still adding up".into(),
        None if words::no_price(session).is_some() => "No price".into(),
        None => "Not known".into(),
    }
}

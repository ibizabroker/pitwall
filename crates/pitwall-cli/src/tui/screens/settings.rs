mod choice;
mod groups;
mod preview;
#[cfg(test)]
mod tests;

use pitwall_core::snapshot::Threshold;
use ratatui::layout::Rect;

use self::choice::{Choice, Group, Room, draw_group, group_rows};
pub use self::groups::title;
use self::groups::{alerts, commands, emails, live_checks, mouse, refresh, stay};
use super::{Demand, World, words};
use crate::config::{Change, ThemeChoice};
use crate::tui::actions::Action;
use crate::tui::saving::Saving;
use crate::tui::ui::{Surface, Tone, Ui, headline_rows, layout, page_rows};

#[derive(Default)]
pub struct State {
    said: Option<Saving>,
    asked: Option<Action>,
}

impl State {
    pub fn asked_for(&mut self, change: &Change) {
        if !matches!(change, Change::Thresholds(_)) {
            self.asked = Some(Action::Save(change.clone()));
        }
    }

    fn mark(&self, choices: &mut [Choice]) {
        let busy = self.said == Some(Saving::Busy);
        for choice in choices {
            choice.busy = busy && self.asked.as_ref() == Some(&choice.action);
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Msg {
    Shown,
    Alert(Threshold),
    Saved(Saving),
}

pub fn demand(_state: &State) -> Demand {
    Demand::SESSIONS
}

const THEMES: [(&str, ThemeChoice); 3] = [
    ("Racing green", ThemeChoice::RacingGreen),
    ("Paper", ThemeChoice::Paper),
    ("Match my terminal", ThemeChoice::Terminal),
];
const GAP: u16 = 2;
const TITLE: &str = "Click a choice and it is saved";

struct Sizes {
    room: Room,
    gap: u16,
    look: u16,
    left: u16,
    right: u16,
    all: u16,
}

pub fn draw(ui: &mut Ui, area: Rect, state: &State, world: &World) {
    let config = world.config;
    let saved = match &config.file {
        Some(file) => format!("Saved in {}", home_short(file)),
        None => "Nowhere to save: HOME is not set.".into(),
    };
    let said = match &state.said {
        Some(Saving::Busy) => "Saving…",
        Some(Saving::Done) => "✓ Saved",
        _ => "A tick marks what you have now.",
    };
    let failed = match &state.said {
        Some(Saving::Failed(why)) => Some(shorter(why)),
        _ => None,
    };
    let mut left = [alerts(config), refresh(config), stay(config)];
    let mut right = [
        live_checks(world),
        emails(config),
        commands(config),
        mouse(world),
    ];
    for group in left.iter_mut().chain(&mut right) {
        state.mark(&mut group.choices);
    }
    let beside = area.width >= 114;
    let cols = if beside {
        (area.width - GAP) / 2
    } else {
        area.width
    };
    let failed_rows = |why: &String| 4 + words::rows(why, area.width.saturating_sub(4));
    let failed_rows = failed.as_ref().map_or(0, failed_rows);
    let head = headline_rows(area.width, TITLE, &[said, &saved]);
    let measure = |tall: bool| {
        let room = Room {
            width: cols.saturating_sub(4),
            tall,
        };
        let gap = 1 + u16::from(tall);
        let card = |groups: &[Group]| {
            let rows = groups.iter().map(|group| group_rows(group, room) + gap);
            rows.sum::<u16>().saturating_sub(gap) + 2
        };
        let (left, right) = (card(&left), card(&right));
        let settings = if beside {
            left.max(right)
        } else {
            left + 1 + right
        };
        let look = preview::rows(ui, area.width, world, tall);
        Sizes {
            room,
            gap,
            look,
            left,
            right,
            all: head + failed_rows + look + 1 + settings,
        }
    };
    let mut sizes = measure(beside && ui.size.tall);
    if sizes.all > page_rows(ui.size.cols) {
        sizes = measure(false);
    }
    let Sizes {
        room,
        gap,
        look: look_rows,
        left: left_rows,
        right: right_rows,
        all,
    } = sizes;
    let area = ui.at_least(area, all);
    let mut body = ui.headline(area, TITLE, Tone::Ink, &[said, &saved]);
    if let Some(why) = failed {
        let (slot, rest) = layout::top(body, failed_rows - 1);
        draw_failed(ui, slot, &why);
        body = layout::top(rest, 1).1;
    }
    let (look, body) = layout::top(body, look_rows);
    preview::draw(ui, look, state, world, room.tall);
    let body = layout::top(body, 1).1;
    let slots = if beside {
        layout::columns(body, 2, GAP)
    } else {
        let (first, rest) = layout::top(body, left_rows);
        vec![first, layout::top(rest, 1).1]
    };
    let rows = if beside {
        [left_rows.max(right_rows); 2]
    } else {
        [left_rows, right_rows]
    };
    for ((groups, slot), rows) in [&left[..], &right[..]].iter().zip(slots).zip(rows) {
        let mut inside = ui.card(layout::top(slot, rows).0, Surface::Card);
        for group in *groups {
            let (at, rest) = layout::top(inside, group_rows(group, room));
            draw_group(ui, at, group, room);
            inside = layout::top(rest, gap).1;
        }
    }
}

fn draw_failed(ui: &mut Ui, area: Rect, why: &str) {
    let inner = ui.card(area, Surface::Flagged);
    ui.text(
        layout::row(inner, 0),
        "That did not go through",
        Tone::Flag.bold(),
    );
    ui.paragraph(layout::top(inner, 1).1, why, Tone::Ink);
}

fn shorter(why: &str) -> String {
    let home = std::env::var("HOME").unwrap_or_default();
    if home.len() > 1 {
        why.replace(&format!("{home}/"), "~/")
    } else {
        why.into()
    }
}

fn home_short(file: &std::path::Path) -> String {
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
    let short = home.and_then(|home| Some(file.strip_prefix(home).ok()?.to_owned()));
    match short {
        Some(rest) => format!("~/{}", rest.display()),
        None => file.display().to_string(),
    }
}

pub fn update(state: &mut State, msg: Msg, world: &World) -> Option<Action> {
    match msg {
        Msg::Shown if state.said == Some(Saving::Done) => state.said = None,
        Msg::Shown => {}
        Msg::Saved(saving) => state.said = Some(saving),
        Msg::Alert(level) => {
            state.asked = Some(Action::Settings(Msg::Alert(level)));
            let now = &world.config.daemon.saved.settings.thresholds;
            let wanted = |other: &Threshold| (*other == level) != now.contains(other);
            let next = Threshold::ALL.into_iter().filter(wanted).collect();
            return Some(Action::Save(Change::Thresholds(next)));
        }
    }
    None
}

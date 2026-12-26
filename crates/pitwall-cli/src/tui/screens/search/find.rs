use std::ops::Range;

use pitwall_core::snapshot::{ProcKey, Session};

use crate::tui::actions::{self, Action};
use crate::tui::screens::{Overlay, View, World, words};
use crate::tui::ui::text;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Section {
    Waiting,
    Sessions,
    Screens,
    Others,

    Late,
}

impl Section {
    pub fn title(self) -> &'static str {
        match self {
            Self::Waiting => "Waiting for you",
            Self::Sessions => "Sessions",
            Self::Screens => "Screens",
            Self::Others => "Also open",

            Self::Late => "Just opened",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Subject {
    Session(ProcKey),
    Screen(View),
    Page(Overlay),
}

pub struct Row {
    pub title: String,
    pub rest: String,
    also: &'static str,
    pub does: String,
}

pub fn terms(query: &str) -> Vec<String> {
    let words = query.split_whitespace();
    words.map(|word| word.chars().map(fold).collect()).collect()
}

fn fold(c: char) -> char {
    match c {
        'ς' => 'σ',
        c => c.to_lowercase().next().unwrap_or(c),
    }
}

pub struct Library<'w> {
    pub world: &'w World<'w>,
    pub terms: Vec<String>,
}

impl Library<'_> {
    pub fn row(&self, subject: &Subject) -> Option<Row> {
        let row = |title: &str, also, does: &str| Row {
            title: title.into(),
            rest: String::new(),
            also,
            does: does.into(),
        };
        let session_row = |key: &ProcKey, does: &str| {
            let session = self.world.session(*key)?;
            let branch = session.repo.as_ref().and_then(|repo| repo.branch.clone());
            let agent = words::agent_name(session.harness);
            let parts = [branch.as_deref().unwrap_or_default(), agent];
            let rest: Vec<&str> = parts.into_iter().filter(|part| !part.is_empty()).collect();
            Some(Row {
                title: text::clean(&words::session_name(session)).into_owned(),
                rest: text::clean(&rest.join("  ")).into_owned(),
                also: "agent session",
                does: does.into(),
            })
        };
        Some(match subject {
            Subject::Session(key) if can_go(self.world.session(*key)?) => {
                session_row(key, "goes to its terminal")?
            }
            Subject::Session(key) => session_row(key, "opens its details")?,
            Subject::Screen(view) => {
                let also = match view {
                    View::Machine => {
                        "processor cpu memory ram graphics gpu power heat fans battery network"
                    }
                    View::Agents => "sessions waiting leftovers",
                    View::Processes => "apps programs",
                    View::Limits => "usage quota plan week",
                    View::Activity => "history events alerts",
                };
                let (_, name) = View::ALL.into_iter().find(|(v, _)| v == view)?;
                row(name, also, words::shows(*view))
            }
            Subject::Page(Overlay::Settings) => row(
                "Settings",
                "preferences options",
                "Opens the look, alerts and more",
            ),
            Subject::Page(Overlay::Search) => return None,
        })
    }

    pub fn action(&self, subject: &Subject) -> Option<Action> {
        Some(match subject {
            Subject::Session(key) if can_go(self.world.session(*key)?) => Action::Jump(*key),
            Subject::Session(key) => Action::Session(*key),
            Subject::Screen(view) => Action::Go(*view),
            Subject::Page(overlay) => Action::Open(*overlay),
        })
    }

    pub fn matches(&self) -> Vec<(Section, Subject)> {
        let mut found: Vec<(u8, Section, Subject)> = self
            .shelves()
            .into_iter()
            .filter_map(|(section, subject)| {
                Some((rank(&self.row(&subject)?, &self.terms)?, section, subject))
            })
            .collect();
        found.sort_by_key(|(rank, section, _)| (*section, *rank));
        let best = |of: Section| {
            found
                .iter()
                .find(|(_, s, _)| *s == of)
                .map(|(rank, ..)| *rank)
        };
        let mut order: Vec<_> = found.iter().map(|(_, s, _)| (best(*s), *s)).collect();
        order.sort();
        order.dedup();
        let group = |section| found.iter().filter(move |(_, s, _)| *s == section);
        order
            .into_iter()
            .flat_map(|(_, section)| group(section))
            .map(|(_, section, subject)| (*section, subject.clone()))
            .collect()
    }

    fn shelves(&self) -> Vec<(Section, Subject)> {
        let waiting: Vec<ProcKey> = self
            .world
            .snapshot
            .waiting()
            .iter()
            .map(|s| s.agent)
            .collect();
        let screens = screens().map(|subject| (Section::Screens, subject));
        let others = self.world.snapshot.sessions.iter().map(|s| s.agent);
        let others = others.filter(|key| !waiting.contains(key));
        let headings = if self.terms.is_empty() {
            (Section::Waiting, Section::Others)
        } else {
            (Section::Sessions, Section::Sessions)
        };
        let named = |section| move |key| (section, Subject::Session(key));
        let sessions = waiting.iter().copied().map(named(headings.0));
        sessions
            .chain(others.map(named(headings.1)))
            .chain(screens)
            .collect()
    }

    pub fn new_sessions(&self, seen: &[(Section, Subject)]) -> Vec<Subject> {
        let sessions = self.shelves().into_iter().map(|(_, subject)| subject);
        sessions
            .filter(|subject| matches!(subject, Subject::Session(_)))
            .filter(|subject| !seen.iter().any(|(_, s)| s == subject))
            .filter(|subject| {
                let row = self.row(subject);
                row.is_some_and(|row| rank(&row, &self.terms).is_some())
            })
            .collect()
    }
}

pub fn screens() -> impl Iterator<Item = Subject> {
    let tabs = View::ALL.into_iter().map(|(view, _)| Subject::Screen(view));
    tabs.chain([Subject::Page(Overlay::Settings)])
}

pub fn can_go(session: &Session) -> bool {
    actions::is_live(session) && session.terminal.is_some()
}

pub fn place(text: &str, term: &str) -> Option<(Range<usize>, bool)> {
    let chars: Vec<char> = text.chars().collect();
    let lower: Vec<char> = chars.iter().map(|c| fold(*c)).collect();
    let term: Vec<char> = term.chars().collect();
    let starts = |at: usize| {
        let before = at.checked_sub(1).map(|i| chars[i]);
        before
            .is_none_or(|b| !b.is_alphanumeric() || (b.is_lowercase() && chars[at].is_uppercase()))
    };
    let hits = lower.windows(term.len().max(1)).enumerate();
    let hits: Vec<usize> = hits.filter(|(_, w)| *w == term).map(|(at, _)| at).collect();
    let at = hits
        .iter()
        .copied()
        .find(|at| starts(*at))
        .or(hits.first().copied())?;
    Some((at..at + term.len(), starts(at)))
}

fn rank(row: &Row, terms: &[String]) -> Option<u8> {
    let one = |term: &String| {
        let score = |text: &str, start, inside| {
            place(text, term).map(|(_, at_start)| if at_start { start } else { inside })
        };
        let hidden = place(row.also, term)
            .filter(|(_, at_start)| *at_start)
            .map(|_| 2);
        [score(&row.title, 0, 3), score(&row.rest, 1, 4), hidden]
            .into_iter()
            .flatten()
            .min()
    };
    terms
        .iter()
        .map(one)
        .try_fold(0, |worst, rank| Some(worst.max(rank?)))
}

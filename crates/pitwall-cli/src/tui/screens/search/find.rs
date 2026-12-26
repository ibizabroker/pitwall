use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::rc::Rc;

use pitwall_core::names;
use pitwall_core::snapshot::{ProcKey, ProcScope, Session};

use crate::config::Setting;
use crate::tui::actions::{self, Action};
use crate::tui::screens::{Overlay, View, World, settings, words};
use crate::tui::ui::text;

const MOST_PROGRAMS: usize = 40;
const SETTINGS: [Setting; 9] = [
    Setting::Theme,
    Setting::Graphics,
    Setting::Thresholds,
    Setting::Interval,
    Setting::IdleExit,
    Setting::LiveChecks,
    Setting::ShowAccountEmail,
    Setting::FullCmd,
    Setting::Mouse,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Section {
    Waiting,
    Sessions,
    StopWhich,
    Screens,
    Others,
    Settings,
    Actions,
    Programs,
    Late,
}

impl Section {
    pub fn title(self) -> &'static str {
        match self {
            Self::Waiting => "Waiting for you",
            Self::Sessions => "Sessions",
            Self::StopWhich => "Which session do you want to stop?",
            Self::Screens => "Screens",
            Self::Others => "Also open",
            Self::Settings => "Settings",
            Self::Actions => "Actions",
            Self::Programs => "Apps and programs",
            Self::Late => "Just opened",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Subject {
    Session(ProcKey),
    StopSession(ProcKey),
    Screen(View),
    Page(Overlay),
    Setting(Setting),
    StopLeftovers,
    PickOneToStop,
    Everything,
    Quit,
    Program(String),
}

pub struct Row {
    pub title: String,
    pub rest: String,
    also: &'static str,
    pub does: String,
}

pub type Programs = BTreeMap<String, BTreeSet<String>>;

pub fn name_programs(world: &World) -> Programs {
    let mut programs = Programs::new();
    for process in &world.snapshot.processes.rows {
        let name =
            names::app_name(process).unwrap_or_else(|| names::describe(process).into_title());
        let exes = programs.entry(text::clean(&name).into_owned()).or_default();
        exes.insert(text::clean(&process.exe).into_owned());
    }
    programs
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
    pub programs: Rc<Programs>,
}

impl Library<'_> {
    pub fn complete(&self) -> bool {
        let processes = &self.world.snapshot.processes;
        processes.scope == ProcScope::All && processes.at.is_some()
    }

    fn leftovers(&self) -> Vec<ProcKey> {
        let orphans = self.world.snapshot.orphans();
        orphans.iter().map(|process| process.key).collect()
    }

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
            Subject::StopSession(key) => session_row(key, "shows what will stop, then asks")?,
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
            Subject::Setting(setting) => {
                let also = match setting {
                    Setting::Theme => "settings theme colours colors paper dark light racing green",
                    Setting::Graphics => "settings graphics kitty pictures",
                    Setting::Thresholds => "settings alerts warnings percent",
                    Setting::Interval => "settings speed battery interval seconds",
                    Setting::IdleExit => "settings background idle minutes",
                    Setting::LiveChecks => "settings live checks online network usage",
                    Setting::ShowAccountEmail => "settings privacy address",
                    Setting::FullCmd => "settings privacy json arguments passwords",
                    Setting::Mouse => "settings click scroll select text",
                };
                row(settings::title(*setting), also, "Opens Settings")
            }
            Subject::Page(Overlay::Welcome) => row(
                "Help",
                "welcome keys mouse start",
                "Shows how pitwall works",
            ),
            Subject::Page(Overlay::Search) => return None,
            Subject::StopLeftovers => {
                self.leftovers().first()?;
                row(
                    "Stop leftovers…",
                    "clean up end kill orphans",
                    "Shows what will stop, then asks",
                )
            }
            Subject::PickOneToStop => {
                self.live().next()?;
                row(
                    "Stop a session…",
                    "end kill agent",
                    "Lets you pick one, then asks",
                )
            }
            Subject::Everything => row(
                "Search everything again",
                "back",
                "Goes back to every result",
            ),
            Subject::Quit => row(
                "Quit pitwall",
                "close exit leave",
                "Closes it. Your agents keep running.",
            ),
            Subject::Program(name) => {
                let exes = self.programs.get(name)?;
                let mut row = row(name, "", "Shows it in Processes");
                row.rest = self.executables(name, exes).join(", ");
                row
            }
        })
    }

    fn executables<'e>(&self, name: &str, exes: &'e BTreeSet<String>) -> Vec<&'e str> {
        let mut named: Vec<&str> = Vec::new();
        for term in self.terms.iter().filter(|term| place(name, term).is_none()) {
            let starts = |exe: &&String| place(exe, term).is_some_and(|(_, start)| start);
            let shortest = exes.iter().filter(starts).min_by_key(|exe| exe.len());
            if let Some(exe) = shortest.filter(|exe| !named.contains(&exe.as_str())) {
                named.push(exe);
            }
        }
        named
    }

    pub fn action(&self, subject: &Subject) -> Option<Action> {
        Some(match subject {
            Subject::Session(key) if can_go(self.world.session(*key)?) => Action::Jump(*key),
            Subject::Session(key) => Action::Session(*key),
            Subject::StopSession(key) => Action::AskStop(vec![*key]),
            Subject::Screen(view) => Action::Go(*view),
            Subject::Page(overlay) => Action::Open(*overlay),
            Subject::Setting(_) => Action::Open(Overlay::Settings),
            Subject::StopLeftovers => Action::AskStop(self.leftovers()),
            Subject::Quit => Action::Quit,
            Subject::Program(name) => Action::ShowApp(name.clone()),
            Subject::PickOneToStop | Subject::Everything => return None,
        })
    }

    fn live(&self) -> impl Iterator<Item = &Session> {
        let sessions = self.world.snapshot.sessions.iter();
        sessions.filter(|session| actions::is_live(session))
    }

    pub fn matches(&self, stopping: bool) -> Vec<(Section, Subject)> {
        let mut found: Vec<(u8, Section, Subject)> = self
            .shelves(stopping)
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
        let back =
            (stopping && !found.is_empty()).then_some((Section::StopWhich, Subject::Everything));
        order
            .into_iter()
            .flat_map(|(_, section)| group(section))
            .map(|(_, section, subject)| (*section, subject.clone()))
            .chain(back)
            .collect()
    }

    fn shelves(&self, stopping: bool) -> Vec<(Section, Subject)> {
        if stopping {
            let live = self.live().map(|s| Subject::StopSession(s.agent));
            return live.map(|subject| (Section::StopWhich, subject)).collect();
        }
        let waiting: Vec<ProcKey> = self
            .world
            .snapshot
            .waiting()
            .iter()
            .map(|s| s.agent)
            .collect();
        let screens = screens().map(|subject| (Section::Screens, subject));
        let settings = SETTINGS.iter().filter(|_| !self.terms.is_empty());
        let settings = settings.map(|setting| (Section::Settings, Subject::Setting(*setting)));
        let actions = [
            Subject::StopLeftovers,
            Subject::PickOneToStop,
            Subject::Quit,
        ];
        let actions = actions.map(|subject| (Section::Actions, subject));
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
            .chain(settings)
            .chain(actions)
            .collect()
    }

    pub fn new_sessions(&self, seen: &[(Section, Subject)], stopping: bool) -> Vec<Subject> {
        let sessions = self
            .shelves(stopping)
            .into_iter()
            .map(|(_, subject)| subject);
        sessions
            .filter(|s| matches!(s, Subject::Session(_) | Subject::StopSession(_)))
            .filter(|subject| !seen.iter().any(|(_, s)| s == subject))
            .filter(|subject| {
                let row = self.row(subject);
                row.is_some_and(|row| rank(&row, &self.terms).is_some())
            })
            .collect()
    }

    pub fn new_programs(&self, seen: &[(Section, Subject)]) -> (Vec<Subject>, usize) {
        let mut found: Vec<(u8, Subject)> = self
            .programs
            .keys()
            .map(|name| Subject::Program(name.clone()))
            .filter_map(|subject| Some((rank(&self.row(&subject)?, &self.terms)?, subject)))
            .collect();
        let total = found.len();
        found.sort_by_key(|(rank, _)| *rank);
        let is_seen = |subject: &Subject| seen.iter().any(|(_, s)| s == subject);
        let open = |subject: &Subject| matches!(subject, Subject::Program(name) if self.programs.contains_key(name));
        let listed = seen.iter().filter(|(_, subject)| open(subject)).count();
        let new = found.into_iter().map(|(_, subject)| subject);
        let new = new.filter(|subject| !is_seen(subject));
        (
            new.take(MOST_PROGRAMS.saturating_sub(listed)).collect(),
            total,
        )
    }
}

pub fn screens() -> impl Iterator<Item = Subject> {
    let tabs = View::ALL.into_iter().map(|(view, _)| Subject::Screen(view));
    tabs.chain([Overlay::Settings, Overlay::Welcome].map(Subject::Page))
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

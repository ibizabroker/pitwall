mod apps;
mod linux;
mod macos;
mod tools;

use std::ops::Range;
use std::sync::LazyLock;

use super::{Label, Own, ProcessKind, Text};

pub(super) use ProcessKind::{
    App, Browser, Build, DevServer, Editor, Mcp, Shell, System, TestRunner,
};

pub(super) type Row = (
    &'static str,
    &'static str,
    ProcessKind,
    &'static str,
    &'static str,
    &'static str,
);

const TABLES: [&[Row]; 4] = [tools::ROWS, apps::ROWS, macos::ROWS, linux::ROWS];
const TOOLS: Range<usize> = 0..tools::ROWS.len();
const APPS: Range<usize> = TOOLS.end..TOOLS.end + apps::ROWS.len();
const PROGRAMS: Range<usize> = TOOLS.end..usize::MAX;

struct Index {
    names: Vec<(&'static str, usize)>,
    patterns: Vec<(&'static str, usize)>,
}

static INDEX: LazyLock<Index> = LazyLock::new(|| {
    let rows = TABLES.iter().flat_map(|rows| rows.iter()).enumerate();
    let all = rows.flat_map(|(at, row)| row.0.split(',').map(move |name| (name, at)));
    let (patterns, mut names): (Vec<_>, Vec<_>) = all.partition(|(name, _)| name.contains('*'));
    names.sort_unstable();
    names.shrink_to_fit();
    Index { names, patterns }
});

const VERB_SPAN: usize = 8;

pub(super) fn tool(word: &str, rest: &[&str]) -> Option<Label<'static>> {
    let verb = verb(&TOOLS, word, rest);
    exact(&TOOLS, word, verb).map(|(row, name)| label(row, name.into(), verb))
}

pub(super) fn tool_name(word: &str) -> Option<&'static str> {
    exact(&TOOLS, word, None).map(|(_, name)| name)
}

pub(super) fn listed_name(word: &str) -> Option<&'static str> {
    listing(&TOOLS, word).next().map(|(_, known)| known)
}

pub(super) fn app(name: Own<'_>) -> Option<Label<'_>> {
    find(&APPS, name, &[]).filter(|label| matches!(label.kind, App | Browser | Editor))
}

pub(super) fn any<'n>(name: Own<'n>, rest: &[&str]) -> Option<Label<'n>> {
    find(&TOOLS, name, rest).or_else(|| find(&PROGRAMS, name, rest))
}

fn find<'n>(within: &Range<usize>, name: Own<'n>, rest: &[&str]) -> Option<Label<'n>> {
    let verb = verb(within, name.as_str(), rest);
    let row = exact(within, name.as_str(), verb).map(|(row, _)| row);
    let row = row.or_else(|| {
        let patterns = INDEX.patterns.iter().filter(|(_, at)| within.contains(at));
        let fit = patterns.filter(|(pattern, _)| matches(pattern, name.as_str()));
        fit.map(|(_, at)| self::row(*at))
            .find(|row| runs(row, verb))
    })?;
    Some(label(row, Text::Own(name), verb))
}

fn row(at: usize) -> &'static Row {
    let mut rest = at;
    for rows in TABLES {
        match rows.get(rest) {
            Some(row) => return row,
            None => rest -= rows.len(),
        }
    }
    unreachable!("row {at} is not in the tables")
}

fn listing<'a>(
    within: &'a Range<usize>,
    name: &'a str,
) -> impl Iterator<Item = (&'static Row, &'static str)> + 'a {
    let names = &INDEX.names;
    let first = names.partition_point(|entry| *entry < (name, within.start));
    let known = names[first..].iter();
    let known = known.take_while(move |(known, at)| *known == name && within.contains(at));
    known.map(|(known, at)| (row(*at), *known))
}

fn verb(within: &Range<usize>, name: &str, rest: &[&str]) -> Option<&'static str> {
    let mut before_end = rest.iter().take(VERB_SPAN).take_while(|&&arg| arg != "--");
    before_end.find_map(|&arg| {
        let mut verbs = listing(within, name).flat_map(|(row, _)| row.1.split(' '));
        verbs.find(|&verb| verb == arg)
    })
}

fn exact(
    within: &Range<usize>,
    name: &str,
    verb: Option<&str>,
) -> Option<(&'static Row, &'static str)> {
    listing(within, name).find(|(row, _)| runs(row, verb))
}

fn runs(row: &Row, verb: Option<&str>) -> bool {
    row.1.is_empty() || verb.is_some_and(|verb| row.1.split(' ').any(|v| v == verb))
}

fn matches(pattern: &str, name: &str) -> bool {
    match (pattern.strip_prefix('*'), pattern.strip_suffix('*')) {
        (None, None) => false,
        (Some(end), None) => name.ends_with(end),
        (None, Some(start)) => name.starts_with(start),
        (Some(_), Some(_)) => name.contains(pattern.trim_matches('*')),
    }
}

fn label<'n>(row: &Row, name: Text<'n>, verb: Option<&'static str>) -> Label<'n> {
    let (_, _, kind, title, detail, about) = *row;
    let detail = match detail {
        "" => None,
        "{name}" => (name.show() != title).then_some(name),
        text => Some(match text.split_once("{verb}") {
            Some((before, after)) => Text::Fixed([before, verb.unwrap_or_default(), after]),
            None => text.into(),
        }),
    };
    let title = match title {
        "{name}" => name,
        title => title.into(),
    };
    Label {
        title,
        detail,
        about: (!about.is_empty()).then_some(about),
        kind,
    }
}

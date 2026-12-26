mod app;
mod label;
mod table;

use crate::snapshot::Process;

pub use app::app_name;
pub use label::ProcessLabel;
use label::{Label, Own, Program, Text};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ProcessKind {
    Agent,
    DevServer,
    TestRunner,
    Build,
    Mcp,
    Shell,
    Editor,
    Browser,
    App,
    System,
    Other,
}

const NAME_CAP: usize = 48;
const UNNAMED: &str = "Unnamed process";

pub fn describe(process: &Process) -> ProcessLabel {
    let args = process.args.as_deref().unwrap_or_default();
    let words: Vec<&str> = args.split_whitespace().collect();
    let program = Program::of(process);
    let name = program.own();
    app::helper(name, &words)
        .or_else(|| table::any(name, &words))
        .unwrap_or_else(|| fallback(name))
        .show()
}

pub fn program(process: &Process) -> String {
    let name = program_name(&process.exe);
    before_arguments(&name).unwrap_or(UNNAMED).to_string()
}

fn program_name(exe: &str) -> String {
    let visible: String = exe
        .chars()
        .map(|c| if c.is_whitespace() { ' ' } else { c })
        .filter(|&c| !c.is_control() && !is_format_control(c))
        .collect();
    let visible = visible.trim();
    let base = match visible.strip_prefix('/') {
        Some(path) => path.rsplit('/').next().unwrap_or_default(),
        None => visible,
    };
    let base = base.strip_suffix(".exe").unwrap_or(base);
    cap(base.strip_prefix('-').unwrap_or(base).trim())
}

fn is_format_control(c: char) -> bool {
    matches!(c, '\u{ad}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}'
        | '\u{2060}'..='\u{2069}' | '\u{feff}')
}

fn cap(text: &str) -> String {
    match text.char_indices().nth(NAME_CAP) {
        Some(_) => text.chars().take(NAME_CAP - 1).chain(['…']).collect(),
        None => text.to_string(),
    }
}

fn fallback(name: Own<'_>) -> Label<'_> {
    let title = name.part(|name| Some(without_platform(before_arguments(name)?)));
    let title = title.map_or(Text::from(UNNAMED), Text::Own);
    Label::new(ProcessKind::Other, title)
}

fn before_arguments(name: &str) -> Option<&str> {
    let head = name.split(": ").next()?;
    let is_argument = |w: &&str| {
        (w.starts_with('-') && w.len() > 1) || w.contains(['=', '@']) || w.contains(":/")
    };
    let kept = head.split(' ').take_while(|w| !is_argument(w));
    let kept = kept.map(|word| word.len() + 1).sum::<usize>();
    Some(&head[..kept.saturating_sub(1)]).filter(|title| !title.is_empty())
}

fn without_platform(title: &str) -> &str {
    let platforms = ["-darwin-arm64", "-darwin-x64", "-linux-arm64", "-linux-x64"];
    let short = platforms.iter().find_map(|end| title.strip_suffix(end));
    short.unwrap_or(title)
}

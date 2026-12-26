use std::borrow::Cow;

use super::{Label, Own, ProcessKind, Program, Text, table};
use crate::snapshot::Process;

pub fn app_name(process: &Process) -> Option<Cow<'static, str>> {
    let program = Program::of(process);
    let base = program.own().part(split_helper);
    table::app(base.unwrap_or(program.own()))
        .map(|label| label.title)
        .or(base.map(Text::Own))
        .map(Text::show)
}

pub(super) fn helper<'n>(name: Own<'n>, args: &[&str]) -> Option<Label<'n>> {
    let base = name.part(split_helper);
    let kind_flag = args.iter().find_map(|arg| arg.strip_prefix("--type="));
    let app = table::app(base.unwrap_or(name));
    let browser = app
        .as_ref()
        .is_some_and(|app| app.kind == ProcessKind::Browser);
    if base.is_none() && !(browser && kind_flag.is_some()) {
        return None;
    }
    let role =
        kind_flag.unwrap_or_else(|| &name.as_str()[base.map_or(0, |base| base.as_str().len())..]);
    let detail = if role.contains("enderer") {
        "web page"
    } else if role.contains("GPU") || role.contains("gpu") {
        "graphics"
    } else if role.contains("Plugin") {
        "extensions"
    } else {
        "helper"
    };
    let app = app.unwrap_or(Label::new(
        ProcessKind::App,
        Text::Own(base.unwrap_or(name)),
    ));
    Some(app.detail(detail))
}

fn split_helper(name: &str) -> Option<&str> {
    let name = match name.strip_suffix(')') {
        Some(open) => &open[..open.rfind(" (")?],
        None => name,
    };
    name.strip_suffix(" Helper").filter(|base| !base.is_empty())
}

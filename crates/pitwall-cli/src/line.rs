use std::fmt::Write as _;

use pitwall_core::client::Client;
use pitwall_core::snapshot::{
    Account, PressureLevel, ProcScope, Reading, ResetTime, Snapshot, Threshold, UsageWindow,
    WindowKind, WindowState,
};
use pitwall_core::units::{Percent, UnixMillis};

use crate::config::Config;

pub const DEFAULT_FORMAT: &str = "{usage} cpu {cpu} mem {mem} {waiting} {alert}";

const PLACEHOLDERS: &str = "\
Placeholders:
  {usage}    the usage window closest to its limit: account, window, used, pace, reset
  {account}  that window's account label
  {window}   that window's length or kind: 5h, 7d, 7d opus
  {used}     share of that window used
  {pace}     share of that window's time that has passed
  {reset}    time until that window resets; ~ marks an inferred reset time
  {cpu}      CPU use of all cores
  {mem}      memory pressure: ok, warn or crit
  {waiting}  how many sessions wait for you, as `N waiting`
  {alert}    the highest usage threshold reached, as `!90`
An empty field leaves no gap: runs of spaces collapse to one. Write {{ and }} for literal braces.";

#[derive(clap::Args)]
pub struct LineArgs {
    #[arg(long, help = "Use tmux colour codes")]
    pub tmux: bool,
    #[arg(
        long,
        value_name = "TEMPLATE",
        help = "Template for the line; overrides the config file [config: line.format]",
        long_help = format!(
            "Template for the line; overrides the config file [config: line.format]\n\n\
             Default: {DEFAULT_FORMAT}\n\n{PLACEHOLDERS}"
        )
    )]
    pub format: Option<String>,
}

pub fn run(args: &LineArgs, config: &Config) -> crate::Result {
    let snapshot =
        Client::connect(&config.daemon, config.path.as_deref())?.get(ProcScope::SessionsOnly)?;
    let template = args
        .format
        .as_deref()
        .or(config.view.line_format.as_deref())
        .unwrap_or(DEFAULT_FORMAT);
    let style = if args.tmux { Style::Tmux } else { Style::Plain };
    let line = render(
        template,
        &snapshot,
        &config.daemon.thresholds,
        style,
        UnixMillis::now(),
    );
    println!("{line}");
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Style {
    Plain,
    Tmux,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Colour {
    Green,
    Yellow,
    Red,
}

impl Colour {
    fn tmux(self) -> &'static str {
        match self {
            Self::Green => "green",
            Self::Yellow => "yellow",
            Self::Red => "red",
        }
    }

    fn for_level(value: Percent, warn: f32, crit: f32) -> Self {
        match value.get() {
            v if v >= crit => Self::Red,
            v if v >= warn => Self::Yellow,
            _ => Self::Green,
        }
    }
}

struct Field {
    text: String,
    colour: Option<Colour>,
}

impl Field {
    fn plain(text: String) -> Self {
        Self { text, colour: None }
    }

    fn coloured(text: String, colour: Colour) -> Self {
        Self {
            text,
            colour: Some(colour),
        }
    }

    fn empty() -> Self {
        Self::plain(String::new())
    }
}

pub fn render(
    template: &str,
    snapshot: &Snapshot,
    enabled: &[Threshold],
    style: Style,
    now: UnixMillis,
) -> String {
    let fields = Fields {
        snapshot,
        enabled,
        now,
        binding: binding(snapshot),
    };
    let mut out = String::new();
    let mut rest = template;
    while let Some(i) = rest.find(['{', '}']) {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        if let Some(tail) = rest.strip_prefix("{{") {
            out.push('{');
            rest = tail;
        } else if let Some(tail) = rest.strip_prefix("}}") {
            out.push('}');
            rest = tail;
        } else if let Some((field, len)) = rest
            .strip_prefix('{')
            .and_then(|body| body.split_once('}'))
            .and_then(|(name, _)| Some((fields.get(name)?, name.len() + 2)))
        {
            write_field(&mut out, field, style);
            rest = &rest[len..];
        } else {
            out.push_str(&rest[..1]);
            rest = &rest[1..];
        }
    }
    out.push_str(rest);
    out.split(' ')
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn write_field(out: &mut String, field: Field, style: Style) {
    if field.text.is_empty() {
        return;
    }
    match (style, field.colour) {
        (Style::Plain, _) => out.push_str(&field.text),
        (Style::Tmux, colour) => {
            let text = field.text.replace('#', "##");
            match colour {
                Some(colour) => {
                    let _ = write!(out, "#[fg={}]{text}#[default]", colour.tmux());
                }
                None => out.push_str(&text),
            }
        }
    }
}

struct Binding<'a> {
    account: &'a Account,
    window: &'a UsageWindow,
    reading: &'a Reading,
    elapsed: Option<Percent>,
}

fn binding(snapshot: &Snapshot) -> Option<Binding<'_>> {
    snapshot
        .usage
        .iter()
        .filter_map(|account| {
            let window = account.binding()?;
            match &window.state {
                WindowState::Known { reading, pace, .. } => Some(Binding {
                    account,
                    window,
                    reading,
                    elapsed: pace.as_ref().map(|pace| pace.elapsed),
                }),
                _ => None,
            }
        })
        .max_by(|a, b| a.reading.used.get().total_cmp(&b.reading.used.get()))
}

struct Fields<'a> {
    snapshot: &'a Snapshot,
    enabled: &'a [Threshold],
    now: UnixMillis,
    binding: Option<Binding<'a>>,
}

impl Fields<'_> {
    fn get(&self, name: &str) -> Option<Field> {
        Some(match name {
            "usage" => self.usage(),
            "account" => self.on_binding(|b| Field::plain(b.account.label.clone())),
            "window" => self.on_binding(|b| Field::plain(window_label(b.window))),
            "used" => self.on_binding(|b| used_field(b.reading.used)),
            "pace" => self.on_binding(pace_field),
            "reset" => self.on_binding(|b| Field::plain(self.reset(b.reading).unwrap_or_default())),
            "cpu" => match &self.snapshot.system.cpu {
                Some(cpu) => {
                    Field::coloured(percent(cpu.usage), Colour::for_level(cpu.usage, 50.0, 85.0))
                }
                None => Field::empty(),
            },
            "mem" => self.mem(),
            "waiting" => match self.snapshot.waiting().len() {
                0 => Field::empty(),
                n => Field::coloured(format!("{n} waiting"), Colour::Yellow),
            },
            "alert" => match self
                .snapshot
                .alert(self.enabled)
                .and_then(Threshold::percent)
            {
                Some(at) => Field::coloured(format!("!{:.0}", at.get()), Colour::Red),
                None => Field::empty(),
            },
            _ => return None,
        })
    }

    fn on_binding(&self, f: impl FnOnce(&Binding<'_>) -> Field) -> Field {
        self.binding.as_ref().map_or_else(Field::empty, f)
    }

    fn usage(&self) -> Field {
        let Some(b) = &self.binding else {
            return Field::empty();
        };
        let mut text = format!(
            "{} {} {}",
            b.account.label,
            window_label(b.window),
            percent(b.reading.used)
        );
        if let Some(elapsed) = b.elapsed {
            let _ = write!(text, " pace {}", percent(elapsed));
        }
        if let Some(reset) = self.reset(b.reading) {
            let _ = write!(text, " ↻{reset}");
        }
        Field::coloured(text, usage_colour(b.reading.used))
    }

    fn reset(&self, reading: &Reading) -> Option<String> {
        let (at, mark) = match reading.resets_at.as_ref()? {
            ResetTime::Reported { at } => (*at, ""),
            ResetTime::Inferred { at } => (*at, "~"),
            ResetTime::Unknown => return None,
        };
        Some(format!(
            "{mark}{}",
            countdown(at.0.saturating_sub(self.now.0))
        ))
    }

    fn mem(&self) -> Field {
        let level = self
            .snapshot
            .system
            .memory
            .as_ref()
            .and_then(|memory| memory.pressure.level());
        match level {
            Some(PressureLevel::Normal) => Field::coloured("ok".to_owned(), Colour::Green),
            Some(PressureLevel::Warning) => Field::coloured("warn".to_owned(), Colour::Yellow),
            Some(PressureLevel::Critical) => Field::coloured("crit".to_owned(), Colour::Red),
            None => Field::empty(),
        }
    }
}

fn used_field(used: Percent) -> Field {
    Field::coloured(percent(used), usage_colour(used))
}

fn usage_colour(used: Percent) -> Colour {
    Colour::for_level(used, 75.0, 90.0)
}

fn pace_field(b: &Binding<'_>) -> Field {
    match b.elapsed {
        Some(elapsed) if b.reading.used > elapsed => {
            Field::coloured(percent(elapsed), Colour::Yellow)
        }
        Some(elapsed) => Field::plain(percent(elapsed)),
        None => Field::empty(),
    }
}

fn percent(value: Percent) -> String {
    format!("{:.0}%", value.get().round())
}

fn window_label(window: &UsageWindow) -> String {
    match window.kind {
        WindowKind::ClaudeFiveHour => "5h".to_owned(),
        WindowKind::ClaudeSevenDay => "7d".to_owned(),
        WindowKind::ClaudeSevenDayOpus => "7d opus".to_owned(),
        WindowKind::ClaudeSevenDaySonnet => "7d sonnet".to_owned(),
        WindowKind::CodexPrimary | WindowKind::CodexSecondary | WindowKind::Unknown => {
            window.length_s.map_or_else(
                || "window".to_owned(),
                |secs| countdown(u64::from(secs) * 1000),
            )
        }
    }
}

fn countdown(ms: u64) -> String {
    let minutes = ms / 60_000;
    let (days, hours, mins) = (minutes / 1440, minutes / 60 % 24, minutes % 60);
    match (days, hours, mins) {
        (0, 0, 0) => "<1m".to_owned(),
        (0, 0, m) => format!("{m}m"),
        (0, h, 0) => format!("{h}h"),
        (0, h, m) => format!("{h}h{m}m"),
        (d, 0, _) => format!("{d}d"),
        (d, h, _) => format!("{d}d{h}h"),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use pitwall_core::snapshot::MemoryPressure;

    use super::*;

    const FIXTURE: &str = include_str!("../../pitwall-core/tests/fixtures/snapshot-v1.json");

    fn fixture() -> Snapshot {
        serde_json::from_str(FIXTURE).expect("the fixture is a schema 1 Snapshot")
    }

    fn plain(template: &str, snapshot: &Snapshot) -> String {
        render(
            template,
            snapshot,
            &Threshold::ALL,
            Style::Plain,
            snapshot.taken_at,
        )
    }

    #[test]
    fn default_line_shows_the_binding_window_and_the_machine() {
        assert_eq!(
            plain(DEFAULT_FORMAT, &fixture()),
            "claude 7d 92% pace 86% ↻1d cpu 38% mem warn 2 waiting !90"
        );
    }

    #[test]
    fn tmux_style_wraps_each_field_in_a_colour() {
        let line = render(
            DEFAULT_FORMAT,
            &fixture(),
            &Threshold::ALL,
            Style::Tmux,
            fixture().taken_at,
        );
        assert_eq!(
            line,
            "#[fg=red]claude 7d 92% pace 86% ↻1d#[default] \
             cpu #[fg=green]38%#[default] \
             mem #[fg=yellow]warn#[default] \
             #[fg=yellow]2 waiting#[default] \
             #[fg=red]!90#[default]"
        );
    }

    #[test]
    fn single_fields_render_on_their_own() {
        let snapshot = fixture();
        let cases = [
            ("{account}/{window}", "claude/7d"),
            ("{used} of time {pace}", "92% of time 86%"),
            ("resets in {reset}", "resets in 1d"),
            ("{{cpu}} = {cpu}", "{cpu} = 38%"),
            ("{nope} {cpu", "{nope} {cpu"),
            ("a } b {", "a } b {"),
        ];
        for (template, expected) in cases {
            assert_eq!(plain(template, &snapshot), expected, "{template}");
        }
    }

    #[test]
    fn disabled_thresholds_do_not_light_the_marker() {
        let snapshot = fixture();
        let line = render(
            "{alert}",
            &snapshot,
            &[Threshold::P100],
            Style::Plain,
            snapshot.taken_at,
        );
        assert_eq!(line, "");
        let line = render(
            "[{alert}]",
            &snapshot,
            &[Threshold::P75],
            Style::Plain,
            snapshot.taken_at,
        );
        assert_eq!(line, "[!75]");
    }

    #[test]
    fn empty_fields_leave_no_gaps() {
        let mut snapshot = fixture();
        snapshot.usage = Arc::new(Vec::new());
        snapshot.sessions = Arc::new(Vec::new());
        snapshot.system.memory.as_mut().unwrap().pressure = MemoryPressure::Unknown;
        assert_eq!(plain(DEFAULT_FORMAT, &snapshot), "cpu 38% mem");
    }

    #[test]
    fn the_binding_window_spans_accounts_and_marks_inferred_resets() {
        let mut snapshot = fixture();
        let accounts = Arc::make_mut(&mut snapshot.usage);
        accounts.retain(|account| account.label == "codex");
        assert_eq!(
            plain("{usage}", &snapshot),
            "codex 7d 41%",
            "a window without pace or reset prints only what it has"
        );
        let codex = &mut accounts_mut(&mut snapshot)[0];
        codex.windows.truncate(1);
        assert_eq!(plain("{usage}", &snapshot), "codex 5h 12% ↻~2h30m");
    }

    fn accounts_mut(snapshot: &mut Snapshot) -> &mut Vec<Account> {
        Arc::make_mut(&mut snapshot.usage)
    }

    #[test]
    fn tmux_output_escapes_hash_in_values() {
        let mut snapshot = fixture();
        accounts_mut(&mut snapshot)[0].label = "c#1".to_owned();
        let line = render("{account}", &snapshot, &[], Style::Tmux, snapshot.taken_at);
        assert_eq!(line, "c##1");
    }

    #[test]
    fn countdown_is_compact() {
        for (ms, expected) in [
            (0, "<1m"),
            (59_999, "<1m"),
            (45 * 60_000, "45m"),
            (3 * 3_600_000, "3h"),
            (3 * 3_600_000 + 20 * 60_000, "3h20m"),
            (2 * 86_400_000 + 4 * 3_600_000 + 59 * 60_000, "2d4h"),
        ] {
            assert_eq!(countdown(ms), expected, "{ms}");
        }
    }
}

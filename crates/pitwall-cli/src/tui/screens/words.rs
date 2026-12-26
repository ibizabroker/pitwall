use pitwall_cli::clock::Clock;
use pitwall_core::names::ProcessKind;
use pitwall_core::snapshot::{
    Account, AccountId, Activity, Cost, CostBasis, EventKind, Harness, Mux, Session, SessionState,
    TerminalApp, TerminalRef, WaitReason, WindowKind,
};
use pitwall_core::units::{Bytes, UnixMillis, Usd};

use super::View;
use crate::tui::ui::{Tone, text};

pub fn agent_name(harness: Harness) -> &'static str {
    match harness {
        Harness::ClaudeCode => "Claude",
        Harness::Codex => "Codex",
        Harness::OpenCode => "OpenCode",
        Harness::Unknown => "Agent",
    }
}

pub fn session_name(session: &Session) -> String {
    let path = session
        .repo
        .as_ref()
        .map_or(&session.cwd, |repo| &repo.root);
    path.file_name().map_or_else(
        || path.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    )
}

pub fn duration(ms: u64) -> String {
    let minutes = ms / 60_000;
    match minutes {
        0 => "under a minute".into(),
        1..60 => format!("{minutes} min"),
        60..1440 if minutes.is_multiple_of(60) => format!("{} h", minutes / 60),
        60..1440 => format!("{} h {} min", minutes / 60, minutes % 60),
        1440..2880 => "1 day".into(),
        _ => format!("{} days", minutes / 1440),
    }
}

pub fn moment(clock: Clock, at: UnixMillis, now: UnixMillis) -> String {
    let time = clock.time(at);
    match clock.day_name(at, now).as_str() {
        "today" => format!("at {time}"),
        day @ ("tomorrow" | "yesterday") => format!("{day} at {time}"),
        day => format!("on {day} at {time}"),
    }
}

pub fn doing(session: &Session, now: UnixMillis) -> (String, Tone) {
    let since = |at: &UnixMillis| duration(now.0.saturating_sub(at.0));
    match &session.state {
        SessionState::Live { activity } => match activity {
            Activity::Working { since: at } => (format!("Working {}", since(at)), Tone::Mint),
            Activity::Waiting { reason, .. } => (waiting(*reason).into(), Tone::Flag),
            Activity::Unknown => quiet(session, now),
        },
        SessionState::Ended { ended_at } => (format!("Ended {} ago", since(ended_at)), Tone::Mute),
        SessionState::Unknown => quiet(session, now),
    }
}

pub const NOT_SURE: &str = "Not sure yet";

fn quiet(session: &Session, now: UnixMillis) -> (String, Tone) {
    let written = session.transcript.as_ref().map(|t| t.last_write);
    let still = written.map(|at| now.0.saturating_sub(at.0));
    let text = match still {
        Some(ms) if ms >= 60_000 => format!("Quiet for {}", duration(ms)),
        _ => NOT_SURE.into(),
    };
    (text, Tone::Mute)
}

pub fn terminal_name(terminal: &TerminalRef) -> Option<&'static str> {
    Some(match (&terminal.app, &terminal.mux) {
        (TerminalApp::Rex { .. }, _) => "Rex",
        (TerminalApp::Iterm2 { .. }, _) => "iTerm2",
        (TerminalApp::Ghostty, _) => "Ghostty",
        (TerminalApp::WezTerm { .. }, _) => "WezTerm",
        (TerminalApp::Kitty { .. }, _) => "kitty",
        (TerminalApp::AppleTerminal, _) => "Terminal",
        (TerminalApp::Konsole { .. }, _) => "Konsole",
        (TerminalApp::Alacritty { .. }, _) => "Alacritty",
        (TerminalApp::Warp, _) => "Warp",
        (TerminalApp::VsCode { fork }, _) => match fork.as_str() {
            "cursor" => "Cursor",
            "windsurf" => "Windsurf",
            _ => "VS Code",
        },
        (TerminalApp::JetBrains, _) => "JetBrains",
        (TerminalApp::GnomeTerminal, _) => "GNOME Terminal",
        (TerminalApp::Unknown, Some(Mux::Tmux { .. })) => "tmux",
        (TerminalApp::Unknown, Some(Mux::Zellij { .. })) => "Zellij",
        (TerminalApp::Unknown, Some(Mux::Screen { .. })) => "screen",
        (TerminalApp::Unknown, _) => return None,
    })
}

pub fn shows(view: View) -> &'static str {
    match view {
        View::Machine => "Shows what this computer is doing",
        View::Agents => "Shows every agent and who waits",
        View::Processes => "Shows everything that is running",
        View::Limits => "Shows how much of each plan is used",
        View::Activity => "Shows what happened, newest first",
    }
}

pub fn waiting(reason: WaitReason) -> &'static str {
    match reason {
        WaitReason::Permission => "Asking for permission",
        WaitReason::TurnDone => "Finished its turn",
        WaitReason::Unknown => "Waiting for you",
    }
}

pub fn whole(n: usize) -> String {
    let digits = n.to_string();
    let mut said = String::new();
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            said.push(',');
        }
        said.push(digit);
    }
    said
}

pub fn memory(bytes: Bytes) -> String {
    const MB: f64 = 1024.0 * 1024.0;
    let mb = bytes.0 as f64 / MB;
    if mb >= 1000.0 {
        format!("{:.1} GB", mb / 1024.0)
    } else {
        format!("{mb:.0} MB")
    }
}

pub fn rows(says: &str, width: u16) -> u16 {
    wrap(says, width).0
}

pub fn settle(says: &str, width: u16) -> u16 {
    let (rows, _) = wrap(says, width);
    let fits = |width: &u16| matches!(wrap(says, *width), (r, last) if r == rows && last > 1);
    (width / 2..=width).rev().find(fits).unwrap_or(width)
}

fn wrap(says: &str, width: u16) -> (u16, usize) {
    let (mut rows, mut used, mut words) = (1, 0, 0);
    for word in says.split_whitespace() {
        let word = text::width(word);
        if used > 0 && used + 1 + word > width {
            (rows, used, words) = (rows + 1, 0, 0);
        }
        used += word + u16::from(used > 0);
        words += 1;
    }
    (rows, words)
}

#[derive(Clone, Debug, PartialEq)]
pub struct LimitName {
    pub agent: &'static str,
    pub span: String,
    pub account: Option<String>,
}

pub fn limit_name(
    usage: &[Account],
    account: &AccountId,
    kind: WindowKind,
    length_s: Option<u32>,
) -> LimitName {
    let known = usage.iter().find(|a| a.id == *account);
    let with_limits = usage
        .iter()
        .filter(|a| a.id.harness == account.harness && !a.windows.is_empty());
    let label = known.filter(|_| with_limits.count() > 1);
    let window = known.and_then(|a| a.windows.iter().find(|w| w.kind == kind));
    let length_s = length_s.or(window.and_then(|w| w.length_s));
    LimitName {
        agent: agent_name(account.harness),
        span: span(kind, length_s),
        account: label.map(|a| a.label.clone()),
    }
}

impl LimitName {
    pub fn title(&self) -> String {
        self.label(self.agent)
    }

    pub fn owned(&self) -> String {
        self.label(&format!("{}'s", self.agent))
    }

    fn label(&self, agent: &str) -> String {
        let account = self.account.as_ref();
        let account = account.map_or(String::new(), |label| format!(" ({label})"));
        format!("{agent} {}{account}", self.span)
    }

    pub fn verb<'v>(&self, one: &'v str, many: &'v str) -> &'v str {
        if self.span.ends_with("hours") || self.span.ends_with("days") {
            many
        } else {
            one
        }
    }
}

pub fn limit_news(usage: &[Account], event: &EventKind) -> Option<(LimitName, String)> {
    let name = |account, window| limit_name(usage, account, window, None);
    match event {
        EventKind::UsageThreshold {
            account,
            window,
            threshold,
            ..
        } => {
            let name = name(account, *window);
            let level = threshold.percent()?.get();
            let says = if level >= 100.0 {
                format!("{} used up", name.verb("was", "were"))
            } else {
                format!("passed {level:.0}% used")
            };
            Some((name, says))
        }
        EventKind::UsageRenewed { account, window } => Some((
            name(account, *window),
            "renewed, so the full limit is back".into(),
        )),
        _ => None,
    }
}

fn span(kind: WindowKind, length_s: Option<u32>) -> String {
    const HOUR: u32 = 3600;
    const DAY: u32 = 24 * HOUR;
    let length = match length_s {
        None | Some(0) => None,
        Some(DAY) => Some("day".to_string()),
        Some(HOUR) => Some("hour".to_string()),
        Some(s) if s == 7 * DAY => Some("week".to_string()),
        Some(s) if (28 * DAY..=31 * DAY).contains(&s) => Some("month".to_string()),
        Some(s) if s % DAY == 0 => Some(format!("{} days", s / DAY)),
        Some(s) if s % HOUR == 0 => Some(format!("{} hours", s / HOUR)),
        Some(_) => None,
    };
    match kind {
        WindowKind::ClaudeSevenDayOpus => "Opus week".into(),
        WindowKind::ClaudeSevenDaySonnet => "Sonnet week".into(),
        WindowKind::ClaudeFiveHour => "5 hours".into(),
        WindowKind::ClaudeSevenDay => "week".into(),
        WindowKind::CodexSecondary => length.unwrap_or_else(|| "second limit".into()),
        WindowKind::CodexPrimary | WindowKind::Unknown => length.unwrap_or_else(|| "limit".into()),
    }
}

pub fn if_stopped(kind: ProcessKind) -> &'static str {
    match kind {
        ProcessKind::DevServer => "Stopping it closes the preview.",
        ProcessKind::TestRunner => "Stopping it ends the tests.",
        ProcessKind::Build => "Stopping it ends the build.",
        ProcessKind::Mcp => "Stopping it takes some abilities away from the agent.",
        ProcessKind::Agent => "Stopping it ends the session and what it started.",
        ProcessKind::App | ProcessKind::Browser | ProcessKind::Editor => {
            "Work you haven't saved in it may be lost."
        }
        ProcessKind::Shell | ProcessKind::System | ProcessKind::Other => {
            "Stopping it also stops what it started."
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spent {
    pub usd: Usd,
    pub today: bool,
    pub at_least: bool,
    pub basis: CostBasis,
}

impl Spent {
    pub fn when(self) -> &'static str {
        if self.today { "today" } else { "so far" }
    }

    pub fn amount(self) -> String {
        let usd = dollars(self.usd);
        if self.at_least {
            format!("at least {usd}")
        } else {
            usd
        }
    }
}

pub fn spent(session: &Session) -> Option<Spent> {
    let today = session.transcript.as_ref()?.today.as_ref();
    match today.and_then(|day| Some((day.cost.as_ref()?, &day.unpriced))) {
        Some((cost, unpriced)) => known(session, cost, unpriced, true),
        None => spent_in_all(session),
    }
}

pub fn spent_in_all(session: &Session) -> Option<Spent> {
    let transcript = session.transcript.as_ref()?;
    let cost = transcript.cost.as_ref()?;
    known(session, cost, &transcript.unpriced, false)
}

fn known(session: &Session, cost: &Cost, unpriced: &[String], today: bool) -> Option<Spent> {
    let at_least = session.reading_transcript || !unpriced.is_empty();
    (!at_least || cost.usd > Usd(0)).then_some(Spent {
        usd: cost.usd,
        today,
        at_least,
        basis: cost.basis,
    })
}

pub fn alike(sessions: &[&Session]) -> Vec<Option<Spent>> {
    let costs: Vec<_> = sessions.iter().map(|session| spent(session)).collect();
    if costs.iter().flatten().all(|spent| spent.today) {
        return costs;
    }
    sessions.iter().map(|s| spent_in_all(s)).collect()
}

pub fn total(costs: &[Option<Spent>]) -> Option<Spent> {
    let known = || costs.iter().flatten();
    let usd = known().map(|spent| spent.usd.0).sum();
    (usd > 0).then_some(Spent {
        usd: Usd(usd),
        today: known().all(|spent| spent.today),
        at_least: costs.iter().any(|cost| cost.is_none_or(|c| c.at_least)),
        basis: CostBasis::PriceTable,
    })
}

pub fn cost(session: &Session) -> Option<String> {
    match spent(session) {
        Some(spent) => Some(format!("{} {}", spent.amount(), spent.when())),
        None => uncounted(session),
    }
}

pub fn uncounted(session: &Session) -> Option<String> {
    if session.reading_transcript {
        return Some("Still adding up".into());
    }
    no_price(session)
}

pub fn no_price(session: &Session) -> Option<String> {
    match session.transcript.as_ref()?.unpriced.as_slice() {
        [] => None,
        [model] => Some(format!("No price for {model}")),
        [model, rest @ ..] => Some(format!("No price for {model} and {} more", rest.len())),
    }
}

pub fn dollars(usd: Usd) -> String {
    let cents = usd.0.saturating_add(5_000) / 10_000;
    let whole = cents / 100;
    match whole {
        _ if cents == 0 && usd.0 > 0 => "<$0.01".into(),
        0..1000 => format!("${whole}.{:02}", cents % 100),
        1000..1_000_000 => format!("${},{:03}", whole / 1000, whole % 1000),
        _ => format!(
            "${},{:03},{:03}",
            whole / 1_000_000,
            whole / 1000 % 1000,
            whole % 1000
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::screens::testing::with_world;

    #[test]
    fn whole_numbers_get_a_comma_at_each_thousand() {
        let said = [0, 999, 1000, 1509, 123_456, 1_000_000].map(whole);
        let wanted = ["0", "999", "1,000", "1,509", "123,456", "1,000,000"];
        assert_eq!(said, wanted);
    }

    #[test]
    fn durations_read_like_a_person_would_say_them() {
        assert_eq!(duration(20_000), "under a minute");
        assert_eq!(duration(4 * 60_000), "4 min");
        assert_eq!(duration(125 * 60_000), "2 h 5 min");
        assert_eq!(duration(120 * 60_000), "2 h");
        assert_eq!(duration(30 * 3_600_000), "1 day");
        assert_eq!(duration(80 * 3_600_000), "3 days");
    }

    #[test]
    fn quantities_use_plain_units() {
        assert_eq!(memory(Bytes(412 * 1024 * 1024)), "412 MB");
        assert_eq!(memory(Bytes(1288 * 1024 * 1024)), "1.3 GB");
    }

    #[test]
    fn dollars_round_to_cents_and_keep_large_amounts_short() {
        assert_eq!(dollars(Usd(3_184_999)), "$3.18");
        assert_eq!(dollars(Usd(0)), "$0.00");
        assert_eq!(dollars(Usd(4_999)), "<$0.01");
        assert_eq!(dollars(Usd(999_996_000)), "$1,000");
        assert_eq!(dollars(Usd(1_204_600_000)), "$1,204");
        assert_eq!(dollars(Usd(2_001_034_000_000)), "$2,001,034");
    }

    #[test]
    fn a_cost_says_today_only_when_todays_part_is_known() {
        with_world(|world| {
            let said: Vec<_> = world.snapshot.sessions.iter().filter_map(cost).collect();
            assert_eq!(said, ["$1.48 today", "$0.12 so far"]);

            let mut reading = world.snapshot.sessions[0].clone();
            reading.reading_transcript = true;
            assert_eq!(cost(&reading).as_deref(), Some("at least $1.48 today"));
            let today = reading.transcript.as_mut().unwrap().today.as_mut();
            today.unwrap().cost.as_mut().unwrap().usd = Usd(0);
            assert_eq!(cost(&reading).as_deref(), Some("Still adding up"));
            reading.reading_transcript = false;
            assert_eq!(cost(&reading).as_deref(), Some("$0.00 today"));
        });
    }

    #[test]
    fn a_cost_with_a_part_that_has_no_price_says_at_least() {
        let mut session = crate::tui::screens::testing::fixture().sessions[0].clone();
        let transcript = session.transcript.as_mut().unwrap();
        transcript.unpriced = vec!["new-model".into()];
        assert_eq!(cost(&session).as_deref(), Some("$1.48 today"));

        let transcript = session.transcript.as_mut().unwrap();
        transcript.today.as_mut().unwrap().unpriced = vec!["new-model".into()];
        assert_eq!(cost(&session).as_deref(), Some("at least $1.48 today"));

        let transcript = session.transcript.as_mut().unwrap();
        transcript.today.as_mut().unwrap().cost = None;
        assert_eq!(cost(&session).as_deref(), Some("at least $3.41 so far"));

        let transcript = session.transcript.as_mut().unwrap();
        transcript.cost = None;
        assert_eq!(cost(&session).as_deref(), Some("No price for new-model"));
        let transcript = session.transcript.as_mut().unwrap();
        transcript.unpriced.push("newer-model".into());
        let both = "No price for new-model and 1 more";
        assert_eq!(cost(&session).as_deref(), Some(both));
    }

    #[test]
    fn an_unknown_state_is_quiet_only_when_the_transcript_says_so() {
        let snapshot = crate::tui::screens::testing::fixture();
        let mut session = snapshot.sessions[0].clone();
        session.state = SessionState::Live {
            activity: Activity::Unknown,
        };
        let written = session.transcript.as_ref().unwrap().last_write.0;
        let after = |ms| doing(&session, UnixMillis(written + ms)).0;
        assert_eq!(after(2 * 3_600_000), "Quiet for 2 h");
        assert_eq!(after(5_000), NOT_SURE);
        session.transcript = None;
        assert_eq!(doing(&session, UnixMillis(written)).0, NOT_SURE);
    }

    #[test]
    fn a_limit_is_named_by_its_length_and_by_its_account_when_there_are_several() {
        with_world(|world| {
            let mut usage = world.snapshot.usage.to_vec();
            let claude = usage[0].id.clone();
            let name = limit_name(&usage, &claude, WindowKind::ClaudeSevenDay, None);
            assert_eq!(name.owned(), "Claude's week");
            assert_eq!(name.verb("runs", "run"), "runs");
            usage[1].windows = usage[0].windows.clone();
            let name = limit_name(&usage, &claude, WindowKind::ClaudeFiveHour, None);
            assert_eq!(name.title(), "Claude 5 hours (claude)");
            assert_eq!(name.verb("runs", "run"), "run");
        });
        let codex = |length| span(WindowKind::CodexPrimary, length);
        assert_eq!(codex(Some(30 * 86_400)), "month");
        assert_eq!(codex(Some(3 * 86_400)), "3 days");
        assert_eq!(codex(None), "limit");
        assert_eq!(codex(Some(1000)), "limit");
    }
}

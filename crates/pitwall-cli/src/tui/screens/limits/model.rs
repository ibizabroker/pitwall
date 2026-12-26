use pitwall_core::snapshot::{
    AccountId, ForecastOutcome, Reading, ResetTime, Snapshot, UsagePoint, UsageWindow, WindowKind,
    WindowState,
};
use pitwall_core::units::UnixMillis;

use crate::tui::screens::World;
use crate::tui::screens::words::{self, LimitName};
use crate::tui::ui::Tone;
use pitwall_cli::clock::{self, Clock};

const MINUTE_MS: u64 = 60_000;
const HOUR_MS: f32 = 3_600_000.0;
const DAY_MS: u64 = 86_400_000;
const STALE_MS: u64 = 15 * MINUTE_MS;

pub type Key = (AccountId, WindowKind);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Outlook {
    UsedUp,
    RunsOut(UnixMillis),
    Lasts,
    Open,
    Renewed(UnixMillis),
    Unread,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Renewal {
    pub at: UnixMillis,
    pub reported: bool,
}

impl Renewal {
    pub fn when(self, clock: Clock, now: UnixMillis) -> String {
        let when = words::moment(clock, self.at, now);
        if self.reported {
            return when;
        }
        let bare = when.strip_prefix("at ").or(when.strip_prefix("on "));
        format!("by {}", bare.unwrap_or(&when))
    }
}

pub struct Limit<'a> {
    pub key: Key,
    pub name: LimitName,
    pub outlook: Outlook,
    pub renewal: Option<Renewal>,
    window: &'a UsageWindow,
}

pub fn limits(snapshot: &Snapshot) -> Vec<Limit<'_>> {
    let usage = &snapshot.usage;
    let windows = usage
        .iter()
        .flat_map(|account| account.windows.iter().map(move |window| (account, window)));
    windows
        .map(|(account, window)| Limit {
            key: (account.id.clone(), window.kind),
            name: words::limit_name(usage, &account.id, window.kind, window.length_s),
            outlook: outlook(window),
            renewal: renewal(window),
            window,
        })
        .collect()
}

fn outlook(window: &UsageWindow) -> Outlook {
    match &window.state {
        WindowState::Known { reading, .. } if reading.used.get() >= 100.0 => Outlook::UsedUp,
        WindowState::Known { forecast, .. } => match forecast.as_ref().map(|f| &f.outcome) {
            Some(ForecastOutcome::RunsOutAt { at }) => Outlook::RunsOut(*at),
            Some(ForecastOutcome::LastsUntilReset) => Outlook::Lasts,
            Some(ForecastOutcome::Unknown) | None => Outlook::Open,
        },
        WindowState::Renewed { renewed_at, .. } => Outlook::Renewed(*renewed_at),
        WindowState::Unknown => Outlook::Unread,
    }
}

fn renewal(window: &UsageWindow) -> Option<Renewal> {
    let WindowState::Known { reading, .. } = &window.state else {
        return None;
    };
    let (at, reported) = match reading.resets_at.as_ref()? {
        ResetTime::Reported { at } => (*at, true),
        ResetTime::Inferred { at } => (*at, false),
        ResetTime::Unknown => return None,
    };
    let minute = (at.0 + MINUTE_MS / 2) / MINUTE_MS * MINUTE_MS;
    Some(Renewal {
        at: UnixMillis(minute),
        reported,
    })
}

pub fn soonest_trouble<'l, 'a>(limits: &'l [Limit<'a>]) -> Option<&'l Limit<'a>> {
    let troubled = limits.iter().filter(|limit| limit.troubled());
    troubled.min_by_key(|limit| match limit.outlook {
        Outlook::RunsOut(at) => at,
        _ => UnixMillis(0),
    })
}

pub fn fullest<'l, 'a>(limits: &'l [Limit<'a>]) -> Option<&'l Limit<'a>> {
    let read = limits.iter().filter(|limit| limit.reading().is_some());
    read.max_by(|a, b| a.used().total_cmp(&b.used()))
        .or(limits.first())
}

pub fn headline(
    limits: &[Limit],
    trouble: Option<&Limit>,
    clock: Clock,
    world: &World,
) -> (String, Vec<String>) {
    if let Some(limit) = trouble {
        return limit.headline(clock, world.now());
    }
    let read = limits.iter().filter(|limit| limit.reading().is_some());
    let read: Vec<&Limit> = read.collect();
    let sure = read.len() == limits.len();
    let sure = sure && read.iter().all(|limit| limit.outlook == Outlook::Lasts);
    let (title, note) = match (limits.len(), read.len()) {
        (0, _) => (
            "No limits have been read yet",
            "They show up here by themselves.",
        ),
        (_, 0) if limits.iter().all(|limit| limit.outlook == Outlook::Unread) => (
            "Your limits can't be read",
            "They come in a form this pitwall does not know.",
        ),
        (_, 0) => (
            "Your limits have renewed",
            "Nothing has been read since, so what is used now is not known.",
        ),
        (_, 1) if sure => (
            "Your limit lasts until it renews",
            "At the pace of the last half hour.",
        ),
        _ if sure => (
            "Every limit lasts until it renews",
            "At the pace of the last half hour.",
        ),
        _ => (
            "No limit is about to run out",
            "As far as the readings so far can tell.",
        ),
    };
    (title.into(), vec![note.into()])
}

impl Limit<'_> {
    pub fn troubled(&self) -> bool {
        matches!(self.outlook, Outlook::UsedUp | Outlook::RunsOut(_))
    }

    pub fn reading(&self) -> Option<&Reading> {
        match &self.window.state {
            WindowState::Known { reading, .. } => Some(reading),
            WindowState::Renewed { .. } | WindowState::Unknown => None,
        }
    }

    pub fn used(&self) -> f32 {
        self.reading().map_or(0.0, |reading| reading.used.get())
    }

    pub fn share(&self) -> Option<String> {
        let used = self.reading()?.used.get();
        let whole = used.round().min(if used < 100.0 { 99.0 } else { 100.0 });
        Some(format!("{whole}%"))
    }

    pub fn pace(&self, now: UnixMillis) -> Option<f32> {
        self.start().filter(|_| self.stale(now).is_none())?;
        match &self.window.state {
            WindowState::Known { pace, .. } => pace.as_ref().map(|pace| pace.elapsed.get()),
            _ => None,
        }
    }

    pub fn burn_per_hour(&self) -> Option<f32> {
        match &self.window.state {
            WindowState::Known { forecast, .. } => forecast.as_ref().map(|f| f.burn_per_hour),
            _ => None,
        }
    }

    pub fn length_ms(&self) -> Option<u64> {
        let length = self.window.length_s.filter(|length| *length > 0)?;
        Some(u64::from(length) * 1000)
    }

    pub fn start(&self) -> Option<UnixMillis> {
        let renewal = self.renewal.filter(|renewal| renewal.reported)?;
        let start = renewal.at.0.checked_sub(self.length_ms()?)?;
        Some(UnixMillis(start))
    }

    pub fn points(&self) -> Vec<UsagePoint> {
        let Some(reading) = self.reading() else {
            return Vec::new();
        };
        let newest = UsagePoint {
            at: reading.observed_at,
            used: reading.used,
        };
        let earlier = self.window.history.iter().copied();
        let mut points: Vec<UsagePoint> = earlier.filter(|p| p.at < newest.at).collect();
        points.push(newest);
        points
    }

    pub fn stale(&self, now: UnixMillis) -> Option<String> {
        let age = now.0.saturating_sub(self.reading()?.observed_at.0);
        (age > STALE_MS).then(|| format!("Read {} ago", words::duration(age)))
    }

    pub fn tone(&self) -> Tone {
        match self.outlook {
            Outlook::UsedUp => Tone::Red,
            Outlook::RunsOut(_) => Tone::Flag,
            _ => Tone::Mint,
        }
    }

    pub fn renews(&self, clock: Clock, now: UnixMillis) -> Option<String> {
        let renewal = self.renewal?;
        let by = if renewal.reported { "" } else { "by " };
        let (day, time) = (clock.day_name(renewal.at, now), clock.time(renewal.at));
        Some(format!("Renews {by}{day}, {time}"))
    }

    pub fn headline(&self, clock: Clock, now: UnixMillis) -> (String, Vec<String>) {
        let owned = self.name.owned();
        let mut notes = Vec::new();
        let title = match self.outlook {
            Outlook::UsedUp => {
                if let Some(renewal) = self.renewal {
                    let left = words::duration(renewal.at.0.saturating_sub(now.0));
                    notes.push(format!("It renews {}.", renewal.when(clock, now)));
                    notes.push(format!("That is in {left}."));
                }
                format!("{owned} {} used up", self.name.verb("is", "are"))
            }
            Outlook::RunsOut(at) if at <= now => {
                notes.push("That is where the last readings were heading.".into());
                format!("{owned} may have run out by now")
            }
            Outlook::RunsOut(at) => {
                let about = clock::rough(at);
                let time = clock.time(about);
                let today = clock.local(about).day == clock.local(now).day;
                let runs = self.name.verb("runs", "run");
                let when = match clock.day_name(about, now) {
                    _ if today => format!("around {time}"),
                    day if day == "tomorrow" => day,
                    day => format!("on {day}"),
                };
                let (pace, renews) = match self.name.account {
                    Some(_) => ("at this pace", "Renews"),
                    None => ("if you keep going at this pace", "It renews"),
                };
                notes.push(if today {
                    "If you keep going at this pace.".into()
                } else {
                    format!("Around {time}, {pace}.")
                });
                if let Some(renewal) = self.renewal {
                    let gap = words::duration(renewal.at.0.saturating_sub(at.0));
                    let when = renewal.when(clock, now);
                    notes.push(format!("{renews} {when}, {gap} later."));
                }
                format!("{owned} {runs} out {when}")
            }
            _ => String::new(),
        };
        (title, notes)
    }

    pub fn verdict(&self, clock: Clock, now: UnixMillis) -> (String, Tone) {
        let back = self.renewal.map(|renewal| {
            let left = words::duration(renewal.at.0.saturating_sub(now.0));
            format!("{}, in {left}", renewal.when(clock, now))
        });
        let used = self.used();
        match (self.outlook, back) {
            (Outlook::UsedUp, Some(back)) => (
                format!("Used up. The full limit is back {back}."),
                Tone::Red,
            ),
            (Outlook::UsedUp, None) => ("Used up.".into(), Tone::Red),
            (Outlook::RunsOut(at), _) if at <= now => {
                ("It may have run out by now.".into(), Tone::Flag)
            }
            (Outlook::RunsOut(at), _) => {
                let about = clock::rough(at);
                let time = clock.time(about);
                let before = self.renewal.map_or("", |_| ", before it renews");
                let text = match clock.day_name(about, now).as_str() {
                    "today" => format!("Runs out around {time}{before}."),
                    day => format!("Runs out {day} around {time}{before}."),
                };
                (text, Tone::Flag)
            }
            (Outlook::Renewed(at), _) => {
                let when = words::moment(clock, at, now);
                (format!("Renewed {when}. Nothing read since."), Tone::Mute)
            }
            (Outlook::Unread, _) => ("This pitwall can't read this limit.".into(), Tone::Mute),
            (Outlook::Lasts | Outlook::Open, _) if used < 5.0 => {
                ("Hardly touched. Room to spare.".into(), Tone::Mint)
            }
            (Outlook::Lasts, Some(back)) => (
                format!("Fine. It lasts until it renews {back}."),
                Tone::Mint,
            ),
            (Outlook::Lasts, None) => ("Fine at this pace.".into(), Tone::Mint),
            (Outlook::Open, back) => match (self.pace(now), back) {
                (Some(gone), _) if used <= gone => {
                    let text = format!("Slower than an even pace: {gone:.0}% of the time is gone.");
                    (text, Tone::Mint)
                }
                (Some(gone), _) => {
                    let text = format!("Faster than an even pace: {gone:.0}% of the time is gone.");
                    (text, Tone::Ink)
                }
                (None, Some(back)) => (format!("It renews {back}."), Tone::Mute),
                (None, None) => ("When it renews is not known.".into(), Tone::Mute),
            },
        }
    }

    pub fn advice(&self) -> Option<(String, String)> {
        let burn = self.burn_per_hour()?;
        let (reading, start) = (self.reading()?, self.start()?);
        let gone = reading.observed_at.0.checked_sub(start.0)?;
        let left = self.renewal?.at.0.checked_sub(reading.observed_at.0)?;
        let used = reading.used.get();
        let early = gone * 20 < self.length_ms()?;
        if early || left == 0 || !(1.0..100.0).contains(&used) {
            return None;
        }
        let per_hour = |share: f32, ms: u64| share / (ms as f32 / HOUR_MS);
        let (so_far, spare) = (per_hour(used, gone), per_hour(100.0 - used, left));
        let share = self.share()?;
        let first = format!("You used {share} in the first {}.", length(gone));
        let (rate, unit) = if left >= 2 * DAY_MS {
            (spare * 24.0, "a day")
        } else {
            (spare, "an hour")
        };
        let rate = if rate < 1.0 {
            "less than 1%".into()
        } else {
            format!("about {rate:.0}%")
        };
        let numbers = format!("{first} What is left comes to {rate} {unit}.");
        let agent = self.name.agent;
        let advice = match self.outlook {
            Outlook::RunsOut(_) if spare < so_far * 0.95 => {
                let part = part(spare / so_far);
                format!("To make it last, use {agent} {part} you have so far.")
            }
            Outlook::RunsOut(_) => {
                let part = part(spare / burn);
                format!("To make it last, use {agent} {part} in the last half hour.")
            }
            Outlook::Lasts => format!("You can keep using {agent} as you do now."),
            _ => return None,
        };
        Some((advice, numbers))
    }
}

fn length(ms: u64) -> String {
    let hours = ms / 3_600_000;
    match hours {
        0..2 => words::duration(ms),
        2..48 => format!("{hours} hours"),
        _ => words::duration(ms),
    }
}

fn part(share: f32) -> &'static str {
    const PARTS: [(f32, &str); 10] = [
        (0.9, "a little less than"),
        (0.7, "about three quarters as much as"),
        (0.58, "about two thirds as much as"),
        (0.42, "about half as much as"),
        (0.29, "about a third as much as"),
        (0.225, "about a quarter as much as"),
        (0.18, "about one fifth as much as"),
        (0.145, "about one sixth as much as"),
        (0.11, "about one eighth as much as"),
        (0.09, "about one tenth as much as"),
    ];
    let fits = PARTS.iter().find(|(least, _)| share >= *least);
    fits.map_or("less than one tenth as much as", |(_, words)| words)
}

use std::collections::{HashMap, HashSet};

use crate::collector::{AccountInfo, ReadingUpdate};
use crate::snapshot::{
    Account, AccountId, ExtraUsage, Forecast, ForecastOutcome, LiveCheckState, Pace, Reading,
    ReadingSource, ResetTime, UsagePoint, UsageWindow, WindowKind, WindowState,
};
use crate::units::{Percent, UnixMillis};

const MINUTE_MS: u64 = 60_000;
const HOUR_MS: u64 = 60 * MINUTE_MS;
const BURN_SPAN_MS: u64 = 30 * MINUTE_MS;
const MIN_BURN_SPAN_MS: u64 = 5 * MINUTE_MS;
const RENEWAL_DROP: f32 = 1.0;
const MAX_READINGS: usize = 2048;
const DEFAULT_LENGTH_MS: u64 = 7 * 24 * HOUR_MS;
const WINDOW_ORDER: [WindowKind; 6] = [
    WindowKind::ClaudeFiveHour,
    WindowKind::ClaudeSevenDay,
    WindowKind::ClaudeSevenDayOpus,
    WindowKind::ClaudeSevenDaySonnet,
    WindowKind::CodexPrimary,
    WindowKind::CodexSecondary,
];

#[derive(Default)]
pub struct ReadingHistory {
    live: HashSet<AccountId>,
    windows: HashMap<(AccountId, WindowKind), WindowHistory>,
    extras: HashMap<AccountId, (UnixMillis, ExtraUsage)>,
}

#[derive(Default)]
struct WindowHistory {
    length_s: Option<u32>,
    readings: Vec<Reading>,
}

impl ReadingHistory {
    pub fn push(&mut self, update: ReadingUpdate) {
        let at = update.reading.observed_at;
        let newer = self
            .extras
            .get(&update.account)
            .is_none_or(|(seen, _)| *seen <= at);
        match update.extra {
            Some(extra) if newer => {
                self.extras.insert(update.account.clone(), (at, extra));
            }
            None if newer && update.reading.source == ReadingSource::ClaudeLiveCheck => {
                self.extras.remove(&update.account);
            }
            _ => {}
        }
        if !self.live.contains(&update.account) {
            self.live.insert(update.account.clone());
        }
        self.insert(
            update.account,
            update.window,
            update.length_s,
            update.reading,
        );
    }

    pub(crate) fn insert(
        &mut self,
        account: AccountId,
        kind: WindowKind,
        length_s: Option<u32>,
        reading: Reading,
    ) {
        let window = self.windows.entry((account, kind)).or_default();
        if length_s.is_some() {
            window.length_s = length_s;
        }
        let repeat = window
            .readings
            .iter()
            .any(|kept| kept.source == reading.source && kept.observed_at == reading.observed_at);
        if repeat {
            return;
        }
        let place = |kept: &Reading| (kept.observed_at, source_rank(kept.source));
        let at = window
            .readings
            .partition_point(|kept| place(kept) <= place(&reading));
        window.readings.insert(at, reading);

        let newest = window.readings.last().map_or(0, |last| last.observed_at.0);
        let keep_ms = keep_ms(window.length_s, kind);
        window
            .readings
            .retain(|kept| kept.observed_at.0 + keep_ms >= newest);
        if window.readings.len() > MAX_READINGS {
            let recent = window
                .readings
                .partition_point(|kept| kept.observed_at.0 + BURN_SPAN_MS < newest);
            let recent = window.readings.split_off(recent);
            let len_ms = length_ms(window.length_s, kind);
            window.readings = thinned(&window.readings, len_ms).cloned().collect();
            window.readings.extend(recent);
        }
    }

    pub(crate) fn forget_after(&mut self, account: &AccountId, kind: WindowKind, at: UnixMillis) {
        if let Some(window) = self.windows.get_mut(&(account.clone(), kind)) {
            window.readings.retain(|kept| kept.observed_at <= at);
        }
    }

    pub(crate) fn expire(&mut self, now: UnixMillis, newest_ms: u64) {
        self.windows.retain(|(_, kind), window| {
            let keep_ms = keep_ms(window.length_s, *kind);
            let age = |reading: &Reading| now.0.saturating_sub(reading.observed_at.0);
            let carried = window.readings.last().and_then(|newest| {
                let period = &window.readings[period_start(&window.readings)..];
                carried_reset(period, newest.observed_at)
            });
            let mut newest = window.readings.pop();
            if let Some(newest) = &mut newest
                && newest.resets_at.is_none()
            {
                newest.resets_at = carried;
            }
            window.readings.retain(|kept| age(kept) <= keep_ms);
            let newest = newest.filter(|newest| age(newest) <= keep_ms.max(newest_ms));
            window.readings.extend(newest);
            !window.readings.is_empty()
        });
    }

    pub(crate) fn thinned(
        &self,
    ) -> impl Iterator<Item = (&AccountId, WindowKind, Option<u32>, &Reading)> {
        self.windows.iter().flat_map(|((account, kind), window)| {
            thinned(&window.readings, length_ms(window.length_s, *kind))
                .map(move |reading| (account, *kind, window.length_s, reading))
        })
    }

    pub(crate) fn as_last_read(&self) -> Vec<(AccountId, UsageWindow)> {
        self.windows
            .iter()
            .filter_map(|((account, kind), window)| {
                let wall = window.readings.last()?.observed_at;
                Some((account.clone(), window_state(*kind, window, wall)?))
            })
            .collect()
    }
}

fn keep_ms(length_s: Option<u32>, kind: WindowKind) -> u64 {
    2 * length_ms(length_s, kind).unwrap_or(DEFAULT_LENGTH_MS)
}

pub fn build_accounts(
    infos: &[AccountInfo],
    history: &ReadingHistory,
    checks: &[(AccountId, LiveCheckState)],
    wall: UnixMillis,
) -> Vec<Account> {
    let mut ids: Vec<&AccountId> = infos
        .iter()
        .map(|info| &info.id)
        .chain(&history.live)
        .chain(checks.iter().map(|(id, _)| id))
        .collect();
    ids.sort_by(|a, b| (a.harness, &a.dir).cmp(&(b.harness, &b.dir)));
    ids.dedup();
    let labels = unique_labels(&ids);

    ids.into_iter()
        .zip(labels)
        .map(|(id, label)| {
            let info = infos.iter().find(|info| &info.id == id);
            let mut windows: Vec<UsageWindow> = history
                .windows
                .iter()
                .filter(|((owner, _), _)| owner == id)
                .filter_map(|((_, kind), window)| window_state(*kind, window, wall))
                .collect();
            windows.sort_by_key(|window| order(window.kind));
            Account {
                id: id.clone(),
                label,
                email: info.and_then(|info| info.email.clone()),
                plan: info.and_then(|info| info.plan.clone()),
                windows,
                extra: info
                    .and_then(|info| info.extra.clone())
                    .or_else(|| history.extras.get(id).map(|(_, extra)| extra.clone())),
                live_check: checks
                    .iter()
                    .find(|(owner, _)| owner == id)
                    .map_or(LiveCheckState::Off, |(_, state)| state.clone()),
            }
        })
        .collect()
}

fn unique_labels(ids: &[&AccountId]) -> Vec<String> {
    let mut taken: Vec<(_, String)> = Vec::with_capacity(ids.len());
    for id in ids {
        let name = id
            .dir
            .file_name()
            .map(|name| name.to_string_lossy().trim_start_matches('.').to_owned())
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| "default".to_owned());
        let mut label = name.clone();
        let mut n = 2;
        while taken.contains(&(id.harness, label.clone())) {
            label = format!("{name}-{n}");
            n += 1;
        }
        taken.push((id.harness, label));
    }
    taken.into_iter().map(|(_, label)| label).collect()
}

fn order(kind: WindowKind) -> usize {
    WINDOW_ORDER
        .iter()
        .position(|known| *known == kind)
        .unwrap_or(WINDOW_ORDER.len())
}

fn length_ms(length_s: Option<u32>, kind: WindowKind) -> Option<u64> {
    let seconds = length_s.or(match kind {
        WindowKind::ClaudeFiveHour => Some(5 * 3600),
        WindowKind::ClaudeSevenDay
        | WindowKind::ClaudeSevenDayOpus
        | WindowKind::ClaudeSevenDaySonnet => Some(7 * 24 * 3600),
        _ => None,
    })?;
    Some(u64::from(seconds) * 1000)
}

fn reset_ms(reset: &ResetTime) -> Option<u64> {
    match reset {
        ResetTime::Reported { at } | ResetTime::Inferred { at } => Some(at.0),
        ResetTime::Unknown => None,
    }
}

fn source_rank(source: ReadingSource) -> u8 {
    match source {
        ReadingSource::ClaudeLiveCheck | ReadingSource::CodexLiveCheck => 2,
        ReadingSource::ClaudeConfigCache | ReadingSource::CodexSessionLog => 1,
        ReadingSource::Unknown => 0,
    }
}

fn window_state(kind: WindowKind, window: &WindowHistory, wall: UnixMillis) -> Option<UsageWindow> {
    let seen = window
        .readings
        .partition_point(|reading| reading.observed_at <= wall);
    let readings = &window.readings[..seen];
    let newest_at = readings.last()?.observed_at;
    let latest = readings
        .iter()
        .rev()
        .take_while(|reading| reading.observed_at == newest_at)
        .max_by_key(|reading| source_rank(reading.source))?;
    let len_ms = length_ms(window.length_s, kind);
    let start = period_start(readings);
    let period = &readings[start..];

    let mut reading = latest.clone();
    if reading.resets_at.as_ref().and_then(reset_ms).is_none() {
        reading.resets_at = carried_reset(period, reading.observed_at)
            .or_else(|| latest_possible_reset(readings, start, len_ms));
    }
    let reset_at = reading.resets_at.as_ref().and_then(reset_ms);
    let lapsed_at = lapses_at(&reading, len_ms);

    let state = match lapsed_at {
        Some(at) if at <= wall.0 => WindowState::Renewed {
            renewed_at: UnixMillis(at),
            last: reading,
        },
        _ => WindowState::Known {
            pace: pace(reset_at, len_ms, wall),
            forecast: forecast(period, &reading, reset_at, wall),
            reading,
        },
    };
    let history = match &state {
        WindowState::Known { reading, .. } => {
            let begin = period_begin(reading, len_ms).min(reading.observed_at);
            let from = period.partition_point(|reading| reading.observed_at < begin);
            points(&period[from..], len_ms)
        }
        WindowState::Renewed { .. } | WindowState::Unknown => Vec::new(),
    };
    Some(UsageWindow {
        kind,
        length_s: len_ms.map(|len| (len / 1000) as u32),
        state,
        history,
    })
}

pub(crate) fn window_begin(window: &UsageWindow) -> UnixMillis {
    match &window.state {
        WindowState::Known { reading, .. } => {
            period_begin(reading, length_ms(window.length_s, window.kind))
        }
        WindowState::Renewed { renewed_at, .. } => *renewed_at,
        WindowState::Unknown => UnixMillis(0),
    }
}

pub(crate) fn renewed_between(before: &UsageWindow, after: &UsageWindow) -> Option<UnixMillis> {
    let WindowState::Known { reading: old, .. } = &before.state else {
        return None;
    };
    if old.used.get() < RENEWAL_DROP {
        return None;
    }
    match &after.state {
        WindowState::Renewed { renewed_at, .. } => Some(*renewed_at),
        WindowState::Known { reading: new, .. } => {
            let len_ms = length_ms(before.length_s, before.kind);
            lapses_at(old, len_ms)
                .filter(|at| *at <= new.observed_at.0)
                .map(UnixMillis)
                .or_else(|| period_turned(old, new).then_some(new.observed_at))
        }
        WindowState::Unknown => None,
    }
}

fn lapses_at(reading: &Reading, len_ms: Option<u64>) -> Option<u64> {
    let reset = reading.resets_at.as_ref().and_then(reset_ms);
    reset.or_else(|| len_ms.map(|len| reading.observed_at.0 + len))
}

fn period_begin(reading: &Reading, len_ms: Option<u64>) -> UnixMillis {
    let Some(len) = len_ms else {
        return UnixMillis(0);
    };
    let end = reading.resets_at.as_ref().and_then(reset_ms);
    UnixMillis(end.unwrap_or(reading.observed_at.0).saturating_sub(len))
}

fn points(period: &[Reading], len_ms: Option<u64>) -> Vec<UsagePoint> {
    let mut points: Vec<UsagePoint> = thinned(period, len_ms)
        .map(|reading| UsagePoint {
            at: reading.observed_at,
            used: reading.used,
        })
        .collect();
    let excess = points.len().saturating_sub(UsageWindow::MAX_POINTS);
    points.drain(..excess);
    points
}

fn thinned(readings: &[Reading], len_ms: Option<u64>) -> impl Iterator<Item = &Reading> {
    let span_ms = len_ms.unwrap_or(2 * DEFAULT_LENGTH_MS);
    let slot_ms = span_ms / (UsageWindow::MAX_POINTS as u64 - 1) + 1;
    readings
        .chunk_by(move |a, b| a.observed_at.0 / slot_ms == b.observed_at.0 / slot_ms)
        .filter_map(<[Reading]>::last)
}

fn period_start(readings: &[Reading]) -> usize {
    readings
        .windows(2)
        .rposition(|pair| period_turned(&pair[0], &pair[1]))
        .map_or(0, |before| before + 1)
}

fn period_turned(old: &Reading, new: &Reading) -> bool {
    let reset_passed = old
        .resets_at
        .as_ref()
        .and_then(reset_ms)
        .is_some_and(|at| at <= new.observed_at.0);
    reset_passed || new.used.get() + RENEWAL_DROP < old.used.get()
}

fn carried_reset(period: &[Reading], observed_at: UnixMillis) -> Option<ResetTime> {
    period.iter().rev().find_map(|reading| {
        let reset = reading.resets_at.as_ref()?;
        (reset_ms(reset)? > observed_at.0).then(|| reset.clone())
    })
}

fn latest_possible_reset(
    readings: &[Reading],
    start: usize,
    len_ms: Option<u64>,
) -> Option<ResetTime> {
    if start == 0 {
        return None;
    }
    let first = readings.get(start)?;
    Some(ResetTime::Inferred {
        at: UnixMillis(first.observed_at.0 + len_ms?),
    })
}

fn pace(reset_at: Option<u64>, len_ms: Option<u64>, wall: UnixMillis) -> Option<Pace> {
    let len = len_ms.filter(|len| *len > 0)?;
    let start = reset_at?.checked_sub(len)?;
    Some(Pace {
        elapsed: Percent::from_ratio(wall.0.saturating_sub(start).min(len), len),
    })
}

fn forecast(
    period: &[Reading],
    latest: &Reading,
    reset_at: Option<u64>,
    wall: UnixMillis,
) -> Option<Forecast> {
    let since = wall.0.saturating_sub(BURN_SPAN_MS);
    let base = period
        .iter()
        .find(|reading| reading.observed_at.0 >= since)?;
    let span_ms = latest.observed_at.0.checked_sub(base.observed_at.0)?;
    if span_ms < MIN_BURN_SPAN_MS {
        return None;
    }
    let hours = span_ms as f32 / HOUR_MS as f32;
    let burn_per_hour = ((latest.used.get() - base.used.get()) / hours).max(0.0);
    let left = 100.0 - latest.used.get();

    let outcome = if left <= 0.0 {
        ForecastOutcome::RunsOutAt {
            at: latest.observed_at,
        }
    } else if burn_per_hour <= 0.0 {
        ForecastOutcome::LastsUntilReset
    } else {
        let runs_out = latest.observed_at.0 + (left / burn_per_hour * HOUR_MS as f32) as u64;
        if reset_at.is_some_and(|reset| runs_out >= reset) {
            ForecastOutcome::LastsUntilReset
        } else {
            ForecastOutcome::RunsOutAt {
                at: UnixMillis(runs_out),
            }
        }
    };
    Some(Forecast {
        burn_per_hour,
        outcome,
    })
}

use std::collections::{BTreeMap, VecDeque};

use pitwall_core::Snapshot;
use pitwall_core::snapshot::{Power, ProcKey};
use pitwall_core::units::{Percent, UnixMillis};

use super::screens;

const REACH_MS: u64 = 5 * 60_000;
const GAP: u64 = 6;

#[derive(Default)]
pub struct Series(VecDeque<(UnixMillis, f32)>);

impl Series {
    pub fn push(&mut self, at: UnixMillis, value: f32) {
        if let Some((last, _)) = self.0.back() {
            if *last == at {
                return;
            }
            if *last > at {
                self.0.clear();
            }
        }
        self.0.push_back((at, value));
        while self.span_ms() > REACH_MS {
            self.0.pop_front();
        }
    }

    pub fn values(&self) -> impl Iterator<Item = f32> + '_ {
        self.0.iter().map(|(_, value)| *value)
    }

    pub fn span_ms(&self) -> u64 {
        match (self.0.front(), self.0.back()) {
            (Some((first, _)), Some((last, _))) => last.0 - first.0,
            _ => 0,
        }
    }

    pub fn mean_of_last(&self, ms: u64) -> Option<f32> {
        let newest = self.0.back()?.0.0;
        let recent = self.0.iter().rev();
        let recent = recent.take_while(|(at, _)| newest - at.0 <= ms);
        let (sum, count) = recent.fold((0.0, 0.0), |(sum, count), (_, v)| (sum + v, count + 1.0));
        Some(sum / count)
    }

    pub fn points(&self, count: u16) -> Vec<Option<f32>> {
        let (Some((first, _)), true) = (self.0.front(), count > 1 && self.0.len() > 1) else {
            return self.values().last().into_iter().map(Some).collect();
        };
        let step = self.span_ms() as f64 / f64::from(count - 1);
        let mut readings = self.0.iter().enumerate().peekable();
        let mut before = None;
        (0..count)
            .map(|i| {
                let offset = |at: UnixMillis| (at.0 - first.0) as f64;
                let middle = step * f64::from(i);
                let (mut sum, mut seen) = (0.0, 0.0);
                while let Some((_, (at, value))) =
                    readings.next_if(|(_, (at, _))| offset(*at) <= middle + step / 2.0)
                {
                    (sum, seen) = (sum + value, seen + 1.0);
                    before = Some((offset(*at), *value));
                }
                if seen > 0.0 {
                    return Some(sum / seen);
                }
                let ((from, a), (next, (to, b))) = (before?, readings.peek()?);
                let share = (middle - from) / (offset(*to) - from);
                (!self.is_gap(next - 1)).then(|| a + (b - a) * share as f32)
            })
            .collect()
    }

    fn is_gap(&self, at: usize) -> bool {
        let wait = |at: usize| self.0[at + 1].0.0 - self.0[at].0.0;
        let before = (at.saturating_sub(3)..at).map(wait).min();
        let after = (at + 1..self.0.len() - 1).take(3).map(wait).min();
        before
            .max(after)
            .is_some_and(|usual| wait(at) > GAP * usual)
    }
}

#[derive(Default)]
pub struct SessionHistory {
    pub cpu: Series,
    pub memory: Series,
}

pub fn watts_drawn(power: &Power) -> Option<f32> {
    let parts = [power.cpu, power.gpu, power.ane, power.ram];
    let parts = parts.into_iter().flatten().map(|watts| watts.0);
    let whole = power.system.or(power.package).map(|watts| watts.0);
    whole.or_else(|| parts.reduce(|sum, watts| sum + watts))
}

#[derive(Default)]
pub struct History {
    pub cpu: Series,
    pub power: Series,
    pub heat: Series,
    pub memory: Series,
    pub graphics: Series,
    pub sessions: BTreeMap<ProcKey, SessionHistory>,
}

impl History {
    pub fn push(&mut self, snapshot: &Snapshot) {
        let system = &snapshot.system;
        if let Some(cpu) = &system.cpu {
            self.cpu.push(cpu.at, cpu.usage.get());
        }
        if let Some(memory) = &system.memory {
            let used = Percent::from_ratio(memory.used.0, memory.total.0);
            self.memory.push(memory.at, used.get());
        }
        if let Some(power) = &system.power
            && let Some(watts) = watts_drawn(power)
        {
            self.power.push(power.at, watts);
        }
        if let Some(thermal) = &system.thermal
            && let Some(heat) = thermal.cpu.or(thermal.gpu)
        {
            self.heat.push(thermal.at, heat.0);
        }
        if let Some(gpu) = system.gpus.first() {
            self.graphics.push(gpu.at, gpu.usage.get());
        }
        self.push_sessions(snapshot);
    }

    fn push_sessions(&mut self, snapshot: &Snapshot) {
        self.sessions
            .retain(|agent, _| snapshot.sessions.iter().any(|s| s.agent == *agent));
        let Some(at) = snapshot.processes.at else {
            return;
        };
        for session in snapshot.sessions.iter() {
            let (cpu, memory) = screens::load(snapshot, session);
            let past = self.sessions.entry(session.agent).or_default();
            past.cpu.push(at, cpu.0);
            past.memory.push(at, memory.0 as f32);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::tui::screens::testing::fixture;

    fn series(readings: &[(u64, f32)]) -> Series {
        let mut series = Series::default();
        for (at, value) in readings {
            series.push(UnixMillis(*at), *value);
        }
        series
    }

    fn values(series: &Series) -> Vec<f32> {
        series.values().collect()
    }

    #[test]
    fn a_reading_seen_twice_counts_once_and_old_ones_leave_after_five_minutes() {
        let mut cpu = series(&[(1_000, 5.0), (1_000, 5.0), (3_000, 7.0)]);
        assert_eq!((values(&cpu), cpu.span_ms()), (vec![5.0, 7.0], 2_000));
        cpu.push(UnixMillis(302_000), 9.0);
        assert_eq!((values(&cpu), cpu.span_ms()), (vec![7.0, 9.0], 299_000));
    }

    #[test]
    fn a_clock_set_back_starts_the_series_again() {
        let mut cpu = series(&[(900_000, 5.0), (901_000, 6.0)]);
        cpu.push(UnixMillis(1_000), 7.0);
        cpu.push(UnixMillis(2_000), 8.0);
        assert_eq!((values(&cpu), cpu.span_ms()), (vec![7.0, 8.0], 1_000));
    }

    #[test]
    fn points_follow_time_and_not_the_number_of_readings() {
        let uneven = series(&[(0, 0.0), (1_000, 10.0), (4_000, 40.0)]);
        assert_eq!(uneven.points(5), [0.0, 10.0, 20.0, 30.0, 40.0].map(Some));
        let busy = series(&[(0, 10.0), (1_000, 30.0), (3_000, 60.0), (4_000, 80.0)]);
        assert_eq!(
            busy.points(2),
            [20.0, 70.0].map(Some),
            "each point is a mean"
        );
    }

    #[test]
    fn a_series_too_short_for_a_line_gives_its_one_value_or_none() {
        assert!(Series::default().points(10).is_empty());
        assert_eq!(series(&[(5, 42.0)]).points(10), [Some(42.0)]);
        assert_eq!(series(&[(5, 42.0), (6, 43.0)]).points(1), [Some(43.0)]);
    }

    #[test]
    fn the_newest_mean_leaves_older_readings_out() {
        let cpu = series(&[(0, 100.0), (20_000, 10.0), (25_000, 20.0)]);
        assert_eq!(cpu.mean_of_last(10_000), Some(15.0));
        assert_eq!(Series::default().mean_of_last(10_000), None);
    }

    #[test]
    fn a_session_is_remembered_until_it_is_gone() {
        let mut snapshot = fixture();
        let agent = snapshot.sessions[0].agent;
        let mut history = History::default();
        history.push(&snapshot);
        let past = &history.sessions[&agent];
        assert_eq!(values(&past.cpu), [0.875], "the agent and what it started");
        assert_eq!(values(&history.heat), [61.5]);
        assert_eq!(values(&history.graphics), [18.5]);
        Arc::make_mut(&mut snapshot.sessions).remove(0);
        history.push(&snapshot);
        assert!(!history.sessions.contains_key(&agent));
    }
}

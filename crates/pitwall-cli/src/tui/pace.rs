use std::time::{Duration, Instant};

use pitwall_core::Snapshot;
use pitwall_core::snapshot::{Activity, ProcKey, SessionState, WaitReason};

const HOLD: Duration = Duration::from_millis(1100);
const ATTENTIVE: Duration = Duration::from_secs(2);

#[derive(Default)]
pub struct Pace {
    touched: Option<Instant>,
    due: Option<Instant>,
}

impl Pace {
    pub fn touched(&mut self, now: Instant) {
        self.touched = Some(now);
    }

    pub fn drawn(&mut self) {
        self.due = None;
    }

    pub fn news(&mut self, old: Option<&Snapshot>, new: &Snapshot, now: Instant) {
        let attentive = self.touched.is_some_and(|at| now < at + ATTENTIVE);
        let at_once = attentive || old.is_none_or(|old| matters(old, new));
        let due = if at_once { now } else { now + HOLD };
        self.due = Some(self.due.map_or(due, |before| before.min(due)));
    }

    pub fn is_due(&self, now: Instant) -> bool {
        self.due.is_some_and(|due| due <= now)
    }

    pub fn wait(&self, now: Instant) -> Option<Duration> {
        self.due.map(|due| due.saturating_duration_since(now))
    }
}

fn matters(old: &Snapshot, new: &Snapshot) -> bool {
    let beat = |snapshot: &Snapshot| snapshot.system.cpu.as_ref().map(|cpu| cpu.at);
    beat(new).is_none()
        || beat(old) != beat(new)
        || !doing(old).eq(doing(new))
        || old.events.last() != new.events.last()
}

fn doing(snapshot: &Snapshot) -> impl Iterator<Item = (ProcKey, u8, Option<WaitReason>)> {
    snapshot.sessions.iter().map(|session| {
        let (kind, reason) = match &session.state {
            SessionState::Live { activity } => match activity {
                Activity::Working { .. } => (0, None),
                Activity::Waiting { reason, .. } => (1, Some(*reason)),
                Activity::Unknown => (2, None),
            },
            SessionState::Ended { .. } => (3, None),
            SessionState::Unknown => (4, None),
        };
        (session.agent, kind, reason)
    })
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use pitwall_core::units::UnixMillis;

    use super::*;
    use crate::tui::screens::testing::fixture;

    const TENTH: Duration = Duration::from_millis(100);

    fn wait(change: impl FnOnce(&mut Snapshot)) -> Duration {
        let (old, mut new) = (fixture(), fixture());
        change(&mut new);
        let (mut pace, now) = (Pace::default(), Instant::now());
        pace.news(Some(&old), &new, now);
        pace.wait(now).unwrap()
    }

    #[test]
    fn small_news_waits_and_anything_that_matters_does_not() {
        assert_eq!(wait(|new| new.system.power = None), HOLD);
        assert_eq!(wait(|new| new.pitwall.uptime_ms += 1), HOLD);
        let beat = |new: &mut Snapshot| new.system.cpu.as_mut().unwrap().at.0 += 1000;
        assert_eq!(wait(beat), Duration::ZERO);
        assert_eq!(wait(|new| new.system.cpu = None), Duration::ZERO);
        assert_eq!(wait(|new| new.events = Arc::default()), Duration::ZERO);
        let ended = SessionState::Ended {
            ended_at: UnixMillis(1),
        };
        let state = |state: SessionState| {
            wait(|new| Arc::make_mut(&mut new.sessions)[0].state = state.clone())
        };
        assert_eq!(state(ended), Duration::ZERO);
        let gone = |new: &mut Snapshot| drop(Arc::make_mut(&mut new.sessions).pop());
        assert_eq!(wait(gone), Duration::ZERO);
    }

    #[test]
    fn small_news_is_drawn_with_the_next_reading_and_never_put_off() {
        let (same, mut pace, start) = (fixture(), Pace::default(), Instant::now());
        assert_eq!(pace.wait(start), None);
        for step in 0..11 {
            assert!(!pace.is_due(start + TENTH * step), "{step}");
            pace.news(Some(&same), &same, start + TENTH * step);
        }
        assert!(pace.is_due(start + HOLD));
        pace.drawn();
        assert_eq!(pace.wait(start), None);
        pace.news(Some(&same), &same, start);
        pace.news(None, &same, start + TENTH);
        assert!(pace.is_due(start + TENTH));
    }

    #[test]
    fn for_a_moment_after_a_key_every_snapshot_is_drawn_at_once() {
        let (same, mut pace, start) = (fixture(), Pace::default(), Instant::now());
        pace.touched(start);
        for (after, due) in [(TENTH, true), (ATTENTIVE, false)] {
            pace.news(Some(&same), &same, start + after);
            assert_eq!(pace.is_due(start + after), due);
            pace.drawn();
        }
    }
}

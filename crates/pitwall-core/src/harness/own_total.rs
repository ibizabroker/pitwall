use serde::{Deserialize, Serialize};

use crate::collector::{OwnCost, OwnToday};
use crate::harness::day::RecentUsage;
use crate::harness::split::{ModelUse, Prompt, Split};
use crate::snapshot::TokenTotals;
use crate::units::{UnixMillis, Usd};

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct OwnTotal {
    marks: Vec<Mark>,
    since: Split,
    began_after: bool,
    resumed_at: Option<UnixMillis>,
    last_at: Option<UnixMillis>,
    odd: bool,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug)]
struct Mark {
    usd: Usd,
    start: u64,
    at: UnixMillis,
}

#[derive(Deserialize)]
pub struct CostState {
    #[serde(rename = "totalCostUSD")]
    usd: f64,
    #[serde(rename = "startTime")]
    start: u64,
    #[serde(rename = "hasUnknownModelCost")]
    unknown: bool,
}

impl OwnTotal {
    pub fn seen(&mut self, at: UnixMillis) {
        self.last_at = Some(at);
        if !self.marks.is_empty() {
            self.resumed_at.get_or_insert(at);
        }
    }

    pub fn used(&mut self, model: &str, previous: TokenTotals, usage: TokenTotals) {
        if self.marks.is_empty() {
            return;
        }
        let none = TokenTotals::default();
        self.began_after |= previous == none;
        let prompt = Prompt::of(&usage);
        if self.began_after {
            self.since
                .replace(model, Prompt::of(&previous), previous, none);
            self.since.replace(model, prompt, none, usage);
        } else {
            let grown = usage.saturating_sub(previous);
            self.since.replace(model, prompt, none, grown);
        }
    }

    pub fn mark(&mut self, state: Option<CostState>) {
        let known = state.filter(|state| state.usd >= 0.0 && !state.unknown);
        let (Some(CostState { usd, start, .. }), Some(at)) = (known, self.last_at) else {
            self.odd = true;
            return;
        };
        let mark = Mark {
            usd: Usd((usd * 1e6).round() as u64),
            start,
            at,
        };
        if self.marks.last().is_some_and(|last| last.usd == mark.usd) && !self.since.is_empty() {
            return;
        }
        let follows = |last: &Mark| last.start == start && last.usd <= mark.usd;
        self.odd |= !self.marks.last().is_none_or(follows);
        self.marks.push(mark);
        self.since = Split::default();
        self.began_after = false;
        self.resumed_at = None;
    }

    pub fn start(&self) -> Option<u64> {
        self.marks.last().map(|mark| mark.start)
    }

    pub fn resumed_at(&self) -> Option<UnixMillis> {
        self.resumed_at
    }

    pub fn forget_before(&mut self, at: UnixMillis) {
        let old = self.marks.partition_point(|mark| mark.at < at);
        let keep_last = self.marks.len().saturating_sub(1);
        self.marks.drain(..old.min(keep_last));
    }

    pub fn cost<'a>(
        &self,
        recent: &RecentUsage,
        subagents: impl Iterator<Item = Subagent<'a>> + Clone,
        midnight: UnixMillis,
    ) -> Option<OwnCost> {
        let last = self.marks.last().filter(|_| !self.odd)?;
        let mut since = self.since.clone();
        if let Some(resumed) = self.resumed_at {
            for subagent in subagents.clone() {
                if subagent.began.is_some_and(|at| at >= resumed) {
                    since.add(subagent.all);
                } else {
                    since.add(&subagent.recent.after(resumed)?);
                }
            }
        }
        let today = self.marks.iter().find(|mark| mark.at >= midnight);
        let today = today.and_then(|first| {
            let mut shown = recent.around(first.at)?;
            for subagent in subagents {
                shown.add(&subagent.recent.around(first.at)?);
            }
            Some(OwnToday {
                grown: Usd(last.usd.0 - first.usd.0),
                shown: listed(shown),
            })
        });
        Some(OwnCost {
            usd: last.usd,
            since: listed(since),
            today,
        })
    }
}

#[derive(Clone, Copy)]
pub struct Subagent<'a> {
    pub began: Option<UnixMillis>,
    pub all: &'a Split,
    pub recent: &'a RecentUsage,
}

fn listed(split: Split) -> Vec<ModelUse> {
    split.summing_to(TokenTotals::default(), None)
}

#[cfg(test)]
mod tests {
    use super::*;

    const QUARTER: u64 = 900_000;

    fn state(usd: f64, start: u64) -> Option<CostState> {
        Some(CostState {
            usd,
            start,
            unknown: false,
        })
    }

    fn input(input: u64) -> TokenTotals {
        TokenTotals {
            input,
            ..TokenTotals::default()
        }
    }

    #[derive(Default)]
    struct File {
        began: Option<UnixMillis>,
        all: Split,
        recent: RecentUsage,
        own: OwnTotal,
    }

    impl File {
        fn uses(&mut self, quarter: u64, tokens: u64) {
            let (at, none) = (UnixMillis(quarter * QUARTER), TokenTotals::default());
            self.began.get_or_insert(at);
            self.own.seen(at);
            self.own.used("m", none, input(tokens));
            self.all.replace("m", Prompt::Short, none, input(tokens));
            let used = input(tokens);
            self.recent
                .replace(Some(at), Some("m"), Prompt::Short, none, used);
        }

        fn cost(&self, subagents: &[File], midnight: u64) -> Option<OwnCost> {
            let files = subagents.iter().map(|file| Subagent {
                began: file.began,
                all: &file.all,
                recent: &file.recent,
            });
            let midnight = UnixMillis(midnight * QUARTER);
            self.own.cost(&self.recent, files, midnight)
        }

        fn later(&self, subagents: &[File]) -> u64 {
            tokens(&self.cost(subagents, 0).unwrap().since)
        }
    }

    fn tokens(split: &[ModelUse]) -> u64 {
        split.iter().map(|used| used.tokens.input).sum()
    }

    fn closed_twice() -> File {
        let mut file = File::default();
        for (quarter, usd) in [(1, 1.5), (3, 2.25)] {
            file.uses(quarter, 100);
            file.own.mark(state(usd, 7));
        }
        file
    }

    #[test]
    fn only_use_after_the_newest_total_is_added_to_it() {
        let mut spanning = File::default();
        spanning.uses(2, 1);
        spanning.uses(5, 10);
        let mut newer = File::default();
        newer.uses(5, 1000);
        let subagents = [spanning, newer];

        let mut main = closed_twice();
        assert_eq!(main.cost(&[], 0).unwrap().usd, Usd(2_250_000));
        assert_eq!(main.later(&subagents), 0, "it has not gone on");
        main.uses(4, 100_000);
        assert_eq!(main.later(&subagents), 101_010);
    }

    #[test]
    fn subagent_use_without_a_time_leaves_the_total_out() {
        let mut spanning = File::default();
        spanning.uses(2, 1);
        let none = TokenTotals::default();
        spanning
            .recent
            .replace(None, Some("m"), Prompt::Short, none, input(5));
        let mut main = closed_twice();
        assert!(main.cost(&[], 9).is_some());
        main.uses(4, 1);
        assert_eq!(main.cost(&[spanning], 9), None);
    }

    #[test]
    fn a_message_on_both_sides_of_a_total_adds_only_its_growth() {
        let mut main = closed_twice();
        main.own.used("m", input(100), input(100));
        assert_eq!(main.later(&[]), 0);
        main.own.used("m", input(100), input(120));
        main.own.used("m", input(120), input(125));
        assert_eq!(main.later(&[]), 25);
    }

    #[test]
    fn an_old_total_written_again_does_not_hide_later_use() {
        let mut main = closed_twice();
        main.uses(4, 5);
        main.own.mark(state(2.25, 7));
        assert_eq!(main.later(&[]), 5);
        main.own.mark(state(2.5, 7));
        assert_eq!(main.later(&[]), 0);
    }

    #[test]
    fn today_is_known_from_the_first_total_of_the_day() {
        let mut main = closed_twice();
        let today = |file: &File, midnight| {
            let today = file.cost(&[], midnight).unwrap().today?;
            Some((today.grown.0, tokens(&today.shown)))
        };
        assert_eq!(today(&main, 1), Some((750_000, 200)));
        assert_eq!(today(&main, 2), Some((0, 100)));
        assert_eq!(today(&main, 4), None);
        main.own.forget_before(UnixMillis(9 * QUARTER));
        assert_eq!(main.cost(&[], 0).unwrap().usd, Usd(2_250_000));
    }

    #[test]
    fn a_total_that_makes_no_sense_is_never_used() {
        let unknown = Some(CostState {
            usd: 3.0,
            start: 7,
            unknown: true,
        });
        for odd in [None, unknown, state(1.0, 7), state(3.0, 8), state(-1.0, 7)] {
            let mut main = closed_twice();
            main.own.mark(odd);
            main.own.mark(state(9.0, 7));
            assert_eq!(main.cost(&[], 0), None);
        }
    }
}

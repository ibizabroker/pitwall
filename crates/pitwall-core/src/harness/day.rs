use std::mem::MaybeUninit;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::harness::split::Split;
use crate::prices::Prompt;
use crate::snapshot::TokenTotals;
use crate::units::UnixMillis;

const SLICE_MS: u64 = 15 * 60 * 1000;
const LONGEST_DAY_SLICES: u64 = 26 * 4;

pub fn local_midnight(at: UnixMillis) -> UnixMillis {
    refresh_time_zone();
    let today = local_date(at);
    let mut inside = at.0 / SLICE_MS;
    let mut before = inside.saturating_sub(LONGEST_DAY_SLICES);
    while inside - before > 1 {
        let middle = before + (inside - before) / 2;
        if local_date(UnixMillis(middle * SLICE_MS)) == today {
            inside = middle;
        } else {
            before = middle;
        }
    }
    UnixMillis(inside * SLICE_MS)
}

fn refresh_time_zone() {
    unsafe { libc::tzset() }
}

fn local_date(at: UnixMillis) -> Option<(i32, i32)> {
    let seconds = libc::time_t::try_from(at.0 / 1000).ok()?;
    let mut parts = MaybeUninit::<libc::tm>::uninit();
    let parts = unsafe {
        if libc::localtime_r(&seconds, parts.as_mut_ptr()).is_null() {
            return None;
        }
        parts.assume_init()
    };
    Some((parts.tm_year, parts.tm_yday))
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct RecentUsage {
    slices: Vec<Slice>,
    undated: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
struct Slice {
    start: u64,
    model: Option<Arc<str>>,
    prompt: Prompt,
    tokens: TokenTotals,
}

impl RecentUsage {
    pub fn replace(
        &mut self,
        at: Option<UnixMillis>,
        model: Option<&str>,
        prompt: Prompt,
        previous: TokenTotals,
        tokens: TokenTotals,
    ) {
        let Some(at) = at else {
            self.undated |= previous != tokens;
            return;
        };
        let start = at.0 - at.0 % SLICE_MS;
        let known = self.slices.iter_mut().rev().find(|slice| {
            slice.start == start && slice.model.as_deref() == model && slice.prompt == prompt
        });
        match known {
            Some(slice) => {
                slice.tokens = slice.tokens.saturating_sub(previous).saturating_add(tokens);
            }
            None => {
                let named = self.slices.iter().find(|s| s.model.as_deref() == model);
                let model = match named {
                    Some(slice) => slice.model.clone(),
                    None => model.map(Arc::from),
                };
                self.slices.reserve_exact(1);
                self.slices.push(Slice {
                    start,
                    model,
                    prompt,
                    tokens,
                });
            }
        }
    }

    pub fn forget_before(&mut self, at: UnixMillis) {
        self.slices.retain(|slice| slice.start + SLICE_MS > at.0);
        self.slices.shrink_to(self.slices.len() * 2);
    }

    pub fn around(&self, at: UnixMillis) -> Option<Split> {
        self.split_since(UnixMillis(at.0 - at.0 % SLICE_MS))
    }

    pub fn after(&self, at: UnixMillis) -> Option<Split> {
        self.split_since(UnixMillis(at.0.next_multiple_of(SLICE_MS)))
    }

    fn split_since(&self, at: UnixMillis) -> Option<Split> {
        let mut split = Split::default();
        for (model, prompt, used) in self.since(at)? {
            if let Some(model) = model {
                split.replace(model, prompt, TokenTotals::default(), used);
            }
        }
        Some(split)
    }

    pub fn since(
        &self,
        midnight: UnixMillis,
    ) -> Option<impl Iterator<Item = (Option<&str>, Prompt, TokenTotals)>> {
        let slices = self.slices.iter().filter(move |s| s.start >= midnight.0);
        (!self.undated).then(|| slices.map(|s| (s.model.as_deref(), s.prompt, s.tokens)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOUR: u64 = 3_600_000;

    fn input(tokens: u64) -> TokenTotals {
        TokenTotals {
            input: tokens,
            ..TokenTotals::default()
        }
    }

    fn total_since(usage: &RecentUsage, midnight: u64) -> Option<u64> {
        let slices = usage.since(UnixMillis(midnight))?;
        Some(slices.map(|(_, _, tokens)| tokens.input).sum())
    }

    #[test]
    fn one_history_answers_for_any_midnight() {
        let mut usage = RecentUsage::default();
        let none = TokenTotals::default();
        for (hour, tokens) in [(23, 1), (24, 10), (30, 100), (48, 1000)] {
            usage.replace(
                Some(UnixMillis(hour * HOUR)),
                Some("m"),
                Prompt::Short,
                none,
                input(tokens),
            );
        }
        usage.replace(
            Some(UnixMillis(24 * HOUR - 1)),
            Some("m"),
            Prompt::Short,
            none,
            input(5),
        );

        assert_eq!(total_since(&usage, 24 * HOUR), Some(1110));
        assert_eq!(total_since(&usage, 48 * HOUR), Some(1000));
        assert_eq!(total_since(&usage, 23 * HOUR), Some(1116), "moved west");
        assert_eq!(total_since(&usage, 72 * HOUR), Some(0));
    }

    #[test]
    fn use_close_to_a_moment_is_in_around_and_not_in_after() {
        let mut usage = RecentUsage::default();
        let minute = |minutes: u64| UnixMillis(minutes * 60_000);
        for (at, tokens) in [(5, 1), (12, 10), (20, 100)] {
            let used = input(tokens);
            let none = TokenTotals::default();
            usage.replace(Some(minute(at)), Some("m"), Prompt::Short, none, used);
        }
        let total = |split: Option<Split>| -> u64 {
            let used = split.unwrap().summing_to(TokenTotals::default(), None);
            used.iter().map(|used| used.tokens.input).sum()
        };
        assert_eq!(total(usage.around(minute(10))), 111);
        assert_eq!(total(usage.after(minute(10))), 100);
    }

    #[test]
    fn use_without_a_time_makes_every_day_unknown() {
        let mut usage = RecentUsage::default();
        usage.replace(
            None,
            None,
            Prompt::Short,
            TokenTotals::default(),
            TokenTotals::default(),
        );
        assert_eq!(total_since(&usage, 0), Some(0), "nothing was used");

        usage.replace(None, None, Prompt::Short, TokenTotals::default(), input(1));
        assert_eq!(total_since(&usage, 0), None);
    }

    #[test]
    fn forgetting_drops_only_slices_that_ended_before() {
        let mut usage = RecentUsage::default();
        for at in [HOUR, 2 * HOUR] {
            usage.replace(
                Some(UnixMillis(at)),
                None,
                Prompt::Short,
                TokenTotals::default(),
                input(1),
            );
        }
        usage.forget_before(UnixMillis(2 * HOUR + 1));

        assert_eq!(total_since(&usage, 0), Some(1));
    }
}

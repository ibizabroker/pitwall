use std::collections::HashMap;

use serde::Deserialize;

pub use crate::harness::split::Prompt;
use crate::snapshot::TokenTotals;
use crate::units::Usd;

#[derive(Deserialize, Clone, Copy, Debug, PartialEq)]
struct Rates {
    input: f64,
    output: f64,
    cache_read: Option<f64>,
    cache_write: Option<f64>,
    cache_write_1h: Option<f64>,
}

#[derive(Deserialize, Clone, Copy, Debug, PartialEq)]
struct ModelPrice {
    #[serde(flatten)]
    rates: Rates,
    long: Option<LongPrice>,
}

#[derive(Deserialize, Clone, Copy, Debug, PartialEq)]
struct LongPrice {
    over: u64,
    #[serde(flatten)]
    rates: Rates,
}

pub struct Prices {
    models: HashMap<String, ModelPrice>,
}

impl Prices {
    pub fn bundled() -> Self {
        Self::parse(include_str!("prices.json")).expect("the bundled price table is valid JSON")
    }

    fn parse(json: &str) -> serde_json::Result<Self> {
        Ok(Self {
            models: serde_json::from_str(json)?,
        })
    }

    pub fn cost(&self, model: &str, prompt: Prompt, tokens: &TokenTotals) -> Option<Usd> {
        let listed = self.lookup(model)?;
        let long = listed.long.filter(|long| prompt.longer_than() >= long.over);
        let price = long.map_or(listed.rates, |long| long.rates);
        let cache_write = price.cache_write.unwrap_or(price.input);
        let for_an_hour = tokens.cache_write_1h.min(tokens.cache_write);
        let micros = tokens.input as f64 * price.input
            + tokens.output as f64 * price.output
            + tokens.cache_read as f64 * price.cache_read.unwrap_or(price.input)
            + (tokens.cache_write - for_an_hour) as f64 * cache_write
            + for_an_hour as f64 * price.cache_write_1h.unwrap_or(cache_write);
        Some(Usd(micros.round() as u64))
    }

    fn lookup(&self, model: &str) -> Option<&ModelPrice> {
        let model = model.trim().to_ascii_lowercase();
        let model = model.split('[').next().unwrap_or_default();
        let (provider, bare) = match model.split_once('/') {
            Some((provider, bare)) => (Some(provider), bare),
            None => (None, model),
        };
        let mut candidates = Vec::new();
        if let Some(provider) = provider {
            candidates.push(format!("{}/{bare}", provider.replace('-', "_")));
        }
        candidates.push(bare.to_owned());
        if let Some(undated) = strip_date(bare) {
            candidates.push(undated.to_owned());
        }
        candidates
            .iter()
            .find_map(|candidate| self.models.get(candidate))
    }
}

fn strip_date(model: &str) -> Option<&str> {
    let compact = |tail: &str| tail.len() == 8 && tail.bytes().all(|b| b.is_ascii_digit());
    if let Some((head, tail)) = model.rsplit_once('-')
        && compact(tail)
    {
        return Some(head);
    }
    let head = model.len().checked_sub(11).filter(|&head| head > 0)?;
    let dashed = model.as_bytes()[head..]
        .iter()
        .enumerate()
        .all(|(i, b)| match i {
            0 | 5 | 8 => *b == b'-',
            _ => b.is_ascii_digit(),
        });
    dashed.then(|| &model[..head])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tokens(input: u64, output: u64, cache_read: u64, cache_write: u64) -> TokenTotals {
        TokenTotals {
            input,
            output,
            cache_read,
            cache_write,
            cache_write_1h: 0,
        }
    }

    fn table() -> Prices {
        Prices::parse(
            r#"{
              "claude-sonnet-4-5": {"input": 3.0, "output": 15.0, "cache_read": 0.3, "cache_write": 3.75},
              "gpt-5": {"input": 1.25, "output": 10.0, "cache_read": 0.125},
              "opencode_go/glm-5.3": {"input": 1.4, "output": 4.4},
              "glm-5.3": {"input": 9.0, "output": 9.0}
            }"#,
        )
        .unwrap()
    }

    #[test]
    fn cost_adds_every_token_kind_at_its_own_price() {
        let cases = [
            ("claude-sonnet-4-5", tokens(1_000_000, 0, 0, 0), 3_000_000),
            ("claude-sonnet-4-5", tokens(0, 1_000_000, 0, 0), 15_000_000),
            ("claude-sonnet-4-5", tokens(0, 0, 1_000_000, 0), 300_000),
            ("claude-sonnet-4-5", tokens(0, 0, 0, 1_000_000), 3_750_000),
            (
                "claude-sonnet-4-5",
                tokens(1_000, 2_000, 30_000, 4_000),
                57_000,
            ),
            ("gpt-5", tokens(10, 0, 0, 0), 13),
            ("gpt-5", tokens(0, 0, 0, 100), 125),
            ("claude-sonnet-4-5", tokens(0, 0, 0, 0), 0),
        ];
        let prices = table();
        for (model, tokens, micros) in cases {
            assert_eq!(
                prices.cost(model, Prompt::Short, &tokens),
                Some(Usd(micros)),
                "{model} {tokens:?}"
            );
        }
    }

    #[test]
    fn a_cache_write_kept_for_an_hour_has_its_own_price() {
        let mixed = TokenTotals {
            cache_write_1h: 1_000_000,
            ..tokens(0, 0, 0, 3_000_000)
        };
        let prices = Prices::bundled();
        let cases = [
            ("claude-opus-5-6", 2 * 5_000_000 + 8_000_000),
            ("claude-haiku-5-5", 2 * 125_000 + 200_000),
            ("gpt-5.6-sol", 3 * 6_250_000),
        ];
        for (model, micros) in cases {
            assert_eq!(
                prices.cost(model, Prompt::Short, &mixed),
                Some(Usd(micros)),
                "{model}"
            );
        }
    }

    #[test]
    fn a_long_prompt_raises_the_price_of_the_whole_request() {
        let request = |prompt: u64| tokens(1_000, 1_000_000, prompt - 1_000, 0);
        let prices = Prices::bundled();
        let cases = [
            ("claude-haiku-5-5", 100_000, 500_000 + 100 + 990),
            ("claude-haiku-5-5", 100_001, 2_500_000 + 500 + 4_950),
            ("claude-opus-5-6", 900_000, 20_000_000 + 4_000 + 179_800),
            ("gpt-6-luna", 272_000, 500_000 + 100 + 2_710),
            ("gpt-6-luna", 272_001, 750_000 + 200 + 5_420),
            ("gpt-5.6", 272_001, 45_000_000 + 10_000 + 271_001),
        ];
        for (model, prompt, micros) in cases {
            let used = request(prompt);
            let cost = prices.cost(model, Prompt::of(&used), &used);
            assert_eq!(cost, Some(Usd(micros)), "{model} {prompt}");
        }
    }

    #[test]
    fn every_long_price_starts_at_a_length_that_is_counted() {
        for (model, price) in Prices::bundled().models {
            let Some(long) = price.long else { continue };
            let steps = [Prompt::Over100K, Prompt::Over272K].map(Prompt::longer_than);
            assert!(steps.contains(&long.over), "{model}");
        }
    }

    #[test]
    fn lookup_accepts_the_names_harnesses_use() {
        let one_million_in = tokens(1_000_000, 0, 0, 0);
        let cases = [
            ("claude-sonnet-4-5", Some(3_000_000)),
            ("claude-sonnet-4-5-20250929", Some(3_000_000)),
            ("claude-sonnet-4-5[1m]", Some(3_000_000)),
            ("Claude-Sonnet-4-5", Some(3_000_000)),
            ("anthropic/claude-sonnet-4-5", Some(3_000_000)),
            ("gpt-5-2025-08-07", Some(1_250_000)),
            ("openai/gpt-5", Some(1_250_000)),
            ("opencode-go/glm-5.3", Some(1_400_000)),
            ("zai/glm-5.3", Some(9_000_000)),
            ("gpt-5-mini", None),
            ("claude-sonnet-4", None),
            ("", None),
        ];
        let prices = table();
        for (model, micros) in cases {
            assert_eq!(
                prices.cost(model, Prompt::Short, &one_million_in),
                micros.map(Usd),
                "{model}"
            );
        }
    }
}

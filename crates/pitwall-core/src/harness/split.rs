use serde::{Deserialize, Serialize};

use crate::snapshot::TokenTotals;

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Prompt {
    Short,
    Over100K,
    Over272K,
}

impl Prompt {
    pub fn of(request: &TokenTotals) -> Self {
        let length = request
            .input
            .saturating_add(request.cache_read)
            .saturating_add(request.cache_write);
        [Self::Over272K, Self::Over100K]
            .into_iter()
            .find(|step| length > step.longer_than())
            .unwrap_or(Self::Short)
    }

    pub fn longer_than(self) -> u64 {
        match self {
            Self::Short => 0,
            Self::Over100K => 100_000,
            Self::Over272K => 272_000,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct ModelUse {
    pub model: String,
    pub prompt: Prompt,
    pub tokens: TokenTotals,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Split(Vec<ModelUse>);

impl Split {
    pub fn replace(
        &mut self,
        model: &str,
        prompt: Prompt,
        previous: TokenTotals,
        tokens: TokenTotals,
    ) {
        let known = |used: &&mut ModelUse| used.model == model && used.prompt == prompt;
        match self.0.iter_mut().find(known) {
            Some(used) => {
                used.tokens = used.tokens.saturating_sub(previous).saturating_add(tokens);
            }
            None => {
                self.0.reserve_exact(1);
                self.0.push(ModelUse {
                    model: model.to_owned(),
                    prompt,
                    tokens,
                });
            }
        }
    }

    pub fn is_empty(&self) -> bool {
        let none = TokenTotals::default();
        self.0.iter().all(|used| used.tokens == none)
    }

    pub fn add(&mut self, other: &Self) {
        for used in &other.0 {
            self.replace(
                &used.model,
                used.prompt,
                TokenTotals::default(),
                used.tokens,
            );
        }
    }

    pub fn summing_to(mut self, total: TokenTotals, model: Option<&str>) -> Vec<ModelUse> {
        let none = TokenTotals::default();
        let named = self.0.iter().map(|used| used.tokens);
        let rest = total.saturating_sub(named.fold(none, TokenTotals::saturating_add));
        if let Some(model) = model.filter(|_| rest != none) {
            self.replace(model, Prompt::Short, none, rest);
        }
        self.0.retain(|used| used.tokens != none);
        self.0
            .sort_by(|a, b| (&a.model, a.prompt).cmp(&(&b.model, b.prompt)));
        self.0
    }
}

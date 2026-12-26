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

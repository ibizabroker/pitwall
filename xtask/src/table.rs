use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

pub type Table = BTreeMap<String, Price>;

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct Rates {
    pub input: f64,
    pub output: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache_read: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache_write: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache_write_1h: Option<f64>,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct Price {
    #[serde(flatten)]
    pub rates: Rates,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub long: Option<Long>,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct Long {
    pub over: u64,
    #[serde(flatten)]
    pub rates: Rates,
}

pub fn render(table: &Table) -> serde_json::Result<String> {
    let mut lines = Vec::new();
    for (id, price) in table {
        let price = serde_json::to_string(price)?
            .replace(",\"", ", \"")
            .replace("\":", "\": ");
        lines.push(format!("  {}: {price}", serde_json::to_string(id)?));
    }
    Ok(format!("{{\n{}\n}}\n", lines.join(",\n")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_checked_in_table_is_written_back_unchanged() {
        let current = include_str!("../../crates/pitwall-core/src/prices.json");
        let table: Table = serde_json::from_str(current).unwrap();
        assert_eq!(render(&table).unwrap(), current);
    }
}

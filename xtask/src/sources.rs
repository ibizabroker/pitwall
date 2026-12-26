use std::process::Command;

use serde_json::Value;

use crate::table::{Long, Price, Rates, Table};

pub const LITELLM: &str =
    "https://raw.githubusercontent.com/BerriAI/litellm/main/model_prices_and_context_window.json";
pub const MODELS_DEV: &str = "https://models.dev/api.json";

fn round(price: f64) -> f64 {
    (price * 1e6).round() / 1e6
}

fn litellm_rates(entry: &Value, suffix: &str) -> Option<Rates> {
    let get = |field: &str| {
        let per_token = entry.get(format!("{field}{suffix}"))?.as_f64()?;
        Some(round(per_token * 1e6))
    };
    Some(Rates {
        input: get("input_cost_per_token")?,
        output: get("output_cost_per_token")?,
        cache_read: get("cache_read_input_token_cost"),
        cache_write: get("cache_creation_input_token_cost"),
        cache_write_1h: get("cache_creation_input_token_cost_above_1hr"),
    })
}

pub fn from_sources(old: &Table, litellm: &Value, models_dev: &Value) -> Table {
    let mut table = Table::new();
    for (id, entry) in litellm.as_object().into_iter().flatten() {
        let provider = entry["litellm_provider"].as_str().unwrap_or_default();
        let ours = matches!(provider, "anthropic" | "openai" | "text-completion-openai");
        let talks = matches!(entry["mode"].as_str(), Some("chat" | "responses"));
        if !ours || id.contains('/') || !(talks || old.contains_key(id)) {
            continue;
        }
        let Some(rates) = litellm_rates(entry, "") else {
            continue;
        };
        let long = [
            (100_000, "_above_100k_tokens"),
            (272_000, "_above_272k_tokens"),
        ]
        .into_iter()
        .find_map(|(over, suffix)| {
            let rates = litellm_rates(entry, suffix)?;
            Some(Long { over, rates })
        });
        table.insert(id.clone(), Price { rates, long });
    }
    let go = models_dev["opencode-go"]["models"].as_object();
    for (id, model) in go.into_iter().flatten() {
        let get = |field: &str| model["cost"][field].as_f64().map(round);
        let (Some(input), Some(output)) = (get("input"), get("output")) else {
            continue;
        };
        let rates = Rates {
            input,
            output,
            cache_read: get("cache_read"),
            cache_write: get("cache_write"),
            cache_write_1h: None,
        };
        table.insert(format!("opencode_go/{id}"), Price { rates, long: None });
    }
    table
}

pub fn unread_tiers(litellm: &Value, table: &Table) -> Vec<String> {
    let mut unread = Vec::new();
    for (id, price) in table {
        for (field, _) in litellm[id].as_object().into_iter().flatten() {
            let size = field
                .strip_prefix("input_cost_per_token_above_")
                .and_then(|rest| rest.strip_suffix("k_tokens"))
                .and_then(|size| size.parse::<u64>().ok());
            let read = price.long.as_ref().map(|long| long.over);
            if let Some(size) = size.filter(|size| read != Some(size * 1000)) {
                unread.push(format!("{id}: the price above {size}k tokens is not read"));
            }
        }
    }
    unread
}

pub fn fetch(url: &str) -> Result<Value, String> {
    let output = Command::new("curl")
        .args(["-sSfL", "--max-time", "120", url])
        .output()
        .map_err(|error| format!("cannot run curl: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "{url}: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    serde_json::from_slice(&output.stdout).map_err(|error| format!("{url}: {error}"))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::table::render;

    #[test]
    fn sources_become_prices_per_million_tokens() {
        let litellm = json!({
            "claude-x": {"litellm_provider": "anthropic", "mode": "chat",
                "input_cost_per_token": 3e-6, "output_cost_per_token": 15e-6,
                "cache_creation_input_token_cost_above_1hr": 6e-6,
                "input_cost_per_token_above_272k_tokens": 6e-6,
                "output_cost_per_token_above_272k_tokens": 22.5e-6},
            "azure/x": {"litellm_provider": "azure", "mode": "chat",
                "input_cost_per_token": 1e-6, "output_cost_per_token": 1e-6},
            "an-embedding": {"litellm_provider": "openai", "mode": "embedding",
                "input_cost_per_token": 1e-6, "output_cost_per_token": 0.0},
        });
        let go =
            json!({"opencode-go": {"models": {"glm": {"cost": {"input": 1.4, "output": 4.4}}}}});
        let table = from_sources(&Table::new(), &litellm, &go);
        assert_eq!(
            render(&table).unwrap(),
            concat!(
                "{\n",
                "  \"claude-x\": {\"input\": 3.0, \"output\": 15.0, \"cache_write_1h\": 6.0, ",
                "\"long\": {\"over\": 272000, \"input\": 6.0, \"output\": 22.5}},\n",
                "  \"opencode_go/glm\": {\"input\": 1.4, \"output\": 4.4}\n",
                "}\n",
            )
        );
    }

    #[test]
    fn a_tier_the_table_does_not_hold_is_reported() {
        let litellm = json!({"a": {
            "input_cost_per_token_above_200k_tokens": 1e-6,
            "input_cost_per_token_above_272k_tokens": 1e-6,
            "input_cost_per_token_above_272k_tokens_flex": 1e-6,
        }});
        let table: Table = serde_json::from_value(json!({"a": {"input": 1.0, "output": 1.0,
            "long": {"over": 272000, "input": 2.0, "output": 2.0}}}))
        .unwrap();
        assert_eq!(
            unread_tiers(&litellm, &table),
            ["a: the price above 200k tokens is not read"]
        );
    }
}

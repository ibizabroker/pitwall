use crate::table::{Price, Rates, Table};

const FACTOR: f64 = 3.0;
const CEILING: f64 = 1000.0;
const LONG_FACTOR: f64 = 10.0;

fn fields(rates: &Rates) -> [(&'static str, Option<f64>); 5] {
    [
        ("input", Some(rates.input)),
        ("output", Some(rates.output)),
        ("cache_read", rates.cache_read),
        ("cache_write", rates.cache_write),
        ("cache_write_1h", rates.cache_write_1h),
    ]
}

fn compare(name: &str, was: &Rates, now: &Rates, odd: &mut Vec<String>) {
    for ((field, was), (_, now)) in fields(was).into_iter().zip(fields(now)) {
        match (was, now) {
            (Some(was), None) => odd.push(format!("{name}: {field} {was} is gone")),
            (Some(was), Some(now)) if was.max(now) > FACTOR * was.min(now) => {
                odd.push(format!("{name}: {field} moved from {was} to {now}"));
            }
            _ => {}
        }
    }
}

fn sound(rates: &Rates, own_vendor: bool) -> bool {
    let within = |price: Option<f64>, most: f64| {
        price.is_none_or(|price| (0.0..=most.min(CEILING)).contains(&price))
    };
    (!own_vendor || rates.input > 0.0 && rates.output > 0.0)
        && within(Some(rates.input), CEILING)
        && within(Some(rates.output), CEILING)
        && within(rates.cache_read, rates.input)
        && within(rates.cache_write, FACTOR * rates.input)
        && within(rates.cache_write_1h, FACTOR * rates.input)
}

fn believable(id: &str, price: &Price) -> bool {
    let own_vendor = !id.starts_with("opencode_go/");
    let long = price.long.as_ref().map(|long| &long.rates);
    sound(&price.rates, own_vendor)
        && long.is_none_or(|long| {
            sound(long, own_vendor)
                && fields(long).into_iter().zip(fields(&price.rates)).all(
                    |((_, long), (_, short))| {
                        long.zip(short)
                            .is_none_or(|(long, short)| long <= LONG_FACTOR * short)
                    },
                )
        })
}

fn odd_changes(old: &Table, new: &Table) -> Vec<String> {
    let mut odd = Vec::new();
    for (id, now) in new {
        let was = old.get(id);
        if was == Some(now) {
            continue;
        }
        if !believable(id, now) {
            odd.push(format!("{id}: a price that cannot be right"));
        }
        let Some(was) = was else {
            continue;
        };
        compare(id, &was.rates, &now.rates, &mut odd);
        match (&was.long, &now.long) {
            (Some(_), None) => odd.push(format!("{id}: the long prompt price is gone")),
            (Some(was), Some(now)) => {
                if was.over != now.over {
                    odd.push(format!(
                        "{id}: a long prompt now starts above {}, not {}",
                        now.over, was.over
                    ));
                }
                compare(id, &was.rates, &now.rates, &mut odd);
            }
            _ => {}
        }
    }
    odd
}

pub fn refuse(old: &Table, new: &Table, accept_odd_changes: bool) -> Result<(), String> {
    let mut problems: Vec<String> = old
        .keys()
        .filter(|id| !new.contains_key(*id))
        .map(|id| format!("{id}: missing from the sources"))
        .collect();
    if !accept_odd_changes {
        problems.extend(odd_changes(old, new));
    }
    if problems.is_empty() {
        return Ok(());
    }
    Err(format!("prices not written:\n{}", problems.join("\n")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(json: &str) -> Table {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn odd_changes_are_refused_and_plausible_ones_pass() {
        let old = table(r#"{"a": {"input": 2.0, "output": 10.0, "cache_read": 0.2}}"#);
        let cases = [
            (
                r#"{"a": {"input": 1.0, "output": 30.0, "cache_read": 0.2}}"#,
                true,
            ),
            (
                r#"{"a": {"input": 2.0, "output": 31.0, "cache_read": 0.2}}"#,
                false,
            ),
            (
                r#"{"a": {"input": 0.0, "output": 10.0, "cache_read": 0.2}}"#,
                false,
            ),
            (r#"{"a": {"input": 2.0, "output": 10.0}}"#, false),
            (
                r#"{"a": {"input": 2.0, "output": 10.0, "cache_read": 0.2},
                    "b": {"input": 3000.0, "output": 1.0}}"#,
                false,
            ),
        ];
        for (new, passes) in cases {
            assert_eq!(refuse(&old, &table(new), false).is_ok(), passes, "{new}");
            assert!(refuse(&old, &table(new), true).is_ok(), "{new}");
        }
    }

    #[test]
    fn a_missing_model_is_refused_even_when_changes_are_accepted() {
        let old = table(r#"{"a": {"input": 2.0, "output": 10.0}}"#);
        assert!(refuse(&old, &Table::new(), true).is_err());
    }

    fn passes(old: &str, new: &str) -> bool {
        refuse(&table(old), &table(new), false).is_ok()
    }

    #[test]
    fn a_price_that_appears_is_checked() {
        let old = r#"{"a": {"input": 2.0, "output": 10.0}}"#;
        let read = r#"{"a": {"input": 2.0, "output": 10.0, "cache_read": 0.2}}"#;
        assert!(passes(old, read));
        let read = r#"{"a": {"input": 2.0, "output": 10.0, "cache_read": 200.0}}"#;
        assert!(!passes(old, read));
        let long = r#"{"a": {"input": 2.0, "output": 10.0,
            "long": {"over": 272000, "input": 400.0, "output": 15.0}}}"#;
        assert!(!passes(old, long));
    }

    #[test]
    fn a_long_prompt_that_starts_elsewhere_is_refused() {
        let at = |over: u64| {
            format!(
                r#"{{"a": {{"input": 2.0, "output": 10.0,
                    "long": {{"over": {over}, "input": 4.0, "output": 15.0}}}}}}"#
            )
        };
        assert!(!passes(&at(272_000), &at(100_000)));
    }

    #[test]
    fn only_opencode_go_may_add_a_free_model() {
        let free = r#"{"input": 0.0, "output": 0.0}"#;
        assert!(!passes("{}", &format!(r#"{{"a": {free}}}"#)));
        assert!(passes("{}", &format!(r#"{{"opencode_go/a": {free}}}"#)));
    }
}

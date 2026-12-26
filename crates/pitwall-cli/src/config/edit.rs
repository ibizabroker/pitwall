use std::time::Duration;

use pitwall_core::snapshot::Threshold;
use toml_edit::{Array, DocumentMut, Item, RawString, Value};

use super::{GraphicsChoice, Setting, ThemeChoice};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    Theme(ThemeChoice),
    Mouse(bool),
    Graphics(GraphicsChoice),
    Thresholds(Vec<Threshold>),
    Interval(Duration),
    IdleExit(Duration),
    LiveChecks(bool),
    ShowAccountEmail(bool),
    FullCmd(bool),
}

impl Change {
    pub fn setting(&self) -> Setting {
        match self {
            Self::Theme(_) => Setting::Theme,
            Self::Mouse(_) => Setting::Mouse,
            Self::Graphics(_) => Setting::Graphics,
            Self::Thresholds(_) => Setting::Thresholds,
            Self::Interval(_) => Setting::Interval,
            Self::IdleExit(_) => Setting::IdleExit,
            Self::LiveChecks(_) => Setting::LiveChecks,
            Self::ShowAccountEmail(_) => Setting::ShowAccountEmail,
            Self::FullCmd(_) => Setting::FullCmd,
        }
    }

    pub fn is_for_daemon(&self) -> bool {
        matches!(
            self,
            Self::Thresholds(_) | Self::Interval(_) | Self::IdleExit(_) | Self::LiveChecks(_)
        )
    }

    fn entry(&self) -> (&'static str, Value) {
        match self {
            Self::Theme(theme) => ("theme", theme.name().into()),
            Self::Mouse(on) => ("mouse", (*on).into()),
            Self::Graphics(when) => ("graphics", when.name().into()),
            Self::Thresholds(levels) => (
                "thresholds",
                Value::Array(
                    levels
                        .iter()
                        .filter_map(|level| level.percent())
                        .map(|percent| percent.get() as i64)
                        .collect(),
                ),
            ),
            Self::Interval(every) => ("interval", duration_text(*every).into()),
            Self::IdleExit(after) => ("idle_exit", duration_text(*after).into()),
            Self::LiveChecks(on) => ("live_checks", (*on).into()),
            Self::ShowAccountEmail(on) => ("show_account_email", (*on).into()),
            Self::FullCmd(on) => ("full_cmd", (*on).into()),
        }
    }
}

pub(super) fn edit(text: &str, change: &Change) -> Result<String, toml_edit::TomlError> {
    let mut doc: DocumentMut = text.parse()?;
    let (key, new) = change.entry();
    let empty = doc.as_table().is_empty();
    match (doc.get_mut(key).and_then(Item::as_value_mut), new) {
        (Some(Value::Array(old)), Value::Array(new)) if old.to_string().contains('#') => {
            edit_commented_list(old, &new);
        }
        (Some(old), mut new) => {
            *new.decor_mut() = old.decor().clone();
            *old = new;
        }
        (None, new) if empty => {
            let above = doc.trailing().as_str().unwrap_or("").trim_end().to_owned();
            doc.insert(key, Item::Value(new));
            if let Some(mut inserted) = doc.key_mut(key).filter(|_| !above.is_empty()) {
                inserted.leaf_decor_mut().set_prefix(above + "\n");
                doc.set_trailing("");
            }
        }
        (None, new) => {
            doc.insert(key, Item::Value(new));
        }
    }
    Ok(as_written(text, doc.to_string()))
}

fn as_written(before: &str, mut after: String) -> String {
    if before.contains("\r\n") {
        after = after.replace("\r\n", "\n").replace('\n', "\r\n");
    }
    if before.starts_with('\u{feff}') && !after.starts_with('\u{feff}') {
        after.insert(0, '\u{feff}');
    }
    after
}

fn edit_commented_list(list: &mut Array, wanted: &Array) {
    let raw = |part: Option<&RawString>| part.and_then(RawString::as_str).unwrap_or("").to_owned();
    let has = |array: &Array, item: &Value| {
        array
            .iter()
            .any(|other| other.as_integer() == item.as_integer())
    };
    let mut carried = String::new();
    let mut items = Vec::new();
    for item in list.iter() {
        let (prefix, suffix) = (raw(item.decor().prefix()), raw(item.decor().suffix()));
        if has(wanted, item) {
            let mut item = item.clone();
            item.decor_mut()
                .set_prefix(std::mem::take(&mut carried) + &prefix);
            items.push(item);
        } else {
            carried.extend([prefix, suffix].into_iter().filter(|s| s.contains('#')));
        }
    }
    carried += &raw(Some(list.trailing()));
    let added: Vec<&Value> = wanted.iter().filter(|item| !has(list, item)).collect();
    for item in added {
        let mut item = item.clone();
        let before = std::mem::take(&mut carried);
        item.decor_mut()
            .set_prefix(format!("{}\n  ", before.trim_end()));
        item.decor_mut().set_suffix("");
        items.push(item);
        list.set_trailing_comma(true);
        carried = "\n".to_owned();
    }
    list.clear();
    for item in items {
        list.push_formatted(item);
    }
    list.set_trailing(carried);
}

fn duration_text(duration: Duration) -> String {
    let nanos = duration.as_nanos();
    for (unit, size) in [
        ("h", 3_600_000_000_000),
        ("m", 60_000_000_000),
        ("s", 1_000_000_000),
        ("ms", 1_000_000),
    ] {
        if nanos >= size && nanos.is_multiple_of(size) {
            return format!("{}{unit}", nanos / size);
        }
    }
    format!("{}ms", duration.as_secs_f64() * 1000.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    const WRITTEN: &str = "# mine\ntheme = 'paper' # light\nfuture_key = [1]\n\n# status bar\n[line]\nformat = '{used}'\n";

    fn edited(text: &str, change: Change) -> String {
        edit(text, &change).unwrap()
    }

    #[test]
    fn changing_one_key_keeps_the_rest_byte_for_byte() {
        assert_eq!(
            edited(WRITTEN, Change::Theme(ThemeChoice::Terminal)),
            WRITTEN.replace("'paper'", "\"terminal\"")
        );
    }

    #[test]
    fn a_new_key_goes_above_the_first_table() {
        assert_eq!(
            edited(WRITTEN, Change::Mouse(false)),
            WRITTEN.replace("future_key = [1]\n", "future_key = [1]\nmouse = false\n")
        );
    }

    #[test]
    fn a_first_key_goes_below_a_file_of_comments() {
        for text in ["# mine\n# theme = 'paper'\n", "# mine\n# theme = 'paper'"] {
            assert_eq!(
                edited(text, Change::Mouse(false)),
                "# mine\n# theme = 'paper'\nmouse = false\n"
            );
        }
    }

    #[test]
    fn windows_line_endings_and_a_byte_order_mark_stay() {
        assert_eq!(
            edited("\u{feff}# a\r\nmouse = true\r\n", Change::Mouse(false)),
            "\u{feff}# a\r\nmouse = false\r\n"
        );
    }

    #[test]
    fn durations_are_written_in_the_largest_whole_unit() {
        for (millis, text) in [
            (500, "500ms"),
            (1001, "1001ms"),
            (1500, "1500ms"),
            (2000, "2s"),
            (600_000, "10m"),
            (3_600_000, "1h"),
        ] {
            let change = Change::Interval(Duration::from_millis(millis));
            assert_eq!(edited("", change), format!("interval = \"{text}\"\n"));
        }
    }

    #[test]
    fn comments_in_a_list_of_thresholds_survive_adding_and_removing() {
        let text = "thresholds = [\n  # early\n  50,\n  75, # soon\n  90, # late\n]\n";
        let out = edited(
            text,
            Change::Thresholds(vec![Threshold::P75, Threshold::P100]),
        );
        for comment in ["# early", "# soon", "# late"] {
            assert!(out.contains(comment), "{out}");
        }
        let doc: DocumentMut = out.parse().unwrap();
        let levels: Vec<i64> = doc["thresholds"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_integer)
            .collect();
        assert_eq!(levels, [75, 100], "{out}");
    }

    #[test]
    fn a_plain_list_is_replaced_and_keeps_its_line_comment() {
        assert_eq!(
            edited(
                "thresholds = [75, 90] # mine\n",
                Change::Thresholds(Vec::new())
            ),
            "thresholds = [] # mine\n"
        );
    }
}

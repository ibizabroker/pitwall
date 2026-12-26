const RULES: [(&str, &[u8]); 8] = [
    ("harness/claude.rs", include_bytes!("../claude.rs")),
    ("harness/claude/saved.rs", include_bytes!("saved.rs")),
    ("harness/mod.rs", include_bytes!("../mod.rs")),
    ("harness/day.rs", include_bytes!("../day.rs")),
    ("harness/own_total.rs", include_bytes!("../own_total.rs")),
    ("harness/split.rs", include_bytes!("../split.rs")),
    (
        "snapshot/session.rs",
        include_bytes!("../../snapshot/session.rs"),
    ),
    ("units.rs", include_bytes!("../../units.rs")),
];

const FINGERPRINT: u64 = fingerprint(&RULES);

pub fn name() -> String {
    format!("rules {FINGERPRINT:016x}")
}

const fn fingerprint(files: &[(&str, &[u8])]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325;
    let mut file = 0;
    while file < files.len() {
        let bytes = files[file].1;
        let mut at = 0;
        while at < bytes.len() {
            hash = step(hash, bytes[at] as u64);
            at += 1;
        }
        hash = step(hash, bytes.len() as u64);
        file += 1;
    }
    hash
}

const fn step(hash: u64, value: u64) -> u64 {
    (hash ^ value).wrapping_mul(0x0100_0000_01b3)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    #[test]
    fn every_harness_file_is_a_rule_file_or_known_to_hold_no_rule() {
        const NO_RULES: [&str; 6] = ["codex", "opencode", "ending", "records", "rules", "tests"];
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        for dir in ["harness", "harness/claude"] {
            for entry in std::fs::read_dir(src.join(dir)).unwrap() {
                let path = entry.unwrap().path();
                if path.extension().is_none_or(|extension| extension != "rs") {
                    continue;
                }
                let is_rule = RULES.iter().any(|(rule, _)| path == src.join(rule));
                let has_none = NO_RULES
                    .iter()
                    .any(|name| path.file_stem().unwrap() == *name);
                assert!(
                    is_rule || has_none,
                    "{path:?} is in neither RULES nor NO_RULES"
                );
            }
        }
    }

    #[test]
    fn the_saved_types_are_defined_in_rule_files() {
        for definition in ["enum Prompt {", "struct TokenTotals {", "struct ModelUse {"] {
            let is_here = |(_, bytes): &(&str, &[u8])| {
                std::str::from_utf8(bytes).unwrap().contains(definition)
            };
            assert!(RULES.iter().any(is_here), "{definition} moved out of RULES");
        }
    }
}

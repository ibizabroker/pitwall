mod check;
mod sources;
mod table;

use std::fs;
use std::process::ExitCode;

const TABLE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../crates/pitwall-core/src/prices.json"
);

fn prices(accept: bool) -> Result<(), String> {
    let current = fs::read_to_string(TABLE).map_err(|error| format!("{TABLE}: {error}"))?;
    let old: table::Table =
        serde_json::from_str(&current).map_err(|error| format!("{TABLE}: {error}"))?;
    let litellm = sources::fetch(sources::LITELLM)?;
    let new = sources::from_sources(&old, &litellm, &sources::fetch(sources::MODELS_DEV)?);
    check::refuse(&old, &new, accept)?;
    let unread = sources::unread_tiers(&litellm, &new);
    if !accept && !unread.is_empty() {
        return Err(format!("prices not written:\n{}", unread.join("\n")));
    }
    let written = table::render(&new).map_err(|error| error.to_string())?;
    fs::write(TABLE, written).map_err(|error| format!("{TABLE}: {error}"))?;
    for (id, price) in &new {
        match old.get(id) {
            None => println!("- added `{id}`"),
            Some(was) if was != price => println!("- changed `{id}`"),
            Some(_) => {}
        }
    }
    Ok(())
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["prices"] => prices(false),
        ["prices", "--accept-changes"] => prices(true),
        _ => {
            eprintln!("usage: cargo xtask prices [--accept-changes]");
            return ExitCode::from(2);
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("xtask: {error}");
            ExitCode::FAILURE
        }
    }
}

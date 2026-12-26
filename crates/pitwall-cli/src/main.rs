use std::process::ExitCode;

use clap::{CommandFactory, Parser};
use pitwall_cli::{Result, config};

#[derive(Parser)]
#[command(
    name = "pitwall",
    version,
    about = "Watch system resources and AI coding sessions side by side"
)]
struct Cli {
    #[command(flatten)]
    config: config::ConfigArgs,
}

fn run(cli: Cli) -> Result {
    config::load(&cli.config)?;
    Ok(Cli::command().print_help()?)
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match run(cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("pitwall: {err}");
            ExitCode::FAILURE
        }
    }
}

mod daemon_cmd;
mod json;

use std::process::ExitCode;

use clap::{CommandFactory, Parser, Subcommand};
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
    #[command(flatten)]
    json: json::JsonArgs,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    #[command(hide = true, about = "Run the background helper")]
    Daemon(daemon_cmd::DaemonArgs),
}

fn run(cli: Cli) -> Result {
    let config = config::load(&cli.config)?;
    match cli.command {
        Some(Command::Daemon(args)) => daemon_cmd::run(&args, config),
        None if cli.json.json => json::run(&cli.json, &config),
        None => Ok(Cli::command().print_help()?),
    }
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

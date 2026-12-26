mod daemon_cmd;
mod json;
mod line;
#[cfg(target_os = "macos")]
mod memory_restart;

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
    #[command(about = "Print one status line for a prompt or a status bar")]
    Line(line::LineArgs),
    #[command(hide = true, about = "Run the background helper")]
    Daemon(daemon_cmd::DaemonArgs),
}

impl Cli {
    #[cfg(target_os = "macos")]
    fn stays(&self) -> bool {
        match &self.command {
            Some(Command::Daemon(args)) => !args.restart,
            Some(Command::Line(_)) => false,
            None => !self.json.json,
        }
    }
}

fn run(cli: Cli) -> Result {
    let config = config::load(&cli.config)?;
    match cli.command {
        Some(Command::Line(args)) => line::run(&args, &config),
        Some(Command::Daemon(args)) => daemon_cmd::run(&args, config),
        None if cli.json.json => json::run(&cli.json, &config),
        None => Ok(Cli::command().print_help()?),
    }
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    #[cfg(target_os = "macos")]
    if cli.stays() {
        memory_restart::restart_with_spare_memory();
    }
    match run(cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("pitwall: {err}");
            ExitCode::FAILURE
        }
    }
}

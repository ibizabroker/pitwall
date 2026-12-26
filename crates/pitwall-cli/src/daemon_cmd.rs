use pitwall_core::client::Client;
use pitwall_core::daemon::{self, DaemonError};

use crate::config::Config;

#[derive(clap::Args)]
pub struct DaemonArgs {
    #[arg(
        long,
        help = "Stop the running background helper and start a new one with these settings"
    )]
    pub restart: bool,
}

pub fn run(args: &DaemonArgs, config: Config) -> crate::Result {
    if args.restart {
        Client::restart(&config.daemon, config.path.as_deref())?;
        return Ok(());
    }
    match daemon::run(config.daemon) {
        Err(DaemonError::AlreadyRunning) => Ok(()),
        result => Ok(result?),
    }
}

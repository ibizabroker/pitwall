use std::io::{self, Write};
use std::time::Duration;

use pitwall_core::ViewSettings;
use pitwall_core::client::Client;
use pitwall_core::collector::{Attention, Demand};
use pitwall_core::protocol::ViewDemand;
use pitwall_core::scheduler::{Engine, EngineHandle};
use pitwall_core::snapshot::{ProcScope, Snapshot};

use crate::config::Config;

#[derive(clap::Args)]
pub struct JsonArgs {
    #[arg(long, help = "Print one reading as JSON and exit")]
    pub json: bool,
    #[arg(
        long,
        requires = "json",
        help = "With --json: print a reading per line until you stop it"
    )]
    pub watch: bool,
    #[arg(
        long,
        requires = "json",
        help = "With --json: take the reading without the background helper"
    )]
    pub no_daemon: bool,
}

const SCOPE: ProcScope = ProcScope::All;
const FIRST_SNAPSHOT: Duration = Duration::from_secs(5);

pub fn run(args: &JsonArgs, config: &Config) -> crate::Result {
    let mut out = io::stdout().lock();
    let printed = match (args.no_daemon, args.watch) {
        (true, watch) => in_process(&mut out, watch, config),
        (false, false) => {
            let snapshot = Client::connect(&config.daemon, config.path.as_deref())?.get(SCOPE)?;
            print(&mut out, snapshot, &config.view)
        }
        (false, true) => {
            let client = Client::connect(&config.daemon, config.path.as_deref())?;
            let mut watch = client.watch(ViewDemand {
                focused: false,
                processes: SCOPE,
                usage_visible: false,
            })?;
            loop {
                if let Err(err) = print(&mut out, watch.recv()?, &config.view) {
                    break Err(err);
                }
            }
        }
    };
    match printed {
        Err(err) if err.kind() == io::ErrorKind::BrokenPipe => Ok(()),
        other => Ok(other?),
    }
}

fn in_process(out: &mut impl Write, watch: bool, config: &Config) -> io::Result<()> {
    let engine = Engine::start(config.daemon.settings.clone(), None);
    engine.set_demand(Demand {
        attention: if watch {
            Attention::Unfocused
        } else {
            Attention::Polled
        },
        processes: SCOPE,
        usage_visible: false,
    });
    let result = print_published(out, &engine, watch, &config.view);
    engine.shutdown();
    result
}

fn print_published(
    out: &mut impl Write,
    engine: &EngineHandle,
    watch: bool,
    view: &ViewSettings,
) -> io::Result<()> {
    let first = engine.wait_newer(0, SCOPE, FIRST_SNAPSHOT).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::TimedOut,
            format!("no Snapshot within {FIRST_SNAPSHOT:?}"),
        )
    })?;
    let mut seq = first.seq;
    print(out, (*first).clone(), view)?;
    if !watch {
        return Ok(());
    }
    loop {
        if let Some(next) = engine.wait_newer(seq, SCOPE, Duration::from_secs(60)) {
            seq = next.seq;
            print(out, (*next).clone(), view)?;
        }
    }
}

fn print(out: &mut impl Write, mut snapshot: Snapshot, view: &ViewSettings) -> io::Result<()> {
    snapshot.redact(view);
    let mut line = serde_json::to_vec(&snapshot)?;
    line.push(b'\n');
    out.write_all(&line)?;
    out.flush()
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;

    const FIXTURE: &str = include_str!("../../pitwall-core/tests/fixtures/snapshot-v1.json");

    fn printed(view: &ViewSettings) -> Value {
        let snapshot: Snapshot = serde_json::from_str(FIXTURE).unwrap();
        let mut out = Vec::new();
        print(&mut out, snapshot, view).unwrap();
        assert_eq!(out.iter().filter(|&&b| b == b'\n').count(), 1);
        assert_eq!(out.last(), Some(&b'\n'));
        serde_json::from_slice(&out).unwrap()
    }

    fn has_args(json: &Value) -> bool {
        json["processes"]["rows"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row.get("args").is_some())
    }

    fn has_email(json: &Value) -> bool {
        json["usage"]
            .as_array()
            .unwrap()
            .iter()
            .any(|account| account.get("email").is_some())
    }

    #[test]
    fn arguments_and_emails_are_dropped_unless_asked_for() {
        let plain = printed(&ViewSettings::default());
        assert!(!has_args(&plain));
        assert!(!has_email(&plain));
        assert_eq!(plain["schema"], 1);

        let full = printed(&ViewSettings {
            full_cmd: true,
            show_account_email: true,
            line_format: None,
        });
        assert!(has_args(&full));
        assert!(has_email(&full));
    }
}

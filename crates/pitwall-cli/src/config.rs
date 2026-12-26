use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::PathBuf;
use std::time::Duration;
use std::{env, fs, io};

use pitwall_core::snapshot::Threshold;
use pitwall_core::units::UnixMillis;
use pitwall_core::{DaemonConfig, DaemonSettings, ViewSettings};
use serde::Deserialize;

#[derive(clap::Args)]
pub struct ConfigArgs {
    #[arg(
        long,
        global = true,
        value_name = "PATH",
        help = "Read settings from this file instead of ~/.config/pitwall/config.toml"
    )]
    pub config: Option<PathBuf>,
    #[arg(
        long,
        global = true,
        help = "Include account emails in --json output [config: show_account_email]"
    )]
    pub show_account_email: bool,
    #[arg(
        long,
        global = true,
        help = "Show each process's arguments, in its details and in --json output [config: full_cmd]"
    )]
    pub full_cmd: bool,
    #[arg(
        long,
        global = true,
        value_name = "LIST",
        value_parser = parse_threshold_list,
        help = "Usage levels that raise an alert, such as 75,90, or none [config: thresholds]"
    )]
    pub thresholds: Option<Thresholds>,
    #[arg(
        long,
        global = true,
        value_name = "DURATION",
        value_parser = parse_duration,
        help = "How often to refresh while you are looking, such as 500ms or 2s [config: interval]"
    )]
    pub interval: Option<Duration>,
    #[arg(
        long,
        global = true,
        value_name = "DURATION",
        value_parser = parse_duration,
        help = "How long the background helper stays after its last use, such as 2m [config: idle_exit]"
    )]
    pub idle_exit: Option<Duration>,
    #[arg(
        long,
        global = true,
        overrides_with = "no_live_checks",
        help = "Run the claude and codex commands to ask for fresh limits [config: live_checks]"
    )]
    pub live_checks: bool,
    #[arg(
        long,
        global = true,
        overrides_with = "live_checks",
        help = "Never run the claude and codex commands"
    )]
    pub no_live_checks: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Thresholds(pub Vec<Threshold>);

#[derive(Clone)]
pub struct Config {
    pub path: Option<PathBuf>,
    pub daemon: DaemonConfig,
    pub view: ViewSettings,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            path: None,
            daemon: DaemonConfig::new(DaemonSettings::default(), None, UnixMillis(0)),
            view: ViewSettings::default(),
        }
    }
}

pub fn load(args: &ConfigArgs) -> crate::Result<Config> {
    let (path, required) = match &args.config {
        Some(path) => (Some(path.clone()), true),
        None => (
            default_path(env::var_os("XDG_CONFIG_HOME"), env::var_os("HOME")),
            false,
        ),
    };
    let mut config = Config::default();
    let read_at = UnixMillis::now();
    if let Some(path) = &path {
        match fs::read_to_string(path) {
            Ok(text) => {
                let parsed = parse(&text).map_err(|err| format!("{}: {err}", path.display()))?;
                for key in &parsed.unknown {
                    eprintln!(
                        "pitwall: warning: {}: unknown key `{key}`, ignored",
                        path.display()
                    );
                }
                parsed.overrides.apply(&mut config);
                config.path = Some(path.clone());
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound && !required => {}
            Err(err) => return Err(format!("{}: {err}", path.display()).into()),
        }
    }
    config.daemon = DaemonConfig::new(config.daemon.settings, path.as_deref(), read_at);
    Overrides::from(args).apply(&mut config);
    Ok(config)
}

fn default_path(xdg_config_home: Option<OsString>, home: Option<OsString>) -> Option<PathBuf> {
    let base = xdg_config_home
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute())
        .or_else(|| {
            home.map(PathBuf::from)
                .filter(|dir| dir.is_absolute())
                .map(|home| home.join(".config"))
        })?;
    Some(base.join("pitwall").join("config.toml"))
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Overrides {
    thresholds: Option<Vec<Threshold>>,
    interval: Option<Duration>,
    live_checks: Option<bool>,
    idle_exit: Option<Duration>,
    show_account_email: Option<bool>,
    full_cmd: Option<bool>,
    line_format: Option<String>,
}

impl Overrides {
    fn apply(self, config: &mut Config) {
        let (daemon, view) = (&mut config.daemon.settings, &mut config.view);
        set(&mut daemon.thresholds, self.thresholds);
        set(&mut daemon.interval, self.interval);
        set(&mut daemon.live_checks, self.live_checks);
        set(&mut daemon.idle_exit, self.idle_exit);
        set(&mut view.show_account_email, self.show_account_email);
        set(&mut view.full_cmd, self.full_cmd);
        if self.line_format.is_some() {
            view.line_format = self.line_format;
        }
    }
}

fn set<T>(slot: &mut T, value: Option<T>) {
    if let Some(value) = value {
        *slot = value;
    }
}

impl From<&ConfigArgs> for Overrides {
    fn from(args: &ConfigArgs) -> Self {
        Self {
            thresholds: args.thresholds.clone().map(|list| list.0),
            interval: args.interval,
            live_checks: switch(args.live_checks, args.no_live_checks),
            idle_exit: args.idle_exit,
            show_account_email: args.show_account_email.then_some(true),
            full_cmd: args.full_cmd.then_some(true),
            line_format: None,
        }
    }
}

fn switch(on: bool, off: bool) -> Option<bool> {
    if off { Some(false) } else { on.then_some(true) }
}

#[derive(Debug, PartialEq)]
struct Parsed {
    overrides: Overrides,
    unknown: Vec<String>,
}

#[derive(Deserialize)]
struct File {
    thresholds: Option<Vec<i64>>,
    interval: Option<DurationValue>,
    live_checks: Option<bool>,
    idle_exit: Option<DurationValue>,
    show_account_email: Option<bool>,
    full_cmd: Option<bool>,
    line: Option<LineSection>,
    #[serde(flatten)]
    unknown: BTreeMap<String, toml::Value>,
}

#[derive(Deserialize)]
struct LineSection {
    format: Option<String>,
    #[serde(flatten)]
    unknown: BTreeMap<String, toml::Value>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum DurationValue {
    Seconds(f64),
    Text(String),
}

impl DurationValue {
    fn resolve(self, key: &str) -> Result<Duration, String> {
        match self {
            Self::Seconds(secs) => positive_secs(secs),
            Self::Text(text) => parse_duration(&text),
        }
        .map_err(|err| format!("{key}: {err}"))
    }
}

fn parse(text: &str) -> Result<Parsed, String> {
    let file: File = toml::from_str(text).map_err(|err| err.to_string())?;
    let mut unknown: Vec<String> = file.unknown.into_keys().collect();
    let line_format = file.line.and_then(|line| {
        unknown.extend(line.unknown.into_keys().map(|key| format!("line.{key}")));
        line.format
    });
    let thresholds = file
        .thresholds
        .map(|list| list.into_iter().map(threshold).collect::<Result<_, _>>())
        .transpose()
        .map_err(|err| format!("thresholds: {err}"))?;
    Ok(Parsed {
        overrides: Overrides {
            thresholds,
            interval: file.interval.map(|v| v.resolve("interval")).transpose()?,
            live_checks: file.live_checks,
            idle_exit: file.idle_exit.map(|v| v.resolve("idle_exit")).transpose()?,
            show_account_email: file.show_account_email,
            full_cmd: file.full_cmd,
            line_format,
        },
        unknown,
    })
}

fn threshold(percent: i64) -> Result<Threshold, String> {
    Threshold::ALL
        .into_iter()
        .find(|threshold| {
            threshold
                .percent()
                .is_some_and(|at| at.get() == percent as f32)
        })
        .ok_or_else(|| format!("{percent} is not one of 50, 75, 90, 100"))
}

fn parse_threshold_list(text: &str) -> Result<Thresholds, String> {
    if text.trim() == "none" {
        return Ok(Thresholds(Vec::new()));
    }
    text.split(',')
        .map(|item| {
            let item = item.trim().trim_end_matches('%');
            item.parse::<i64>()
                .map_err(|_| format!("`{item}` is not a number"))
                .and_then(threshold)
        })
        .collect::<Result<_, _>>()
        .map(Thresholds)
}

fn parse_duration(text: &str) -> Result<Duration, String> {
    let text = text.trim();
    let split = text
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(text.len());
    let (number, unit) = text.split_at(split);
    let number: f64 = number
        .parse()
        .map_err(|_| format!("`{text}` is not a duration such as 500ms, 2s or 5m"))?;
    let scale = match unit.trim() {
        "ms" => 0.001,
        "" | "s" => 1.0,
        "m" => 60.0,
        "h" => 3600.0,
        other => {
            return Err(format!(
                "unknown unit `{other}` in `{text}`; use ms, s, m or h"
            ));
        }
    };
    positive_secs(number * scale)
}

fn positive_secs(secs: f64) -> Result<Duration, String> {
    if !(secs.is_finite() && secs > 0.0) {
        return Err("must be more than zero".to_owned());
    }
    if secs > DaemonSettings::LONGEST.as_secs_f64() {
        return Err("must be at most 24h".to_owned());
    }
    Ok(Duration::from_secs_f64(secs))
}

#[cfg(test)]
mod tests {
    use clap::Parser;

    use super::*;

    const FULL: &str = r#"
thresholds = [75, 90]
interval = "500ms"
live_checks = false
idle_exit = "5m"
show_account_email = true
full_cmd = true

[line]
format = "{used} {reset}"
"#;

    #[derive(Parser)]
    struct Cli {
        #[command(flatten)]
        config: ConfigArgs,
    }

    fn args(flags: &[&str]) -> ConfigArgs {
        Cli::parse_from(std::iter::once("pitwall").chain(flags.iter().copied())).config
    }

    fn from_file_text(text: &str) -> Result<Config, String> {
        let mut config = Config::default();
        parse(text)?.overrides.apply(&mut config);
        Ok(config)
    }

    fn resolve(text: &str, flags: &[&str]) -> Config {
        let mut config = from_file_text(text).expect("valid config");
        Overrides::from(&args(flags)).apply(&mut config);
        config
    }

    #[test]
    fn every_key_in_the_file_is_read() {
        let config = resolve(FULL, &[]);
        assert_eq!(
            *config.daemon,
            DaemonSettings {
                thresholds: vec![Threshold::P75, Threshold::P90],
                interval: Duration::from_millis(500),
                live_checks: false,
                idle_exit: Duration::from_secs(300),
            }
        );
        assert_eq!(
            config.view,
            ViewSettings {
                show_account_email: true,
                full_cmd: true,
                line_format: Some("{used} {reset}".to_owned()),
            }
        );
    }

    #[test]
    fn flags_win_over_the_file() {
        let config = resolve(
            FULL,
            &[
                "--thresholds",
                "50,100",
                "--interval",
                "2s",
                "--idle-exit",
                "1m",
                "--live-checks",
            ],
        );
        assert_eq!(config.daemon.thresholds, [Threshold::P50, Threshold::P100]);
        assert_eq!(config.daemon.interval, Duration::from_secs(2));
        assert_eq!(config.daemon.idle_exit, Duration::from_secs(60));
        assert!(config.daemon.live_checks);
        let config = resolve(
            "",
            &["--show-account-email", "--full-cmd", "--no-live-checks"],
        );
        assert!(config.view.show_account_email && config.view.full_cmd);
        assert!(!config.daemon.live_checks);
    }

    #[test]
    fn thresholds_take_a_list_or_none() {
        assert!(
            resolve("", &["--thresholds", "none"])
                .daemon
                .thresholds
                .is_empty()
        );
        assert!(resolve("thresholds = []", &[]).daemon.thresholds.is_empty());
        let spaced = resolve("", &["--thresholds", "75%, 90"]);
        assert_eq!(spaced.daemon.thresholds, [Threshold::P75, Threshold::P90]);
    }

    #[test]
    fn unknown_keys_are_reported_not_rejected() {
        let parsed =
            parse("refresh = 3\nlive_checks = false\n[line]\ncolor = 'red'\n[colors]\nx = 1\n")
                .expect("unknown keys never fail");
        assert_eq!(parsed.unknown, ["colors", "refresh", "line.color"]);
        assert_eq!(parsed.overrides.live_checks, Some(false));
    }

    #[test]
    fn durations_take_numbers_or_units() {
        for (text, expected) in [
            ("interval = 2", 2000),
            ("interval = 0.25", 250),
            ("interval = '750ms'", 750),
            ("interval = '1.5s'", 1500),
            ("interval = '2m'", 120_000),
            ("interval = '1h'", 3_600_000),
        ] {
            let config = from_file_text(text).expect(text);
            assert_eq!(
                config.daemon.interval,
                Duration::from_millis(expected),
                "{text}"
            );
        }
    }

    #[test]
    fn bad_values_of_known_keys_fail_with_the_key_name() {
        for (text, needle) in [
            ("interval = 0", "interval"),
            ("interval = '5 parsecs'", "interval"),
            ("idle_exit = -1", "idle_exit"),
            ("interval = '25h'", "interval"),
            ("thresholds = [60]", "thresholds"),
            ("live_checks = 'yes'", "live_checks"),
        ] {
            let err = parse(text).expect_err(text);
            assert!(err.contains(needle), "{text}: {err}");
        }
    }

    #[test]
    fn default_path_prefers_an_absolute_xdg_config_home() {
        let path = |xdg: Option<&str>, home: Option<&str>| {
            default_path(xdg.map(OsString::from), home.map(OsString::from))
        };
        assert_eq!(
            path(Some("/xdg"), Some("/home/dev")),
            Some(PathBuf::from("/xdg/pitwall/config.toml"))
        );
        assert_eq!(
            path(Some("relative"), Some("/home/dev")),
            Some(PathBuf::from("/home/dev/.config/pitwall/config.toml"))
        );
        assert_eq!(path(None, None), None);
    }
}

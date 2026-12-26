use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use serde_json::{Value, json};

use super::{Child, TIMEOUT, scrub_env};
use crate::collector::ReadingUpdate;
use crate::harness;
use crate::snapshot::{AccountId, LiveCheckError, Reading, ReadingSource, ResetTime, WindowKind};
use crate::units::{Percent, UnixMillis};

const ARGS: &[&str] = &[
    "--print",
    "--input-format",
    "stream-json",
    "--output-format",
    "stream-json",
    "--verbose",
    harness::LIVE_CHECK_FLAG,
    "--tools",
    "",
    "--strict-mcp-config",
    "--mcp-config",
    r#"{"mcpServers":{}}"#,
    "--setting-sources",
    "",
    "--settings",
    r#"{"disableAllHooks":true}"#,
];
const CONFIG_CAP: u64 = 64 << 20;
const FIVE_HOURS: u32 = 5 * 3600;
const SEVEN_DAYS: u32 = 7 * 24 * 3600;
const WINDOWS: [(&str, WindowKind, u32); 4] = [
    ("five_hour", WindowKind::ClaudeFiveHour, FIVE_HOURS),
    ("seven_day", WindowKind::ClaudeSevenDay, SEVEN_DAYS),
    ("seven_day_opus", WindowKind::ClaudeSevenDayOpus, SEVEN_DAYS),
    (
        "seven_day_sonnet",
        WindowKind::ClaudeSevenDaySonnet,
        SEVEN_DAYS,
    ),
];

pub fn check(account: &AccountId) -> Result<Vec<ReadingUpdate>, LiveCheckError> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let program = OsStr::new("claude");
    run(
        program,
        account,
        home.as_deref(),
        std::env::vars_os(),
        TIMEOUT,
    )
}

fn run(
    program: &OsStr,
    account: &AccountId,
    home: Option<&Path>,
    vars: impl IntoIterator<Item = (OsString, OsString)>,
    timeout: Duration,
) -> Result<Vec<ReadingUpdate>, LiveCheckError> {
    let config_dir = config_dir(account, home);
    let cache = match (config_dir, home) {
        (None, Some(home)) => home.join(".claude.json"),
        _ => account.dir.join(".claude.json"),
    };
    let started = UnixMillis::now();
    let mut child = Child::spawn(command(program, config_dir, vars), timeout)?;
    child.send(&control("1", "initialize"))?;
    child.recv(|line| response(line, "1"))??;
    child.send(&control("2", "get_usage"))?;
    let usage = child.recv(|line| response(line, "2"))??;
    drop(child);
    readings(account, &usage, started, fetched_at(&cache))
}

fn config_dir<'a>(account: &'a AccountId, home: Option<&Path>) -> Option<&'a Path> {
    let default = home.map(|home| home.join(".claude"));
    (default.as_deref() != Some(account.dir.as_path())).then_some(account.dir.as_path())
}

fn command(
    program: &OsStr,
    config_dir: Option<&Path>,
    vars: impl IntoIterator<Item = (OsString, OsString)>,
) -> Command {
    let mut command = Command::new(program);
    command
        .args(ARGS)
        .env_clear()
        .envs(scrub_env(vars, &["CLAUDE", "ANTHROPIC_"]))
        .env("DISABLE_AUTOUPDATER", "1");
    if let Some(dir) = config_dir {
        command.env("CLAUDE_CONFIG_DIR", dir);
    }
    command
}

fn control(id: &str, subtype: &str) -> Value {
    json!({ "type": "control_request", "request_id": id, "request": { "subtype": subtype } })
}

fn response(line: &Value, id: &str) -> Option<Result<Value, LiveCheckError>> {
    let body = line.get("response")?;
    if line["type"] != "control_response" || body["request_id"] != id {
        return None;
    }
    Some(match body["subtype"].as_str() {
        Some("success") => Ok(body["response"].clone()),
        _ => Err(LiveCheckError::BadOutput),
    })
}

fn fetched_at(cache: &Path) -> Option<UnixMillis> {
    let bytes = harness::read_capped(cache, CONFIG_CAP).ok()?;
    let config: Value = serde_json::from_slice(&bytes).ok()?;
    config["cachedUsageUtilization"]["fetchedAtMs"]
        .as_u64()
        .map(UnixMillis)
}

fn readings(
    account: &AccountId,
    usage: &Value,
    started: UnixMillis,
    fetched: Option<UnixMillis>,
) -> Result<Vec<ReadingUpdate>, LiveCheckError> {
    if usage["rate_limits_available"] != true {
        return Err(LiveCheckError::NotLoggedIn);
    }
    let observed_at = match fetched {
        Some(at) if at < started => return Err(LiveCheckError::ServedFromCache),
        Some(at) => at,
        None => started,
    };
    let limits = usage["rate_limits"]
        .as_object()
        .ok_or(LiveCheckError::BadOutput)?;
    let extra = harness::claude::extra_from_value(&usage["rate_limits"]["extra_usage"]);
    Ok(WINDOWS
        .iter()
        .filter_map(|&(key, window, length_s)| {
            let entry = limits.get(key)?;
            let used = entry["utilization_precise"]
                .as_f64()
                .or_else(|| entry["utilization"].as_f64())?;
            let resets_at = entry["resets_at"]
                .as_str()
                .and_then(harness::parse_timestamp)
                .map(|at| ResetTime::Reported { at });
            Some(ReadingUpdate {
                account: account.clone(),
                window,
                length_s: Some(length_s),
                reading: Reading {
                    used: Percent::new(used as f32),
                    resets_at,
                    source: ReadingSource::ClaudeLiveCheck,
                    observed_at,
                },
                extra: extra.clone(),
            })
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::livecheck::fixtures;
    use crate::snapshot::{ExtraUsage, Harness};
    use crate::units::Usd;

    fn account(dir: &Path) -> AccountId {
        AccountId {
            harness: Harness::ClaudeCode,
            dir: dir.to_path_buf(),
        }
    }

    fn check_with(
        usage: &str,
        fetched: &str,
    ) -> (AccountId, Result<Vec<ReadingUpdate>, LiveCheckError>) {
        let dir = tempfile::tempdir().unwrap();
        let program = fixtures().join("fake-claude");
        let account = account(dir.path());
        let vars = [
            ("FIXTURES".into(), fixtures().into()),
            ("USAGE".into(), usage.into()),
            ("FETCHED".into(), fetched.into()),
        ];
        let result = run(
            program.as_os_str(),
            &account,
            None,
            vars,
            Duration::from_secs(10),
        );
        (account, result)
    }

    #[test]
    fn a_fresh_answer_becomes_readings_observed_when_the_cli_fetched_them() {
        let (account, result) = check_with("claude-usage.jsonl", "99999999999999");
        let reading = |used: f32, at: u64| Reading {
            used: Percent::new(used),
            resets_at: Some(ResetTime::Reported { at: UnixMillis(at) }),
            source: ReadingSource::ClaudeLiveCheck,
            observed_at: UnixMillis(99_999_999_999_999),
        };
        assert_eq!(
            result.unwrap(),
            vec![
                ReadingUpdate {
                    account: account.clone(),
                    window: WindowKind::ClaudeFiveHour,
                    length_s: Some(18_000),
                    reading: reading(12.5, 1_893_553_445_678),
                    extra: None,
                },
                ReadingUpdate {
                    account,
                    window: WindowKind::ClaudeSevenDay,
                    length_s: Some(604_800),
                    reading: reading(51.0, 1_893_801_600_000),
                    extra: None,
                },
            ]
        );
    }

    #[test]
    fn extra_usage_in_the_answer_reaches_every_reading_as_the_config_cache_reads_it() {
        let (_, result) = check_with("claude-usage-extra.jsonl", "99999999999999");
        let expected = Some(ExtraUsage {
            used: Usd(3_500_000),
            limit: Some(Usd(20_000_000)),
            resets_at: None,
        });
        let updates = result.unwrap();
        assert_eq!(updates.len(), 2);
        assert!(updates.iter().all(|update| update.extra == expected));
    }

    #[test]
    fn an_answer_fetched_before_the_check_started_is_rejected_as_cached() {
        let usage = json!({ "rate_limits_available": true, "rate_limits": { "five_hour": { "utilization": 3 } } });
        let account = account(Path::new("/c"));
        let check = |fetched| readings(&account, &usage, UnixMillis(10), fetched);
        assert_eq!(
            check(Some(UnixMillis(9))),
            Err(LiveCheckError::ServedFromCache)
        );
        assert_eq!(
            check(Some(UnixMillis(10))).unwrap()[0].reading.observed_at,
            UnixMillis(10)
        );
        assert_eq!(check(None).unwrap()[0].reading.observed_at, UnixMillis(10));
    }

    #[test]
    fn an_account_without_rate_limits_is_signed_out() {
        let (_, result) = check_with("claude-usage-signed-out.jsonl", "");
        assert_eq!(result, Err(LiveCheckError::NotLoggedIn));
    }

    #[test]
    fn the_command_is_locked_down_and_scrubbed() {
        let home = Path::new("/home/u");
        let vars = || {
            [
                ("PATH", "/bin"),
                ("ANTHROPIC_API_KEY", "secret"),
                ("CLAUDE_CONFIG_DIR", "/elsewhere"),
                ("CLAUDECODE", "1"),
            ]
            .map(|(k, v)| (OsString::from(k), OsString::from(v)))
        };
        let envs = |command: &Command| {
            command
                .get_envs()
                .map(|(k, v)| {
                    (
                        k.to_string_lossy().into_owned(),
                        v.map(|v| v.to_string_lossy().into_owned()),
                    )
                })
                .collect::<Vec<_>>()
        };

        let default = account(&home.join(".claude"));
        let locked = command(
            OsStr::new("claude"),
            config_dir(&default, Some(home)),
            vars(),
        );
        assert_eq!(locked.get_args().collect::<Vec<_>>(), ARGS);
        let mut env = envs(&locked);
        env.sort();
        assert_eq!(
            env,
            [("DISABLE_AUTOUPDATER", "1"), ("PATH", "/bin")]
                .map(|(k, v)| (k.to_owned(), Some(v.to_owned())))
        );

        let work = account(&home.join(".claude-work"));
        let locked = command(OsStr::new("claude"), config_dir(&work, Some(home)), vars());
        assert!(envs(&locked).contains(&(
            "CLAUDE_CONFIG_DIR".to_owned(),
            Some("/home/u/.claude-work".to_owned())
        )));
    }
}

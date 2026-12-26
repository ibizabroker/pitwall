use std::ffi::{OsStr, OsString};
use std::process::Command;
use std::time::Duration;

use serde_json::{Value, json};

use super::{Child, TIMEOUT, scrub_env};
use crate::collector::ReadingUpdate;
use crate::snapshot::{AccountId, LiveCheckError, Reading, ReadingSource, ResetTime, WindowKind};
use crate::units::{Percent, UnixMillis};

pub fn check(account: &AccountId) -> Result<Vec<ReadingUpdate>, LiveCheckError> {
    run(OsStr::new("codex"), account, std::env::vars_os(), TIMEOUT)
}

fn run(
    program: &OsStr,
    account: &AccountId,
    vars: impl IntoIterator<Item = (OsString, OsString)>,
    timeout: Duration,
) -> Result<Vec<ReadingUpdate>, LiveCheckError> {
    let mut child = Child::spawn(command(program, account, vars), timeout)?;
    let client = json!({ "name": "pitwall", "version": env!("CARGO_PKG_VERSION") });
    child.send(&request(1, "initialize", json!({ "clientInfo": client })))?;
    child.recv(|line| response(line, 1))??;
    child.send(&json!({ "jsonrpc": "2.0", "method": "initialized" }))?;
    child.send(&request(2, "account/read", json!({})))?;
    let signed_in = child.recv(|line| response(line, 2))??;
    if signed_in["account"].is_null() {
        return Err(LiveCheckError::NotLoggedIn);
    }
    child.send(&request(3, "account/rateLimits/read", Value::Null))?;
    let limits = child.recv(|line| response(line, 3))??;
    let observed_at = UnixMillis::now();
    drop(child);
    readings(account, &limits, observed_at)
}

fn command(
    program: &OsStr,
    account: &AccountId,
    vars: impl IntoIterator<Item = (OsString, OsString)>,
) -> Command {
    let mut command = Command::new(program);
    command
        .args(["-c", "features.plugins=false", "app-server"])
        .env_clear()
        .envs(scrub_env(vars, &["CODEX_", "OPENAI_"]))
        .env("CODEX_HOME", &account.dir);
    command
}

fn request(id: u64, method: &str, params: Value) -> Value {
    let mut message = json!({ "jsonrpc": "2.0", "id": id, "method": method });
    if !params.is_null() {
        message["params"] = params;
    }
    message
}

fn response(line: &Value, id: u64) -> Option<Result<Value, LiveCheckError>> {
    if line["id"] != id || line.get("method").is_some() {
        return None;
    }
    Some(match line.get("result") {
        Some(result) => Ok(result.clone()),
        None => Err(LiveCheckError::BadOutput),
    })
}

fn readings(
    account: &AccountId,
    result: &Value,
    observed_at: UnixMillis,
) -> Result<Vec<ReadingUpdate>, LiveCheckError> {
    let own = |limits: &&Value| match &limits["limitId"] {
        Value::Null => true,
        Value::String(id) => id.is_empty() || id == "codex",
        _ => false,
    };
    let limits = Some(&result["rateLimitsByLimitId"]["codex"])
        .filter(|limits| limits.is_object())
        .or_else(|| {
            Some(&result["rateLimits"])
                .filter(|l| l.is_object())
                .filter(own)
        })
        .ok_or(LiveCheckError::BadOutput)?;
    Ok([
        ("primary", WindowKind::CodexPrimary),
        ("secondary", WindowKind::CodexSecondary),
    ]
    .into_iter()
    .filter_map(|(key, window)| {
        let entry = &limits[key];
        let used = entry["usedPercent"].as_f64()?;
        let length_s = entry["windowDurationMins"]
            .as_u64()
            .and_then(|minutes| u32::try_from(minutes.checked_mul(60)?).ok());
        let resets_at = entry["resetsAt"]
            .as_u64()
            .map(|seconds| ResetTime::Reported {
                at: UnixMillis(seconds.saturating_mul(1000)),
            });
        Some(ReadingUpdate {
            account: account.clone(),
            window,
            length_s,
            reading: Reading {
                used: Percent::new(used as f32),
                resets_at,
                source: ReadingSource::CodexLiveCheck,
                observed_at,
            },
            extra: None,
        })
    })
    .collect())
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::livecheck::fixtures;
    use crate::snapshot::Harness;

    fn check_with(
        account_fixture: &str,
    ) -> (AccountId, Result<Vec<ReadingUpdate>, LiveCheckError>) {
        let dir = tempfile::tempdir().unwrap();
        let program = fixtures().join("fake-codex");
        let account = AccountId {
            harness: Harness::Codex,
            dir: dir.path().to_path_buf(),
        };
        let vars = [
            ("FIXTURES".into(), fixtures().into()),
            ("ACCOUNT".into(), account_fixture.into()),
        ];
        let result = run(program.as_os_str(), &account, vars, Duration::from_secs(10));
        (account, result)
    }

    #[test]
    fn the_plan_limits_become_readings_and_other_limit_ids_are_ignored() {
        let (account, result) = check_with("codex-account.jsonl");
        let updates = result.unwrap();
        let summary: Vec<_> = updates
            .iter()
            .map(|u| {
                (
                    u.window,
                    u.length_s,
                    u.reading.used,
                    u.reading.resets_at.clone(),
                    u.reading.source,
                )
            })
            .collect();
        let reported = |seconds: u64| {
            Some(ResetTime::Reported {
                at: UnixMillis(seconds * 1000),
            })
        };
        assert_eq!(
            summary,
            vec![
                (
                    WindowKind::CodexPrimary,
                    Some(18_000),
                    Percent::new(42.5),
                    reported(1_893_456_000),
                    ReadingSource::CodexLiveCheck
                ),
                (
                    WindowKind::CodexSecondary,
                    Some(604_800),
                    Percent::new(7.0),
                    reported(1_894_000_000),
                    ReadingSource::CodexLiveCheck
                ),
            ]
        );
        assert!(updates.iter().all(|u| u.account == account));
    }

    #[test]
    fn an_account_that_is_not_signed_in_is_reported_as_such() {
        let (_, result) = check_with("codex-account-signed-out.jsonl");
        assert_eq!(result, Err(LiveCheckError::NotLoggedIn));
    }

    #[test]
    fn the_command_points_codex_home_at_the_account() {
        let account = AccountId {
            harness: Harness::Codex,
            dir: Path::new("/home/u/.codex-work").into(),
        };
        let vars = [
            ("PATH", "/bin"),
            ("CODEX_HOME", "/elsewhere"),
            ("OPENAI_API_KEY", "secret"),
        ]
        .map(|(k, v)| (OsString::from(k), OsString::from(v)));
        let locked = command(OsStr::new("codex"), &account, vars);
        assert_eq!(
            locked.get_args().collect::<Vec<_>>(),
            ["-c", "features.plugins=false", "app-server"]
        );
        let mut env: Vec<_> = locked
            .get_envs()
            .map(|(k, v)| (k.to_owned(), v.map(OsStr::to_owned)))
            .collect();
        env.sort();
        assert_eq!(
            env,
            [("CODEX_HOME", "/home/u/.codex-work"), ("PATH", "/bin")]
                .map(|(k, v)| (OsString::from(k), Some(OsString::from(v))))
        );
    }
}

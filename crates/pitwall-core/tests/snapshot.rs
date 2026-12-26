use pitwall_core::ViewSettings;
use pitwall_core::protocol::{Reply, Response};
use pitwall_core::snapshot::{
    Harness, MemoryPressure, PressureLevel, SCHEMA, Snapshot, TerminalApp, Threshold, WindowKind,
};
use pitwall_core::units::Pid;
use serde_json::Value;

const FIXTURE: &str = include_str!("fixtures/snapshot-v1.json");

fn fixture() -> Snapshot {
    serde_json::from_str(FIXTURE).expect("the fixture is a schema 1 Snapshot")
}

fn pids<'a>(processes: impl IntoIterator<Item = &'a pitwall_core::snapshot::Process>) -> Vec<Pid> {
    processes
        .into_iter()
        .map(|process| process.key.pid)
        .collect()
}

#[test]
fn fixture_round_trips_without_losing_or_renaming_a_field() {
    let snapshot = fixture();
    assert_eq!(snapshot.schema, SCHEMA);

    let written: Value = serde_json::from_str(&serde_json::to_string(&snapshot).unwrap()).unwrap();
    let original: Value = serde_json::from_str(FIXTURE).unwrap();
    assert_eq!(written, original);
}

#[test]
fn unknown_fields_and_variants_from_a_newer_daemon_are_tolerated() {
    let mut newer: Value = serde_json::from_str(FIXTURE).unwrap();
    newer["disks"] = serde_json::json!([{ "mount": "/" }]);
    newer["sessions"][0]["harness"] = "gemini_cli".into();
    newer["sessions"][0]["terminal"]["app"] = serde_json::json!({ "kind": "hyper", "tab": 3 });
    newer["usage"][0]["windows"][0]["kind"] = "claude_one_hour".into();
    newer["events"][0]["kind"] = serde_json::json!({ "kind": "disk_full", "mount": "/" });

    let snapshot: Snapshot = serde_json::from_value(newer).expect("a newer Snapshot still parses");

    assert_eq!(snapshot.sessions[0].harness, Harness::Unknown);
    let terminal = snapshot.sessions[0].terminal.as_ref().unwrap();
    assert_eq!(terminal.app, TerminalApp::Unknown);
    assert_eq!(snapshot.usage[0].windows[0].kind, WindowKind::Unknown);
    assert_eq!(
        snapshot.events[0].kind,
        pitwall_core::snapshot::EventKind::Unknown
    );
}

#[test]
fn orphans_are_the_descendants_of_ended_sessions() {
    assert_eq!(pids(fixture().orphans()), [Pid(6410)]);
}

#[test]
fn waiting_sessions_come_longest_wait_first() {
    let snapshot = fixture();
    let agents: Vec<Pid> = snapshot
        .waiting()
        .iter()
        .map(|session| session.agent.pid)
        .collect();
    assert_eq!(agents, [Pid(5200), Pid(4700)]);
}

#[test]
fn alert_is_the_most_severe_enabled_threshold_reached() {
    let snapshot = fixture();
    assert_eq!(snapshot.alert(&Threshold::ALL), Some(Threshold::P90));
    assert_eq!(
        snapshot.alert(&[Threshold::P50, Threshold::P100]),
        Some(Threshold::P50)
    );
    assert_eq!(snapshot.alert(&[Threshold::P100]), None);
}

#[test]
fn binding_window_ignores_renewed_windows() {
    let snapshot = fixture();
    let claude = &snapshot.usage[0];
    assert_eq!(
        claude.binding().map(|window| window.kind),
        Some(WindowKind::ClaudeSevenDay)
    );
    assert!(snapshot.usage[1].binding().is_none());
}

#[test]
fn memory_pressure_maps_to_one_level() {
    let memory = fixture().system.memory.unwrap();
    assert_eq!(memory.pressure.level(), Some(PressureLevel::Warning));

    let level = |scarce: &str, some: f32, full: f32| {
        let stall = format!(r#"{{"some_10s":{some},"some_60s":0,"full_10s":{full}}}"#);
        let text = format!(r#"{{"kind":"stall","stall":{stall}{scarce}}}"#);
        serde_json::from_str::<MemoryPressure>(&text)
            .unwrap()
            .level()
            .unwrap()
    };
    let scarce = r#","scarce":true"#;
    assert_eq!(level(scarce, 87.0, 10.0), PressureLevel::Critical);
    assert_eq!(level(scarce, 10.0, 9.0), PressureLevel::Warning);
    assert_eq!(level(scarce, 9.0, 9.0), PressureLevel::Normal);
    assert_eq!(level("", 87.0, 87.0), PressureLevel::Normal);
}

#[test]
fn redact_drops_arguments_and_emails_unless_the_view_asks_for_them() {
    let mut hidden = fixture();
    hidden.redact(&ViewSettings::default());
    assert!(hidden.processes.rows.iter().all(|row| row.args.is_none()));
    assert!(hidden.processes.rows.iter().any(|row| row.argc > 0));
    assert!(hidden.usage.iter().all(|account| account.email.is_none()));

    let mut shown = fixture();
    shown.redact(&ViewSettings {
        show_account_email: true,
        full_cmd: true,
        line_format: None,
    });
    assert_eq!(shown, fixture());
}

#[test]
fn a_snapshot_reply_carries_version_and_schema_beside_the_payload() {
    let reply = Reply {
        daemon_version: "0.0.0".into(),
        schema: SCHEMA,
        body: Response::Snapshot {
            snapshot: Box::new(fixture()),
        },
    };

    let line = serde_json::to_string(&reply).unwrap();

    assert!(line.starts_with(r#"{"daemon_version":"0.0.0","schema":1,"body":{"type":"snapshot","#));
    assert!(!line.contains('\n'));
    assert_eq!(serde_json::from_str::<Reply>(&line).unwrap(), reply);
}

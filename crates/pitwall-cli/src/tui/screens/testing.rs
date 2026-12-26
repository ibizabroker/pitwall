use pitwall_core::Snapshot;

pub fn fixture() -> Snapshot {
    serde_json::from_str(include_str!(
        "../../../../pitwall-core/tests/fixtures/snapshot-v1.json"
    ))
    .expect("the fixture is a schema 1 Snapshot")
}

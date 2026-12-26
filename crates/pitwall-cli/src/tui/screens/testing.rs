use pitwall_core::Snapshot;
use pitwall_core::units::UnixMillis;
use ratatui::layout::Rect;

use super::World;
use crate::config::Config;
use crate::tui::History;
use crate::tui::ui::{Ui, testing};

pub fn fixture() -> Snapshot {
    serde_json::from_str(include_str!(
        "../../../../pitwall-core/tests/fixtures/snapshot-v1.json"
    ))
    .expect("the fixture is a schema 1 Snapshot")
}

pub fn config() -> Config {
    Config::default()
}

pub fn with_world(test: impl FnOnce(&World)) {
    let (snapshot, config) = (fixture(), config());
    let mut history = History::default();
    for (second, busy) in (0u64..).zip([12.0, 18.0, 25.0, 61.0, 88.0, 54.0]) {
        let at = UnixMillis(snapshot.taken_at.0 - 60_000 + second * 1000);
        history.cpu.push(at, busy);
    }
    test(&World {
        snapshot: &snapshot,
        history: &history,
        config: &config,
        me: 501,
    });
}

pub fn sweep(draw: impl Fn(&mut Ui, Rect, &World)) {
    with_world(|world| testing::sweep(testing::Kind::Page, |ui, area| draw(ui, area, world)));
}

pub fn sweep_dialog(draw: impl Fn(&mut Ui, Rect, &World)) {
    with_world(|world| testing::sweep(testing::Kind::Dialog, |ui, area| draw(ui, area, world)));
}

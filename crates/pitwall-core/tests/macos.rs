#![cfg(target_os = "macos")]

use std::sync::Arc;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use pitwall_core::Partial;
use pitwall_core::collector::{Attention, Demand};
use pitwall_core::platform::macos::macmon;
use pitwall_core::scheduler::{DemandCell, Msg};

fn demand(attention: Attention) -> Demand {
    Demand {
        attention,
        ..Demand::default()
    }
}

fn drain_for(rx: &Receiver<Msg>, how_long: Duration) -> Vec<Partial> {
    let end = Instant::now() + how_long;
    let mut out = Vec::new();
    while let Some(left) = end.checked_duration_since(Instant::now()) {
        match rx.recv_timeout(left) {
            Ok(Msg::Partial(partial)) => out.push(partial),
            Ok(_) => {}
            Err(_) => break,
        }
    }
    out
}

#[test]
#[ignore = "reads this Mac's power, thermal, GPU and fan sensors"]
fn macmon_reports_real_readings_and_pauses_without_demand() {
    let (tx, rx) = mpsc::channel();
    let cell = Arc::new(DemandCell::new(demand(Attention::Focused)));
    let handle = macmon::spawn(tx, Arc::clone(&cell), Arc::default());

    let partials = drain_for(&rx, Duration::from_millis(4_500));
    let power = partials.iter().find_map(|p| match p {
        Partial::Power(power) => Some(power),
        _ => None,
    });
    let power = power.expect("a power sample within two windows");
    assert!(power.cpu.is_some_and(|w| w.0 > 0.0), "{power:?}");
    assert!(power.system.is_some(), "{power:?}");
    let thermal = partials.iter().find_map(|p| match p {
        Partial::Thermal(thermal) => Some(thermal),
        _ => None,
    });
    assert!(
        thermal.and_then(|t| t.hottest.as_ref()).is_some(),
        "{thermal:?}"
    );
    assert!(partials.iter().any(|p| matches!(p, Partial::Gpus { .. })));
    assert!(partials.iter().any(|p| matches!(p, Partial::Fans(_))));

    cell.set(demand(Attention::None));
    handle.thread().unpark();
    drain_for(&rx, Duration::from_millis(300));
    assert_eq!(drain_for(&rx, Duration::from_secs(3)), vec![]);

    cell.set(demand(Attention::Focused));
    handle.thread().unpark();
    let resumed = drain_for(&rx, Duration::from_millis(2_500));
    assert!(resumed.iter().any(|p| matches!(p, Partial::Power(_))));
}

#[cfg(test)]
pub mod testing;

pub mod words;

use pitwall_core::Snapshot;
use pitwall_core::snapshot::{Os, ProcScope};
use pitwall_core::units::{Cores, UnixMillis};
use ratatui::layout::Rect;

use super::History;
use super::ui::{Tone, Ui, layout};
use crate::config::Config;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    Machine,
    Agents,
    Processes,
    Limits,
    Activity,
}

impl View {
    pub const ALL: [(View, &'static str); 5] = [
        (View::Machine, "Machine"),
        (View::Agents, "Agents"),
        (View::Processes, "Processes"),
        (View::Limits, "Limits"),
        (View::Activity, "Activity"),
    ];
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Overlay {
    Settings,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Screen {
    Tab(View),

    Settings,
}

impl From<Overlay> for Screen {
    fn from(overlay: Overlay) -> Self {
        match overlay {
            Overlay::Settings => Self::Settings,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Demand {
    pub processes: ProcScope,
    pub usage: bool,
}

impl Demand {
    pub const SESSIONS: Demand = Demand {
        processes: ProcScope::SessionsOnly,
        usage: false,
    };
}

pub struct World<'a> {
    pub snapshot: &'a Snapshot,
    pub history: &'a History,
    pub config: &'a Config,
    pub me: u32,
}

impl World<'_> {
    pub fn now(&self) -> UnixMillis {
        self.snapshot.taken_at
    }

    pub fn place(&self) -> &'static str {
        match self.snapshot.host.os {
            Os::Macos => "this Mac",
            _ => "this computer",
        }
    }

    pub fn share(&self, cores: Cores) -> f32 {
        let all = f32::from(self.snapshot.host.logical_cores.max(1));
        (cores.0 / all * 100.0).clamp(0.0, 100.0)
    }

    pub fn processor(&self, cores: Cores) -> String {
        match self.share(cores) {
            share if share > 0.0 && share < 0.5 => "<1%".into(),
            share => format!("{}%", share.round()),
        }
    }
}

pub fn not_ready(ui: &mut Ui, area: Rect) {
    ui.text(
        layout::row(area, 0),
        "This page is not ready yet.",
        Tone::Mute,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn processor_use_is_a_share_of_the_whole_computer() {
        testing::with_world(|world| {
            assert_eq!(world.snapshot.host.logical_cores, 14);
            let said = |cores| world.processor(Cores(cores));
            assert_eq!(said(7.0), "50%");
            assert_eq!(said(0.14), "1%");
            assert_eq!(said(0.01), "<1%", "a little is not nothing");
            assert_eq!(said(0.07), "1%", "half of one is not nothing");
            assert_eq!(said(0.0), "0%");
            assert_eq!(said(20.0), "100%");
        });
    }
}

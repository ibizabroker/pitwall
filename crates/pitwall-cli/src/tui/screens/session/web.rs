use pitwall_core::snapshot::{BindScope, Os, Session};
use ratatui::layout::Rect;

use super::kit::{self, Item};
use crate::tui::screens::{World, words};
use crate::tui::ui::{Surface, Tone, Ui, layout};

pub const LIST: &str = "addresses";

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Reach {
    ThisComputer,
    Unsure,
    Network,
}

#[derive(Debug, PartialEq, Eq)]
struct Address {
    port: u16,
    reach: Reach,
    local: bool,
    agents_own: bool,
}

impl Address {
    fn rows(&self) -> u16 {
        if self.reach == Reach::Network { 3 } else { 2 }
    }

    fn name(&self, agent: &str) -> String {
        if self.agents_own {
            format!("Port {}, used by {agent}", self.port)
        } else if self.local {
            format!("localhost:{}", self.port)
        } else {
            format!("Port {}", self.port)
        }
    }
}

fn addresses(session: &Session) -> Vec<Address> {
    let mut found: Vec<Address> = Vec::new();
    for port in &session.ports {
        let agents_own = port.owner == session.agent;
        let reach = match port.scope {
            BindScope::Loopback => Reach::ThisComputer,
            BindScope::AllInterfaces | BindScope::OneInterface => Reach::Network,
            BindScope::Unknown => Reach::Unsure,
        };
        let local = matches!(port.scope, BindScope::Loopback | BindScope::AllInterfaces);
        match found.iter_mut().find(|address| address.port == port.port) {
            Some(known) => {
                known.reach = known.reach.max(reach);
                known.local |= local;
                known.agents_own &= agents_own;
            }
            None => found.push(Address {
                port: port.port,
                reach,
                local,
                agents_own,
            }),
        }
    }
    found.sort_by_key(|a| (a.agents_own, std::cmp::Reverse(a.reach), a.port));
    found
}

pub fn height(session: &Session) -> u16 {
    let addresses = addresses(session);
    let rows: u16 = addresses.iter().map(|address| address.rows() + 1).sum();
    4 + rows.saturating_sub(1).max(1)
}

pub fn draw(ui: &mut Ui, area: Rect, session: &Session, world: &World) {
    let inner = ui.card(area, Surface::Card);
    let (head, list) = layout::top(inner, 2);
    let title = layout::row(head, 0);
    ui.text(title, "Web addresses", Tone::Ink.bold());
    let addresses = addresses(session);
    if addresses.is_empty() {
        ui.text(list, "None right now.", Tone::Mute);
        return;
    }
    let items = addresses.iter().map(|address| Item {
        rows: address.rows(),
        action: None,
        picked: false,
    });
    let items: Vec<Item> = items.collect();
    let list = Rect {
        x: list.x.saturating_sub(1),
        width: list.width + 2,
        ..list
    };
    let agent = words::agent_name(session.harness);
    let only = match world.snapshot.host.os {
        Os::Macos => "Only on this Mac",
        _ => "Only on this computer",
    };
    kit::stack(ui, list, LIST, 1, items, |ui, index, row| {
        let address = &addresses[index];
        let row = layout::right(layout::left(row, 1).1, 1).0;
        ui.text(layout::row(row, 0), &address.name(agent), Tone::Sky);
        let below = layout::row(row, 1);
        match address.reach {
            Reach::Network => {
                ui.text(below, "Open to your network", Tone::Flag.bold());
                ui.text(
                    layout::row(row, 2),
                    "Other devices can reach it",
                    Tone::Mute,
                );
            }
            Reach::ThisComputer => {
                ui.text(below, only, Tone::Mute);
            }
            Reach::Unsure => {
                ui.text(below, "Not sure who can reach it", Tone::Mute);
            }
        }
    });
}

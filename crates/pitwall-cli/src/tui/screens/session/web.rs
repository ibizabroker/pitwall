use std::path::PathBuf;

use pitwall_core::snapshot::{BindScope, Os, Session};
use ratatui::layout::Rect;

use super::kit::{self, Item};
use super::{Msg, State};
use crate::tui::actions::Action;
use crate::tui::errands::{About, News, Stage};
use crate::tui::screens::{World, words};
use crate::tui::ui::{Kind, Surface, Tone, Ui, layout};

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

    fn visit(&self, state: &State) -> Option<Action> {
        let can = self.local && !self.agents_own && state.browser.is_some();
        can.then_some(Action::OneSession(Msg::Visit(self.port)))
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

pub fn draw(ui: &mut Ui, area: Rect, session: &Session, state: &State, world: &World) {
    let inner = ui.card(area, Surface::Card);
    let (head, list) = layout::top(inner, 2);
    let title = layout::row(head, 0);
    ui.text(title, "Web addresses", Tone::Ink.bold());
    let addresses = addresses(session);
    if addresses.is_empty() {
        ui.text(list, "None right now.", Tone::Mute);
        return;
    }
    let visited =
        |news: &&News| matches!(news.about, About::Visit(agent, _) if agent == session.agent);
    if let Some(news) = state.told.as_ref().filter(visited) {
        let tone = match news.stage {
            Stage::Busy | Stage::Done => Tone::Mint,
            Stage::Failed => Tone::Red,
        };
        let at = layout::row(head, 1);
        ui.text(at, &news.said, tone);
        ui.told(at);
    }
    let items = addresses.iter().map(|address| Item {
        rows: address.rows(),
        action: address.visit(state),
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
        let (name, link) = layout::right(layout::row(row, 0), 5);
        ui.text(layout::right(name, 1).0, &address.name(agent), Tone::Sky);
        if let Some(action) = address.visit(state) {
            ui.button(link, "Visit", Kind::Link, action);
        }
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

pub fn browser(os: Os, var: impl Fn(&str) -> Option<String>) -> Option<PathBuf> {
    let set = |name: &str| var(name).is_some_and(|value| !value.is_empty());
    if set("SSH_CONNECTION") || set("SSH_TTY") {
        return None;
    }
    match os {
        Os::Macos => Some("/usr/bin/open".into()),
        Os::Linux if set("DISPLAY") || set("WAYLAND_DISPLAY") => {
            let path = var("PATH")?;
            std::env::split_paths(&path)
                .map(|dir| dir.join("xdg-open"))
                .find(|tool| tool.is_absolute() && tool.is_file())
        }
        _ => None,
    }
}

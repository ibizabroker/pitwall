use std::net::IpAddr;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::process::ProcKey;
use super::usage::AccountId;
use crate::units::{UnixMillis, Usd, lossy_path};

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum Harness {
    ClaudeCode,
    Codex,
    #[serde(rename = "opencode")]
    OpenCode,
    #[serde(other)]
    Unknown,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Session {
    pub agent: ProcKey,
    pub harness: Harness,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account: Option<AccountId>,
    #[serde(serialize_with = "lossy_path")]
    pub cwd: PathBuf,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repo: Option<Repo>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transcript: Option<Transcript>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reading_transcript: bool,
    pub state: SessionState,
    pub descendants: Vec<ProcKey>,
    pub ports: Vec<Port>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub terminal: Option<TerminalRef>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SessionState {
    Live {
        activity: Activity,
    },
    Ended {
        ended_at: UnixMillis,
    },
    #[serde(other)]
    Unknown,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Activity {
    Working {
        since: UnixMillis,
    },
    Waiting {
        since: UnixMillis,
        reason: WaitReason,
    },
    #[serde(other)]
    Unknown,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum WaitReason {
    Permission,
    TurnDone,
    #[serde(other)]
    Unknown,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Repo {
    #[serde(serialize_with = "lossy_path")]
    pub root: PathBuf,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Transcript {
    pub session_id: String,
    #[serde(serialize_with = "lossy_path")]
    pub path: PathBuf,
    pub last_write: UnixMillis,
    pub tokens: TokenTotals,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cost: Option<Cost>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unpriced: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub today: Option<Today>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Today {
    pub since: UnixMillis,
    pub tokens: TokenTotals,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cost: Option<Cost>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unpriced: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TokenTotals {
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub cache_write_1h: u64,
}

fn is_zero(tokens: &u64) -> bool {
    *tokens == 0
}

impl TokenTotals {
    pub fn saturating_add(self, other: Self) -> Self {
        self.zip(other, u64::saturating_add)
    }

    pub fn saturating_sub(self, other: Self) -> Self {
        self.zip(other, u64::saturating_sub)
    }

    fn zip(self, other: Self, op: fn(u64, u64) -> u64) -> Self {
        Self {
            input: op(self.input, other.input),
            output: op(self.output, other.output),
            cache_read: op(self.cache_read, other.cache_read),
            cache_write: op(self.cache_write, other.cache_write),
            cache_write_1h: op(self.cache_write_1h, other.cache_write_1h),
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Cost {
    pub usd: Usd,
    pub basis: CostBasis,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum CostBasis {
    PriceTable,
    Reported,
    ReportedThenPriced,
    #[serde(other)]
    Unknown,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Port {
    pub port: u16,
    pub addr: IpAddr,
    pub scope: BindScope,
    pub owner: ProcKey,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum BindScope {
    Loopback,
    AllInterfaces,
    OneInterface,
    #[serde(other)]
    Unknown,
}

impl Port {
    pub fn new(port: u16, addr: IpAddr, owner: ProcKey) -> Self {
        let scope = if addr.is_loopback() {
            BindScope::Loopback
        } else if addr.is_unspecified() {
            BindScope::AllInterfaces
        } else {
            BindScope::OneInterface
        };
        Self {
            port,
            addr,
            scope,
            owner,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct TerminalRef {
    pub app: TerminalApp,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mux: Option<Mux>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tty: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Mux {
    Tmux {
        #[serde(serialize_with = "lossy_path")]
        socket: PathBuf,
        pane: String,
    },
    Zellij {
        session: String,
        pane: u32,
    },
    Screen {
        sty: String,
        window: u32,
    },
    #[serde(other)]
    Unknown,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TerminalApp {
    Rex {
        block: String,
    },
    Iterm2 {
        session_id: String,
    },
    Ghostty,
    #[serde(rename = "wezterm")]
    WezTerm {
        pane: u64,
    },
    Kitty {
        window: u64,
        #[serde(skip_serializing_if = "Option::is_none")]
        listen_on: Option<String>,
    },
    AppleTerminal,
    Konsole {
        service: String,
        session: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        window: Option<String>,
    },
    Alacritty {
        #[serde(skip_serializing_if = "Option::is_none")]
        window_id: Option<u64>,
    },
    Warp,
    #[serde(rename = "vscode")]
    VsCode {
        fork: String,
    },
    #[serde(rename = "jetbrains")]
    JetBrains,
    GnomeTerminal,
    #[serde(other)]
    Unknown,
}

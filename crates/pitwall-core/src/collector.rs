use std::fmt;
use std::net::IpAddr;
use std::path::PathBuf;
use std::time::{Duration, Instant};

pub use crate::harness::split::ModelUse;
use crate::snapshot::{
    AccountId, Battery, Cpu, ExtraUsage, Fans, Gpu, GpuVendor, Harness, LiveCheckState, Memory,
    Network, Power, ProcKey, ProcScope, Process, Reading, TerminalRef, Thermal, TokenTotals,
    WindowKind,
};
use crate::units::{Pid, UnixMillis, Usd};

pub trait Collector: Send {
    fn name(&self) -> &'static str;

    fn cadence(&self, demand: &Demand) -> Option<Duration>;

    fn set_interval(&mut self, _interval: Duration) {}

    fn set_priming(&mut self, _priming: bool) {}

    fn sample(&mut self, ctx: &Ctx, out: &mut Vec<Partial>) -> Result<(), CollectError>;
}

pub struct Ctx<'a> {
    pub now: Instant,
    pub wall: UnixMillis,
    pub dt: Option<Duration>,
    pub agent_dirs: &'a [(Harness, PathBuf)],
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CollectError {
    Unsupported,
    Transient(String),
}

impl fmt::Display for CollectError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unsupported => f.write_str("not supported on this machine"),
            Self::Transient(detail) => f.write_str(detail),
        }
    }
}

impl std::error::Error for CollectError {}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Demand {
    pub attention: Attention,
    pub processes: ProcScope,
    pub usage_visible: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Attention {
    #[default]
    None,
    Polled,
    Unfocused,
    Focused,
}

impl Demand {
    pub fn interval(&self, focused: Duration, background: Duration) -> Option<Duration> {
        match self.attention {
            Attention::None => None,
            Attention::Polled | Attention::Unfocused => Some(background),
            Attention::Focused => Some(focused),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Partial {
    Cpu(Cpu),
    Memory(Memory),
    Gpus {
        vendor: GpuVendor,
        gpus: Vec<Gpu>,
    },
    Power(Power),
    Thermal(Thermal),
    Fans(Fans),
    Battery(Option<Battery>),
    Network(Network),
    Processes(ProcessSample),
    Listeners(Vec<Listener>),
    Transcripts {
        harness: Harness,
        rows: Vec<TranscriptState>,
    },
    TranscriptClaims(Vec<TranscriptClaim>),
    Accounts {
        harness: Harness,
        rows: Vec<AccountInfo>,
    },
    Readings(Vec<ReadingUpdate>),
    LiveCheck {
        account: AccountId,
        state: LiveCheckState,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct ProcessSample {
    pub at: UnixMillis,
    pub rows: Vec<Process>,
    pub agents: Vec<AgentProc>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AgentProc {
    pub key: ProcKey,
    pub harness: Harness,
    pub cwd: PathBuf,
    pub config_dir: Option<PathBuf>,
    pub terminal: Option<TerminalRef>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Listener {
    pub port: u16,
    pub addr: IpAddr,
    pub owner: ProcKey,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TranscriptState {
    pub account: AccountId,
    pub session_id: String,
    pub path: PathBuf,
    pub cwd: Option<PathBuf>,
    pub first_record_at: Option<UnixMillis>,
    pub last_write: UnixMillis,
    pub tail: Tail,
    pub tail_at: Option<UnixMillis>,
    pub tokens: TokenTotals,
    pub tokens_by_model: Vec<ModelUse>,
    pub model: Option<String>,
    pub reported_cost: Option<Usd>,
    pub own_cost: Option<OwnCost>,
    pub reading: bool,
    pub today: Option<DayUsage>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct OwnCost {
    pub usd: Usd,
    pub since: Vec<ModelUse>,
    pub today: Option<OwnToday>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct OwnToday {
    pub grown: Usd,
    pub shown: Vec<ModelUse>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DayUsage {
    pub since: UnixMillis,
    pub tokens: TokenTotals,
    pub tokens_by_model: Vec<ModelUse>,
    pub reported_cost: Option<Usd>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TranscriptClaim {
    pub account: AccountId,
    pub pid: Pid,
    pub session_id: String,
    pub written_at: UnixMillis,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tail {
    TurnEnded,
    ToolCallPending,
    InProgress,
    Unknown,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AccountInfo {
    pub id: AccountId,
    pub email: Option<String>,
    pub plan: Option<String>,
    pub extra: Option<ExtraUsage>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ReadingUpdate {
    pub account: AccountId,
    pub window: WindowKind,
    pub length_s: Option<u32>,
    pub reading: Reading,
    pub extra: Option<ExtraUsage>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AllowedEnv {
    pub term_program: Option<String>,
    pub terminal_emulator: Option<String>,
    pub tmux: Option<String>,
    pub tmux_pane: Option<String>,
    pub zellij_session_name: Option<String>,
    pub zellij_pane_id: Option<String>,
    pub sty: Option<String>,
    pub window: Option<String>,
    pub rex_block: Option<String>,
    pub rex_server: Option<String>,
    pub iterm_session_id: Option<String>,
    pub wezterm_pane: Option<String>,
    pub kitty_window_id: Option<String>,
    pub kitty_listen_on: Option<String>,
    pub konsole_dbus_service: Option<String>,
    pub konsole_dbus_session: Option<String>,
    pub konsole_dbus_window: Option<String>,
    pub alacritty_window_id: Option<String>,
    pub gnome_terminal_screen: Option<String>,
    pub claude_config_dir: Option<String>,
    pub codex_home: Option<String>,
}

impl AllowedEnv {
    pub fn from_vars<K, V>(vars: impl IntoIterator<Item = (K, V)>) -> Self
    where
        K: AsRef<str>,
        V: Into<String>,
    {
        let mut env = Self::default();
        for (key, value) in vars {
            let slot = match key.as_ref() {
                "TERM_PROGRAM" => &mut env.term_program,
                "TERMINAL_EMULATOR" => &mut env.terminal_emulator,
                "TMUX" => &mut env.tmux,
                "TMUX_PANE" => &mut env.tmux_pane,
                "ZELLIJ_SESSION_NAME" => &mut env.zellij_session_name,
                "ZELLIJ_PANE_ID" => &mut env.zellij_pane_id,
                "STY" => &mut env.sty,
                "WINDOW" => &mut env.window,
                "REX_BLOCK" => &mut env.rex_block,
                "REX_SERVER" => &mut env.rex_server,
                "ITERM_SESSION_ID" => &mut env.iterm_session_id,
                "WEZTERM_PANE" => &mut env.wezterm_pane,
                "KITTY_WINDOW_ID" => &mut env.kitty_window_id,
                "KITTY_LISTEN_ON" => &mut env.kitty_listen_on,
                "KONSOLE_DBUS_SERVICE" => &mut env.konsole_dbus_service,
                "KONSOLE_DBUS_SESSION" => &mut env.konsole_dbus_session,
                "KONSOLE_DBUS_WINDOW" => &mut env.konsole_dbus_window,
                "ALACRITTY_WINDOW_ID" => &mut env.alacritty_window_id,
                "GNOME_TERMINAL_SCREEN" => &mut env.gnome_terminal_screen,
                "CLAUDE_CONFIG_DIR" => &mut env.claude_config_dir,
                "CODEX_HOME" => &mut env.codex_home,
                _ => continue,
            };
            *slot = Some(value.into());
        }
        env
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn demand_interval_pauses_without_a_viewer_and_slows_in_the_background() {
        let fast = Duration::from_secs(1);
        let slow = Duration::from_secs(5);
        let with = |attention| Demand {
            attention,
            ..Demand::default()
        };

        assert_eq!(with(Attention::None).interval(fast, slow), None);
        assert_eq!(with(Attention::Polled).interval(fast, slow), Some(slow));
        assert_eq!(with(Attention::Unfocused).interval(fast, slow), Some(slow));
        assert_eq!(with(Attention::Focused).interval(fast, slow), Some(fast));
    }
}

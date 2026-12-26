use std::fmt;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use crate::snapshot::{
    Battery, Cpu, Fans, Gpu, GpuVendor, Harness, Memory, Network, Power, ProcScope, Process,
    Thermal,
};
use crate::units::UnixMillis;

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
    Gpus { vendor: GpuVendor, gpus: Vec<Gpu> },
    Power(Power),
    Thermal(Thermal),
    Fans(Fans),
    Battery(Option<Battery>),
    Network(Network),
    Processes(ProcessSample),
}

#[derive(Clone, Debug, PartialEq)]
pub struct ProcessSample {
    pub at: UnixMillis,
    pub rows: Vec<Process>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AllowedEnv {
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

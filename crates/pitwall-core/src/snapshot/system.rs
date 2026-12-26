use serde::{Deserialize, Serialize};

use crate::units::{Bytes, BytesPerSec, Celsius, Percent, Rpm, UnixMillis, Watts};

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct System {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cpu: Option<Cpu>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub memory: Option<Memory>,
    pub gpus: Vec<Gpu>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub power: Option<Power>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thermal: Option<Thermal>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fans: Option<Fans>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub battery: Option<Battery>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub network: Option<Network>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Cpu {
    pub at: UnixMillis,
    pub usage: Percent,
    pub classes: Vec<CoreClassUsage>,
    pub cores: Vec<Percent>,
    pub load_avg: [f32; 3],
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stall: Option<Stall>,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum CoreClass {
    Performance,
    Efficiency,
    Uniform,
    #[serde(other)]
    Unknown,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct CoreClassUsage {
    pub class: CoreClass,
    pub core_ids: Vec<u16>,
    pub usage: Percent,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Memory {
    pub at: UnixMillis,
    pub total: Bytes,
    pub used: Bytes,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wired: Option<Bytes>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub compressed: Option<Bytes>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cached: Option<Bytes>,
    pub swap_used: Bytes,
    pub swap_total: Bytes,
    pub pressure: MemoryPressure,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MemoryPressure {
    Level {
        level: PressureLevel,
    },
    Stall {
        stall: Stall,
        #[serde(default)]
        scarce: bool,
    },
    #[serde(other)]
    Unknown,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum PressureLevel {
    Normal,
    Warning,
    Critical,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Stall {
    pub some_10s: Percent,
    pub some_60s: Percent,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub full_10s: Option<Percent>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub full_60s: Option<Percent>,
}

impl MemoryPressure {
    const STALL_WARNING: f32 = 10.0;

    pub fn level(&self) -> Option<PressureLevel> {
        match self {
            Self::Level { level } => Some(*level),
            Self::Stall { scarce: false, .. } => Some(PressureLevel::Normal),
            Self::Stall { stall, .. } => {
                let every_task_stalled = stall
                    .full_10s
                    .is_some_and(|full| full.get() >= Self::STALL_WARNING);
                Some(if every_task_stalled {
                    PressureLevel::Critical
                } else if stall.some_10s.get() >= Self::STALL_WARNING {
                    PressureLevel::Warning
                } else {
                    PressureLevel::Normal
                })
            }
            Self::Unknown => None,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum GpuVendor {
    Apple,
    Nvidia,
    #[serde(other)]
    Unknown,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Gpu {
    pub at: UnixMillis,
    pub vendor: GpuVendor,
    pub index: u8,
    pub name: String,
    pub usage: Percent,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub memory: Option<GpuMemory>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub power: Option<Watts>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub temp: Option<Celsius>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub freq_mhz: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fan: Option<Percent>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct GpuMemory {
    pub used: Bytes,
    pub total: Bytes,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum PowerQuality {
    Measured,
    Estimated,
    #[serde(other)]
    Unknown,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Power {
    pub at: UnixMillis,
    pub quality: PowerQuality,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub system: Option<Watts>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cpu: Option<Watts>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gpu: Option<Watts>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ane: Option<Watts>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ram: Option<Watts>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub package: Option<Watts>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Thermal {
    pub at: UnixMillis,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cpu: Option<Celsius>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gpu: Option<Celsius>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hottest: Option<TempSensor>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct TempSensor {
    pub label: String,
    pub temp: Celsius,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Fans {
    pub at: UnixMillis,
    pub fans: Vec<Fan>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Fan {
    pub label: String,
    pub rpm: Rpm,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_rpm: Option<Rpm>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Battery {
    pub at: UnixMillis,
    pub charge: Percent,
    pub state: BatteryState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub draw: Option<Watts>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cycles: Option<u32>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BatteryState {
    Charging {
        #[serde(skip_serializing_if = "Option::is_none")]
        full_in_s: Option<u32>,
    },
    Discharging {
        #[serde(skip_serializing_if = "Option::is_none")]
        empty_in_s: Option<u32>,
    },
    Full,
    NotCharging,
    #[serde(other)]
    Unknown,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Network {
    pub at: UnixMillis,
    pub rx: BytesPerSec,
    pub tx: BytesPerSec,
}

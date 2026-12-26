use std::ffi::{CStr, c_char, c_int, c_uint, c_ulonglong, c_void};
use std::time::Duration;

use crate::collector::{CollectError, Collector, Ctx, Demand, Partial};
use crate::settings::DaemonSettings;
use crate::snapshot::{Gpu, GpuMemory, GpuVendor};
use crate::units::{Bytes, Celsius, Percent, UnixMillis, Watts};

const LIBRARY: &CStr = c"libnvidia-ml.so.1";
const BACKGROUND_FACTOR: u32 = 5;

type Return = c_int;
type Device = *mut c_void;

const SUCCESS: Return = 0;
const TEMPERATURE_GPU: c_uint = 0;
const CLOCK_GRAPHICS: c_uint = 0;
const DEVICE_NAME_V2_BUFFER_SIZE: usize = 96;

#[repr(C)]
#[derive(Default)]
struct Utilization {
    gpu: c_uint,
    memory: c_uint,
}

#[repr(C)]
#[derive(Default)]
struct MemoryInfo {
    total: c_ulonglong,
    free: c_ulonglong,
    used: c_ulonglong,
}

struct Api {
    init: unsafe extern "C" fn() -> Return,
    shutdown: unsafe extern "C" fn() -> Return,
    count: unsafe extern "C" fn(*mut c_uint) -> Return,
    handle_by_index: unsafe extern "C" fn(c_uint, *mut Device) -> Return,
    utilization: unsafe extern "C" fn(Device, *mut Utilization) -> Return,
    memory: unsafe extern "C" fn(Device, *mut MemoryInfo) -> Return,
    power_mw: unsafe extern "C" fn(Device, *mut c_uint) -> Return,
    temperature: unsafe extern "C" fn(Device, c_uint, *mut c_uint) -> Return,
    name: unsafe extern "C" fn(Device, *mut c_char, c_uint) -> Return,
    clock_mhz: unsafe extern "C" fn(Device, c_uint, *mut c_uint) -> Return,
    fan_speed: unsafe extern "C" fn(Device, *mut c_uint) -> Return,
}

struct Library(*mut c_void);

impl Library {
    fn open(path: &CStr) -> Option<Self> {
        let handle = unsafe { libc::dlopen(path.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
        (!handle.is_null()).then(|| Self(handle))
    }

    unsafe fn symbol<F: Copy>(&self, name: &CStr) -> Option<F> {
        const { assert!(size_of::<F>() == size_of::<*mut c_void>()) };
        let symbol = unsafe { libc::dlsym(self.0, name.as_ptr()) };
        (!symbol.is_null()).then(|| unsafe { std::mem::transmute_copy(&symbol) })
    }

    fn api(&self) -> Option<Api> {
        unsafe {
            Some(Api {
                init: self.symbol(c"nvmlInit_v2")?,
                shutdown: self.symbol(c"nvmlShutdown")?,
                count: self.symbol(c"nvmlDeviceGetCount_v2")?,
                handle_by_index: self.symbol(c"nvmlDeviceGetHandleByIndex_v2")?,
                utilization: self.symbol(c"nvmlDeviceGetUtilizationRates")?,
                memory: self.symbol(c"nvmlDeviceGetMemoryInfo")?,
                power_mw: self.symbol(c"nvmlDeviceGetPowerUsage")?,
                temperature: self.symbol(c"nvmlDeviceGetTemperature")?,
                name: self.symbol(c"nvmlDeviceGetName")?,
                clock_mhz: self.symbol(c"nvmlDeviceGetClockInfo")?,
                fan_speed: self.symbol(c"nvmlDeviceGetFanSpeed")?,
            })
        }
    }
}

impl Drop for Library {
    fn drop(&mut self) {
        unsafe { libc::dlclose(self.0) };
    }
}

fn read<T: Default>(call: impl FnOnce(*mut T) -> Return) -> Option<T> {
    let mut value = T::default();
    (call(&mut value) == SUCCESS).then_some(value)
}

fn query<T: Default>(
    getter: unsafe extern "C" fn(Device, *mut T) -> Return,
    device: Device,
) -> Option<T> {
    read(|out| unsafe { getter(device, out) })
}

struct Nvml {
    api: Api,
    devices: Vec<(c_uint, Device)>,
    _library: Option<Library>,
}

unsafe impl Send for Nvml {}

impl Nvml {
    fn load(path: &CStr) -> Option<Self> {
        let library = Library::open(path)?;
        let api = library.api()?;
        Self::init(api, Some(library))
    }

    fn init(api: Api, library: Option<Library>) -> Option<Self> {
        if unsafe { (api.init)() } != SUCCESS {
            return None;
        }
        let mut nvml = Self {
            api,
            devices: Vec::new(),
            _library: library,
        };
        let count = read(|out| unsafe { (nvml.api.count)(out) })?;
        nvml.devices = (0..count)
            .filter_map(|index| {
                let mut device: Device = std::ptr::null_mut();
                let status = unsafe { (nvml.api.handle_by_index)(index, &mut device) };
                (status == SUCCESS).then_some((index, device))
            })
            .collect();
        Some(nvml)
    }
}

impl Drop for Nvml {
    fn drop(&mut self) {
        unsafe { (self.api.shutdown)() };
    }
}

pub struct NvmlCollector {
    nvml: Option<Nvml>,
    focused: Duration,
}

impl NvmlCollector {
    pub fn new(settings: &DaemonSettings) -> Self {
        Self::with_nvml(settings, Nvml::load(LIBRARY))
    }

    fn with_nvml(settings: &DaemonSettings, nvml: Option<Nvml>) -> Self {
        Self {
            nvml,
            focused: settings.interval,
        }
    }
}

impl Collector for NvmlCollector {
    fn name(&self) -> &'static str {
        "nvml"
    }

    fn cadence(&self, demand: &Demand) -> Option<Duration> {
        demand.interval(self.focused, self.focused * BACKGROUND_FACTOR)
    }

    fn set_interval(&mut self, interval: Duration) {
        self.focused = interval;
    }

    fn sample(&mut self, ctx: &Ctx, out: &mut Vec<Partial>) -> Result<(), CollectError> {
        let nvml = self.nvml.as_ref().ok_or(CollectError::Unsupported)?;
        let gpus = nvml
            .devices
            .iter()
            .filter_map(|&(index, device)| nvml.gpu(index, device, ctx.wall))
            .collect();
        out.push(Partial::Gpus {
            vendor: GpuVendor::Nvidia,
            gpus,
        });
        Ok(())
    }
}

impl Nvml {
    fn gpu(&self, index: c_uint, device: Device, at: UnixMillis) -> Option<Gpu> {
        let api = &self.api;
        let utilization = query(api.utilization, device)?;
        let memory = query(api.memory, device);
        let power_mw = query(api.power_mw, device);
        let temp = read(|out| unsafe { (api.temperature)(device, TEMPERATURE_GPU, out) });
        let freq = read(|out| unsafe { (api.clock_mhz)(device, CLOCK_GRAPHICS, out) });
        let fan = query(api.fan_speed, device);
        Some(Gpu {
            at,
            vendor: GpuVendor::Nvidia,
            index: u8::try_from(index).ok()?,
            name: self
                .name(device)
                .unwrap_or_else(|| format!("NVIDIA GPU {index}")),
            usage: Percent::new(utilization.gpu as f32),
            memory: memory.map(|memory| GpuMemory {
                used: Bytes(memory.used),
                total: Bytes(memory.total),
            }),
            power: power_mw.map(|mw| Watts(mw as f32 / 1000.0)),
            temp: temp.map(|celsius| Celsius(celsius as f32)),
            freq_mhz: freq,
            fan: fan.map(|percent: c_uint| Percent::new(percent as f32)),
        })
    }

    fn name(&self, device: Device) -> Option<String> {
        let mut buffer = [0u8; DEVICE_NAME_V2_BUFFER_SIZE];
        let status =
            unsafe { (self.api.name)(device, buffer.as_mut_ptr().cast(), buffer.len() as c_uint) };
        if status != SUCCESS {
            return None;
        }
        let name = CStr::from_bytes_until_nul(&buffer).ok()?.to_string_lossy();
        (!name.is_empty()).then(|| name.into_owned())
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;

    const NOT_SUPPORTED: Return = 3;
    const WALL: UnixMillis = UnixMillis(1_700_000_000_000);

    fn slot(device: Device) -> usize {
        device.addr() - 1
    }

    unsafe extern "C" fn init_ok() -> Return {
        SUCCESS
    }
    unsafe extern "C" fn init_fails() -> Return {
        NOT_SUPPORTED
    }
    unsafe extern "C" fn shutdown() -> Return {
        SUCCESS
    }
    unsafe extern "C" fn count(out: *mut c_uint) -> Return {
        unsafe { *out = 4 };
        SUCCESS
    }
    unsafe extern "C" fn handle_by_index(index: c_uint, out: *mut Device) -> Return {
        if index == 1 {
            return NOT_SUPPORTED;
        }
        unsafe { *out = std::ptr::without_provenance_mut(index as usize + 1) };
        SUCCESS
    }
    unsafe extern "C" fn utilization(device: Device, out: *mut Utilization) -> Return {
        match slot(device) {
            3 => NOT_SUPPORTED,
            n => {
                unsafe { (*out).gpu = 40 + n as c_uint };
                SUCCESS
            }
        }
    }
    unsafe extern "C" fn memory(device: Device, out: *mut MemoryInfo) -> Return {
        let gib = 1 << 30;
        unsafe {
            (*out).total = 24 * gib;
            (*out).used = (slot(device) as u64 + 1) * gib;
            (*out).free = (*out).total - (*out).used;
        }
        SUCCESS
    }
    unsafe extern "C" fn power_mw(device: Device, out: *mut c_uint) -> Return {
        if slot(device) != 0 {
            return NOT_SUPPORTED;
        }
        unsafe { *out = 215_500 };
        SUCCESS
    }
    unsafe extern "C" fn temperature(_: Device, sensor: c_uint, out: *mut c_uint) -> Return {
        assert_eq!(sensor, TEMPERATURE_GPU);
        unsafe { *out = 67 };
        SUCCESS
    }
    unsafe extern "C" fn clock_mhz(device: Device, clock: c_uint, out: *mut c_uint) -> Return {
        assert_eq!(clock, CLOCK_GRAPHICS);
        if slot(device) == 2 {
            return NOT_SUPPORTED;
        }
        unsafe { *out = 2520 };
        SUCCESS
    }
    unsafe extern "C" fn fan_speed(device: Device, out: *mut c_uint) -> Return {
        if slot(device) != 0 {
            return NOT_SUPPORTED;
        }
        unsafe { *out = 35 };
        SUCCESS
    }
    unsafe extern "C" fn name(device: Device, out: *mut c_char, length: c_uint) -> Return {
        let text = c"NVIDIA GeForce RTX 4090".to_bytes_with_nul();
        if slot(device) != 0 || text.len() > length as usize {
            return NOT_SUPPORTED;
        }
        unsafe { std::ptr::copy_nonoverlapping(text.as_ptr().cast(), out, text.len()) };
        SUCCESS
    }

    fn fake(init: unsafe extern "C" fn() -> Return) -> Api {
        Api {
            init,
            shutdown,
            count,
            handle_by_index,
            utilization,
            memory,
            power_mw,
            temperature,
            name,
            clock_mhz,
            fan_speed,
        }
    }

    fn sample(collector: &mut NvmlCollector) -> (Result<(), CollectError>, Vec<Partial>) {
        let ctx = Ctx {
            now: Instant::now(),
            wall: WALL,
            dt: None,
            agent_dirs: &[],
        };
        let mut out = Vec::new();
        (collector.sample(&ctx, &mut out), out)
    }

    #[test]
    fn without_a_working_nvml_there_is_no_nvidia_gpu() {
        let other = c"libc.so.6";
        assert!(Library::open(other).is_some());
        for nvml in [
            Nvml::load(c"libpitwall-no-such-nvml.so.1"),
            Nvml::load(other),
            Nvml::init(fake(init_fails), None),
        ] {
            let mut collector = NvmlCollector::with_nvml(&DaemonSettings::default(), nvml);
            assert_eq!(
                sample(&mut collector),
                (Err(CollectError::Unsupported), vec![])
            );
        }
    }

    #[test]
    fn reads_every_gpu_by_its_nvml_index_and_leaves_unsupported_readings_empty() {
        let nvml = Nvml::init(fake(init_ok), None);
        let mut collector = NvmlCollector::with_nvml(&DaemonSettings::default(), nvml);
        let gib = 1 << 30;

        let gpus = vec![
            Gpu {
                at: WALL,
                vendor: GpuVendor::Nvidia,
                index: 0,
                name: "NVIDIA GeForce RTX 4090".into(),
                usage: Percent::new(40.0),
                memory: Some(GpuMemory {
                    used: Bytes(gib),
                    total: Bytes(24 * gib),
                }),
                power: Some(Watts(215.5)),
                temp: Some(Celsius(67.0)),
                freq_mhz: Some(2520),
                fan: Some(Percent::new(35.0)),
            },
            Gpu {
                at: WALL,
                vendor: GpuVendor::Nvidia,
                index: 2,
                name: "NVIDIA GPU 2".into(),
                usage: Percent::new(42.0),
                memory: Some(GpuMemory {
                    used: Bytes(3 * gib),
                    total: Bytes(24 * gib),
                }),
                power: None,
                temp: Some(Celsius(67.0)),
                freq_mhz: None,
                fan: None,
            },
        ];
        let expected = vec![Partial::Gpus {
            vendor: GpuVendor::Nvidia,
            gpus,
        }];
        assert_eq!(sample(&mut collector), (Ok(()), expected));
    }
}

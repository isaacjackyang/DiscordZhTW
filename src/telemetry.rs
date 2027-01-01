//! Device-wide NVIDIA counters, sampled by the background monitor.
//! These values include other applications. A missing measurement is not zero.
use std::{
    env,
    ffi::{c_char, c_void, CString},
    os::windows::process::CommandExt,
    path::PathBuf,
    process::{Command, Stdio},
    thread::sleep,
    time::{Duration, Instant},
};
use windows_sys::{
    core::{s, w},
    Win32::{
        Foundation::{FreeLibrary, HMODULE},
        System::{
            LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32},
            Threading::CREATE_NO_WINDOW,
        },
    },
};

const MIB: u64 = 1024 * 1024;
const SMI_INTERVAL: Duration = Duration::from_secs(2);
const SMI_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Reading {
    pub uuid: String,
    pub usage: Option<u32>,
    pub used_mib: Option<u64>,
    pub total_mib: Option<u64>,
}

impl Reading {
    fn unavailable(uuid: &str) -> Self {
        Self {
            uuid: uuid.to_owned(),
            ..Self::default()
        }
    }

    fn validate(mut self) -> Self {
        self.usage = self.usage.filter(|&n| n <= 100);
        self.total_mib = self.total_mib.filter(|&n| n != 0 && n != u64::MAX);
        self.used_mib = self
            .used_mib
            .filter(|&n| n != u64::MAX && self.total_mib.is_none_or(|total| n <= total));
        self
    }
}

pub struct Sampler {
    nvml: Option<Nvml>,
    last_smi: Option<Instant>,
    smi: Vec<Reading>,
}

impl Sampler {
    pub fn new() -> Self {
        Self {
            nvml: Nvml::load(),
            last_smi: None,
            smi: Vec::new(),
        }
    }

    /// Return one reading per requested UUID in the original order.
    pub fn sample(&mut self, ids: &[String]) -> Vec<Reading> {
        if ids.is_empty() {
            return Vec::new();
        }
        if let Some(api) = &self.nvml {
            let data: Vec<_> = ids.iter().map(|id| api.read(id)).collect();
            if data
                .iter()
                .any(|r| r.usage.is_some() || r.used_mib.is_some() || r.total_mib.is_some())
            {
                return data;
            }
        }
        // One command for all cards, even when two replicas are active. A failed
        // refresh replaces the previous sample rather than freezing its values.
        if self.last_smi.is_none_or(|t| t.elapsed() >= SMI_INTERVAL) {
            self.smi = query_smi().unwrap_or_default();
            self.last_smi = Some(Instant::now());
        }
        match_ids(ids, &self.smi)
    }
}

// C layouts and entry points from NVIDIA's nvml.h. Memory v2 reports the
// driver's reservation separately from the allocation counter in "used".
#[repr(C)]
struct Utilization {
    gpu: u32,
    memory: u32,
}

#[repr(C)]
struct MemoryV2 {
    version: u32,
    total: u64,
    reserved: u64,
    free: u64,
    used: u64,
}

type Device = *mut c_void;
type Lifecycle = unsafe extern "C" fn() -> i32;
type Lookup = unsafe extern "C" fn(*const c_char, *mut Device) -> i32;
type Util = unsafe extern "C" fn(Device, *mut Utilization) -> i32;
type Memory = unsafe extern "C" fn(Device, *mut MemoryV2) -> i32;

struct Module(HMODULE);

impl Drop for Module {
    fn drop(&mut self) {
        // SAFETY: the module owns one successful LoadLibraryExW reference.
        unsafe { FreeLibrary(self.0) };
    }
}

struct Nvml {
    _module: Module,
    shutdown: Lifecycle,
    lookup: Lookup,
    utilization: Util,
    memory: Memory,
}

impl Nvml {
    fn load() -> Option<Self> {
        // SAFETY: load from System32 only. The exact signatures below match
        // the named exports. Module outlives all calls, including shutdown.
        unsafe {
            let handle = LoadLibraryExW(
                w!("nvml.dll"),
                std::ptr::null_mut(),
                LOAD_LIBRARY_SEARCH_SYSTEM32,
            );
            if handle.is_null() {
                return None;
            }
            let module = Module(handle);
            macro_rules! resolve {
                ($name:literal, $ty:ty) => {
                    std::mem::transmute::<unsafe extern "system" fn() -> isize, $ty>(
                        GetProcAddress(module.0, s!($name))?,
                    )
                };
            }
            let init = resolve!("nvmlInit_v2", Lifecycle);
            let shutdown = resolve!("nvmlShutdown", Lifecycle);
            let lookup = resolve!("nvmlDeviceGetHandleByUUID", Lookup);
            let utilization = resolve!("nvmlDeviceGetUtilizationRates", Util);
            let memory = resolve!("nvmlDeviceGetMemoryInfo_v2", Memory);
            if init() != 0 {
                return None;
            }
            Some(Self {
                _module: module,
                shutdown,
                lookup,
                utilization,
                memory,
            })
        }
    }

    fn read(&self, uuid: &str) -> Reading {
        let mut reading = Reading::unavailable(uuid);
        let Ok(id) = CString::new(uuid) else {
            return reading;
        };
        let mut device = std::ptr::null_mut();
        let mut util = Utilization {
            gpu: u32::MAX,
            memory: u32::MAX,
        };
        let mut mem = MemoryV2 {
            version: (std::mem::size_of::<MemoryV2>() as u32) | (2 << 24),
            total: u64::MAX,
            reserved: u64::MAX,
            free: u64::MAX,
            used: u64::MAX,
        };
        // SAFETY: the UUID is NUL-terminated, outputs are initialized C structs,
        // and the handle is used only after successful lookup in this session.
        unsafe {
            if (self.lookup)(id.as_ptr(), &mut device) != 0 || device.is_null() {
                return reading;
            }
            if (self.utilization)(device, &mut util) == 0 {
                reading.usage = Some(util.gpu);
            }
            if (self.memory)(device, &mut mem) == 0 {
                reading.used_mib = (mem.used != u64::MAX).then_some(mem.used / MIB);
                reading.total_mib = (mem.total != u64::MAX).then_some(mem.total / MIB);
            }
        }
        reading.validate()
    }
}

impl Drop for Nvml {
    fn drop(&mut self) {
        // SAFETY: each successful nvmlInit_v2 owns one shutdown, before unload.
        unsafe { (self.shutdown)() };
    }
}

fn query_smi() -> Option<Vec<Reading>> {
    let exe = PathBuf::from(env::var_os("SystemRoot")?).join(r"System32\nvidia-smi.exe");
    let mut child = Command::new(exe)
        .args([
            "--query-gpu=index,uuid,utilization.gpu,memory.used,memory.total",
            "--format=csv,noheader,nounits",
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if start.elapsed() < SMI_TIMEOUT => sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    let output = child.wait_with_output().ok()?;
    output
        .status
        .success()
        .then(|| parse_smi(&String::from_utf8_lossy(&output.stdout)))
}

fn parse_smi(data: &str) -> Vec<Reading> {
    data.lines()
        .filter_map(|line| {
            let mut cols = line.split(',').map(str::trim);
            let _index = cols.next()?.parse::<u32>().ok()?;
            let uuid = cols.next()?;
            if !uuid.starts_with("GPU-") || uuid.len() <= 4 {
                return None;
            }
            Some(
                Reading {
                    uuid: uuid.to_owned(),
                    usage: cols.next()?.parse().ok(),
                    used_mib: cols.next()?.parse().ok(),
                    total_mib: cols.next()?.parse().ok(),
                }
                .validate(),
            )
        })
        .collect()
}

fn match_ids(ids: &[String], data: &[Reading]) -> Vec<Reading> {
    ids.iter()
        .map(|id| {
            let mut row = data
                .iter()
                .find(|r| r.uuid.eq_ignore_ascii_case(id))
                .cloned()
                .unwrap_or_default();
            row.uuid.clone_from(id);
            row
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unavailable_fields_are_not_zero() {
        let data = parse_smi("0, GPU-a, [N/A], N/A, 16384\n1,GPU-b,0,0,16384\n2,GPU-c,101,17000,16384\n3,GPU-d,-1,18446744073709551615,0\n");
        assert_eq!(data.len(), 4);
        assert_eq!(
            (data[0].usage, data[0].used_mib, data[0].total_mib),
            (None, None, Some(16384))
        );
        assert_eq!((data[1].usage, data[1].used_mib), (Some(0), Some(0)));
        assert_eq!((data[2].usage, data[2].used_mib), (None, None));
        assert_eq!(data[3], Reading::unavailable("GPU-d"));
    }

    #[test]
    fn order_follows_uuid_not_index() {
        let data = parse_smi("malformed\n2,GPU-a,8,201,1024\r\n0, GPU-b, 37, 1024, 2048");
        let ids = ["GPU-B".into(), "GPU-missing".into(), "GPU-a".into()];
        let readings = match_ids(&ids, &data);
        assert_eq!(readings[0].uuid, ids[0]);
        assert_eq!(readings[0].usage, Some(37));
        assert_eq!(readings[1], Reading::unavailable(&ids[1]));
        assert_eq!(readings[2].used_mib, Some(201));
    }

    #[test]
    #[ignore = "reads the installed NVIDIA driver and device-wide counters"]
    fn installed_gpu_readings() {
        let ids: Vec<_> = crate::engine::list_gpus()
            .into_iter()
            .map(|c| c.uuid)
            .collect();
        assert!(!ids.is_empty());
        let mut sampler = Sampler::new();
        let readings = sampler.sample(&ids);
        eprintln!(
            "NVML available: {}, cards: {}",
            sampler.nvml.is_some(),
            readings.len()
        );
        assert_eq!(readings.len(), ids.len());
        for (reading, id) in readings.iter().zip(&ids) {
            assert_eq!(&reading.uuid, id);
            assert!(reading.usage.is_some_and(|n| n <= 100));
            assert!(
                matches!((reading.used_mib, reading.total_mib), (Some(used), Some(total)) if used <= total && total > 0)
            );
            eprintln!(
                "GPU {:?}% · {:?}/{:?} MiB",
                reading.usage, reading.used_mib, reading.total_mib
            );
        }
    }
}

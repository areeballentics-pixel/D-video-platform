//! Local resource policy. Only the FFmpeg child receives a CPU cap.
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, Default, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Automatic,
    Eco,
    Balanced,
    Performance,
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct Machine {
    pub cores: usize,
    pub ram_mb: u64,
    pub free_mb: u64,
    pub battery: bool,
}

impl Machine {
    pub fn current() -> Self {
        let mut machine = Self {
            cores: std::thread::available_parallelism().map_or(2, usize::from),
            ram_mb: 0,
            free_mb: 0,
            battery: false,
        };
        #[cfg(windows)]
        unsafe {
            use windows_sys::Win32::System::{Power::*, SystemInformation::*};
            let mut mem = MEMORYSTATUSEX {
                dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
                ..Default::default()
            };
            if GlobalMemoryStatusEx(&mut mem) != 0 {
                machine.ram_mb = mem.ullTotalPhys >> 20;
                machine.free_mb = mem.ullAvailPhys >> 20;
            }
            let mut power = SYSTEM_POWER_STATUS::default();
            machine.battery = GetSystemPowerStatus(&mut power) != 0 && power.ACLineStatus == 0;
        }
        machine
    }

    pub fn choose(self, preference: Mode) -> Mode {
        if preference != Mode::Automatic {
            return preference;
        }
        if self.battery || self.cores <= 4 || self.ram_mb <= 4608 || self.free_mb < 1800 {
            Mode::Eco
        } else if self.cores >= 12 && self.ram_mb >= 14500 && self.free_mb >= 6500 {
            Mode::Performance
        } else {
            Mode::Balanced
        }
    }
}

impl Mode {
    pub fn threads(self, cores: usize) -> usize {
        let max = match self {
            Self::Performance => 8,
            Self::Balanced => 4,
            _ => 2,
        };
        cores.saturating_sub(1).clamp(1, max)
    }
    pub fn preset(self) -> &'static str {
        match self {
            Self::Eco => "superfast",
            Self::Performance => "fast",
            _ => "veryfast",
        }
    }
    pub fn cap(self) -> u32 {
        match self {
            Self::Performance => 80,
            Self::Balanced => 60,
            _ => 40,
        }
    }
}

pub fn check_space(folder: &Path, needed: u64) -> Result<(), String> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        let path: Vec<u16> = folder.as_os_str().encode_wide().chain([0]).collect();
        let mut free = 0;
        let ok = unsafe {
            windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(
                path.as_ptr(),
                &mut free,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        let reserve = needed.saturating_add(128 << 20);
        if ok != 0 && free < reserve {
            return Err(format!("Insufficient space in {}. Need {} MiB including temporary files. Available {} MiB.", folder.display(),reserve.div_ceil(1048576),free >> 20));
        }
    }
    Ok(())
}

#[cfg(windows)]
pub mod windows {
    use super::{Machine, Mode};
    use std::{
        os::windows::io::AsRawHandle,
        process::Child,
        ptr::{null, null_mut},
    };
    use windows_sys::Win32::{
        Foundation::{CloseHandle, HANDLE},
        System::{JobObjects::*, Performance::*},
    };

    // Tied to the lifetime of our own spawned child. No lookup by process name or ID.
    #[link(name = "ntdll")]
    extern "system" {
        fn NtSuspendProcess(process: HANDLE) -> i32;
        fn NtResumeProcess(process: HANDLE) -> i32;
    }
    pub fn pause(child: &Child, suspend: bool) -> Result<(), String> {
        let result = unsafe {
            if suspend {
                NtSuspendProcess(child.as_raw_handle())
            } else {
                NtResumeProcess(child.as_raw_handle())
            }
        };
        if result < 0 {
            Err("Windows could not change compression pause state.".into())
        } else {
            Ok(())
        }
    }

    pub struct Load {
        query: PDH_HQUERY,
        counters: [PDH_HCOUNTER; 2],
    }
    impl Load {
        pub fn new() -> Self {
            let mut load = Self {
                query: null_mut(),
                counters: [null_mut(); 2],
            };
            unsafe {
                if PdhOpenQueryW(null(), 0, &mut load.query) == 0 {
                    for (i, name) in [
                        r"\Processor(_Total)\% Processor Time",
                        r"\PhysicalDisk(_Total)\% Idle Time",
                    ]
                    .iter()
                    .enumerate()
                    {
                        let wide: Vec<_> = name.encode_utf16().chain([0]).collect();
                        PdhAddEnglishCounterW(load.query, wide.as_ptr(), 0, &mut load.counters[i]);
                    }
                    PdhCollectQueryData(load.query);
                }
            }
            load
        }
        pub fn busy(&self) -> bool {
            let machine = Machine::current();
            if machine.battery || (machine.ram_mb > 0 && machine.free_mb < 1024) {
                return true;
            }
            if self.query.is_null() {
                return false;
            }
            unsafe {
                if PdhCollectQueryData(self.query) != 0 {
                    return false;
                }
                for (i, &counter) in self.counters.iter().enumerate() {
                    if counter.is_null() {
                        continue;
                    }
                    let mut data = PDH_FMT_COUNTERVALUE::default();
                    if PdhGetFormattedCounterValue(counter, PDH_FMT_DOUBLE, null_mut(), &mut data)
                        == 0
                        && data.CStatus <= 1
                    {
                        let value = data.Anonymous.doubleValue;
                        if (i == 0 && value > 90.) || (i == 1 && value < 10.) {
                            return true;
                        }
                    }
                }
            }
            false
        }
    }
    impl Drop for Load {
        fn drop(&mut self) {
            if !self.query.is_null() {
                unsafe {
                    PdhCloseQuery(self.query);
                }
            }
        }
    }

    pub struct Limit(HANDLE);

    /// Keep disk-heavy spooling from starving foreground applications.
    /// Restore priority before returning this worker to the Tokio pool.
    pub struct Background(std::marker::PhantomData<*mut ()>);
    impl Background {
        pub fn enter() -> Option<Self> {
            use windows_sys::Win32::System::Threading::*;
            let ok = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN) };
            (ok != 0).then_some(Self(std::marker::PhantomData))
        }
    }
    impl Drop for Background {
        fn drop(&mut self) {
            use windows_sys::Win32::System::Threading::*;
            unsafe {
                SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_END);
            }
        }
    }
    impl Limit {
        pub fn attach(child: &Child, mode: Mode) -> Option<Self> {
            unsafe {
                let handle = CreateJobObjectW(null(), null());
                if handle.is_null() {
                    return None;
                }
                let job = Self(handle);
                let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
                info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                SetInformationJobObject(
                    handle,
                    JobObjectExtendedLimitInformation,
                    (&info as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                    std::mem::size_of_val(&info) as u32,
                );
                if AssignProcessToJobObject(handle, child.as_raw_handle()) == 0 {
                    return None;
                }
                job.set(mode.cap());
                Some(job)
            }
        }
        pub fn set(&self, percent: u32) {
            let limit = JOBOBJECT_CPU_RATE_CONTROL_INFORMATION {
                ControlFlags: JOB_OBJECT_CPU_RATE_CONTROL_ENABLE
                    | JOB_OBJECT_CPU_RATE_CONTROL_HARD_CAP,
                Anonymous: JOBOBJECT_CPU_RATE_CONTROL_INFORMATION_0 {
                    CpuRate: percent * 100,
                },
            };
            unsafe {
                if SetInformationJobObject(
                    self.0,
                    JobObjectCpuRateControlInformation,
                    (&limit as *const JOBOBJECT_CPU_RATE_CONTROL_INFORMATION).cast(),
                    std::mem::size_of_val(&limit) as u32,
                ) == 0
                {
                    log::debug!(
                        "Windows CPU cap unavailable. Thread and priority limits remain active."
                    );
                }
            }
        }
    }
    impl Drop for Limit {
        fn drop(&mut self) {
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn automatic_mode_preserves_headroom() {
        let fast = Machine {
            cores: 16,
            ram_mb: 16000,
            free_mb: 8000,
            battery: false,
        };
        assert_eq!(fast.choose(Mode::Automatic), Mode::Performance);
        for limited in [
            Machine {
                battery: true,
                ..fast
            },
            Machine {
                free_mb: 700,
                ..fast
            },
            Machine { cores: 2, ..fast },
            Machine {
                ram_mb: 4096,
                ..fast
            },
        ] {
            assert_eq!(limited.choose(Mode::Automatic), Mode::Eco);
        }
        assert_eq!(
            Machine {
                ram_mb: 8100,
                ..fast
            }
            .choose(Mode::Automatic),
            Mode::Balanced
        );
        assert_eq!(Mode::Eco.threads(2), 1);
        assert_eq!(Mode::Balanced.threads(8), 4);
    }
}

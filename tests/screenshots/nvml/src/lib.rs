//! Made-up answers of two libraries, for the screenshots (see Cargo.toml). The C library's `statvfs` is at the end; the rest is
//! an NVIDIA GeForce RTX 2080 Ti for the Task Manager: the NVML entry points
//! packages/taskmanager/src/nvml.rs binds, each answering a fixed, plausible number. The same card as the screenshots'
//! nvidia-smi stand-in (tests/screenshots/bin/standin) and /sys/class/drm fixture (tests/screenshots/drm, PCI 0000:01:00.0).
//!
//! # Safety
//!
//! Every entry point is called only through its library's C interface, as nvml.h (or sys/statvfs.h) describes it: the pointers
//! are the caller's own, valid for the size the header gives (a null one is refused). That one statement covers them all.
#![allow(clippy::missing_safety_doc)]

use std::ffi::{c_char, c_int, c_uint, c_ulonglong, c_void};

type Ret = c_int;
type Dev = *mut c_void;

const SUCCESS: Ret = 0;
const ERROR_INVALID_ARGUMENT: Ret = 2;
const ERROR_NOT_FOUND: Ret = 6;

/// The one card's handle: any pointer that is not null (it is never read).
static CARD: u8 = 0;

fn card() -> Dev {
    &CARD as *const u8 as Dev
}

fn is_card(d: Dev) -> bool {
    d == card()
}

/// Writes `s` and its NUL into the caller's buffer of `len` bytes, as far as it fits.
unsafe fn put_str(buf: *mut c_char, len: c_uint, s: &str) -> Ret {
    if buf.is_null() || len == 0 {
        return ERROR_INVALID_ARGUMENT;
    }
    let n = s.len().min(len as usize - 1);
    std::ptr::copy_nonoverlapping(s.as_ptr() as *const c_char, buf, n);
    *buf.add(n) = 0;
    SUCCESS
}

unsafe fn put<T>(out: *mut T, v: T) -> Ret {
    if out.is_null() {
        return ERROR_INVALID_ARGUMENT;
    }
    out.write(v);
    SUCCESS
}

#[repr(C)]
pub struct Utilization {
    gpu: c_uint,
    memory: c_uint,
}

#[repr(C)]
pub struct Memory {
    total: c_ulonglong,
    free: c_ulonglong,
    used: c_ulonglong,
}

#[repr(C)]
pub struct PciInfo {
    bus_id_legacy: [c_char; 16],
    domain: c_uint,
    bus: c_uint,
    device: c_uint,
    pci_device_id: c_uint,
    pci_subsystem_id: c_uint,
    bus_id: [c_char; 32],
}

/// 11 GB of GDDR6, 3.2 GB of it in use (nvidia-smi's stand-in says the same in MiB).
const MEM_TOTAL: u64 = 11_264 * 1_048_576;
const MEM_USED: u64 = 3_277 * 1_048_576;

#[no_mangle]
pub extern "C" fn nvmlInit_v2() -> Ret {
    SUCCESS
}

#[no_mangle]
pub unsafe extern "C" fn nvmlDeviceGetCount_v2(n: *mut c_uint) -> Ret {
    put(n, 1)
}

#[no_mangle]
pub unsafe extern "C" fn nvmlDeviceGetHandleByIndex_v2(i: c_uint, d: *mut Dev) -> Ret {
    if i != 0 {
        return ERROR_INVALID_ARGUMENT;
    }
    put(d, card())
}

#[no_mangle]
pub unsafe extern "C" fn nvmlDeviceGetName(d: Dev, buf: *mut c_char, len: c_uint) -> Ret {
    if !is_card(d) {
        return ERROR_INVALID_ARGUMENT;
    }
    put_str(buf, len, "NVIDIA GeForce RTX 2080 Ti")
}

#[no_mangle]
pub unsafe extern "C" fn nvmlSystemGetDriverVersion(buf: *mut c_char, len: c_uint) -> Ret {
    put_str(buf, len, "580.95.05")
}

#[no_mangle]
pub unsafe extern "C" fn nvmlSystemGetCudaDriverVersion_v2(v: *mut c_int) -> Ret {
    put(v, 13_000)
}

#[no_mangle]
pub unsafe extern "C" fn nvmlDeviceGetUtilizationRates(d: Dev, u: *mut Utilization) -> Ret {
    if !is_card(d) {
        return ERROR_INVALID_ARGUMENT;
    }
    put(u, Utilization { gpu: 23, memory: 11 })
}

#[no_mangle]
pub unsafe extern "C" fn nvmlDeviceGetMemoryInfo(d: Dev, m: *mut Memory) -> Ret {
    if !is_card(d) {
        return ERROR_INVALID_ARGUMENT;
    }
    put(m, Memory { total: MEM_TOTAL, free: MEM_TOTAL - MEM_USED, used: MEM_USED })
}

/// Fixed numbers by entry point: degrees, milliwatts, percent, MHz.
unsafe fn uint(d: Dev, v: *mut c_uint, value: c_uint) -> Ret {
    if !is_card(d) {
        return ERROR_INVALID_ARGUMENT;
    }
    put(v, value)
}

#[no_mangle]
pub unsafe extern "C" fn nvmlDeviceGetTemperature(d: Dev, _sensor: c_uint, v: *mut c_uint) -> Ret {
    uint(d, v, 52)
}

#[no_mangle]
pub unsafe extern "C" fn nvmlDeviceGetPowerUsage(d: Dev, v: *mut c_uint) -> Ret {
    uint(d, v, 98_000)
}

#[no_mangle]
pub unsafe extern "C" fn nvmlDeviceGetEnforcedPowerLimit(d: Dev, v: *mut c_uint) -> Ret {
    uint(d, v, 260_000)
}

/// CLOCK_GRAPHICS (0) and CLOCK_MEM (2); the others (SM, video) as the graphics clock.
#[no_mangle]
pub unsafe extern "C" fn nvmlDeviceGetClockInfo(d: Dev, which: c_uint, v: *mut c_uint) -> Ret {
    uint(d, v, if which == 2 { 7_000 } else { 1_635 })
}

#[no_mangle]
pub unsafe extern "C" fn nvmlDeviceGetMaxClockInfo(d: Dev, which: c_uint, v: *mut c_uint) -> Ret {
    uint(d, v, if which == 2 { 7_000 } else { 2_100 })
}

#[no_mangle]
pub unsafe extern "C" fn nvmlDeviceGetFanSpeed(d: Dev, v: *mut c_uint) -> Ret {
    uint(d, v, 41)
}

#[no_mangle]
pub unsafe extern "C" fn nvmlDeviceGetEncoderUtilization(d: Dev, u: *mut c_uint, period: *mut c_uint) -> Ret {
    let r = uint(d, u, 0);
    if r == SUCCESS {
        put(period, 167_000)
    } else {
        r
    }
}

#[no_mangle]
pub unsafe extern "C" fn nvmlDeviceGetDecoderUtilization(d: Dev, u: *mut c_uint, period: *mut c_uint) -> Ret {
    let r = uint(d, u, 4);
    if r == SUCCESS {
        put(period, 167_000)
    } else {
        r
    }
}

/// KB/s sent (0) and received (1).
#[no_mangle]
pub unsafe extern "C" fn nvmlDeviceGetPcieThroughput(d: Dev, counter: c_uint, v: *mut c_uint) -> Ret {
    uint(d, v, if counter == 0 { 12_400 } else { 3_600 })
}

#[no_mangle]
pub unsafe extern "C" fn nvmlDeviceGetCurrPcieLinkGeneration(d: Dev, v: *mut c_uint) -> Ret {
    uint(d, v, 3)
}

#[no_mangle]
pub unsafe extern "C" fn nvmlDeviceGetCurrPcieLinkWidth(d: Dev, v: *mut c_uint) -> Ret {
    uint(d, v, 16)
}

#[no_mangle]
pub unsafe extern "C" fn nvmlDeviceGetMaxPcieLinkGeneration(d: Dev, v: *mut c_uint) -> Ret {
    uint(d, v, 3)
}

#[no_mangle]
pub unsafe extern "C" fn nvmlDeviceGetMaxPcieLinkWidth(d: Dev, v: *mut c_uint) -> Ret {
    uint(d, v, 16)
}

/// No process holds the made-up card (the sandbox's programs draw in software).
#[no_mangle]
pub unsafe extern "C" fn nvmlDeviceGetComputeRunningProcesses_v3(d: Dev, n: *mut c_uint, _infos: *mut c_void) -> Ret {
    uint(d, n, 0)
}

#[no_mangle]
pub unsafe extern "C" fn nvmlDeviceGetGraphicsRunningProcesses_v3(d: Dev, n: *mut c_uint, _infos: *mut c_void) -> Ret {
    uint(d, n, 0)
}

#[no_mangle]
pub extern "C" fn nvmlDeviceGetProcessUtilization(_d: Dev, _samples: *mut c_void, _n: *mut c_uint, _since: c_ulonglong) -> Ret {
    ERROR_NOT_FOUND
}

#[no_mangle]
pub unsafe extern "C" fn nvmlDeviceGetPciInfo_v3(d: Dev, p: *mut PciInfo) -> Ret {
    if !is_card(d) || p.is_null() {
        return ERROR_INVALID_ARGUMENT;
    }
    let mut info = PciInfo {
        bus_id_legacy: [0; 16],
        domain: 0,
        bus: 1,
        device: 0,
        pci_device_id: 0x1e07_10de,
        pci_subsystem_id: 0x12a4_10de,
        bus_id: [0; 32],
    };
    put_str(info.bus_id_legacy.as_mut_ptr(), 16, "0000:01:00.0");
    put_str(info.bus_id.as_mut_ptr(), 32, "00000000:01:00.0");
    p.write(info);
    SUCCESS
}

/// The C library's `struct statvfs` (64-bit).
#[repr(C)]
#[derive(Default)]
pub struct Space {
    block: u64,
    fragment: u64,
    blocks: u64,
    free: u64,
    available: u64,
    files: u64,
    files_free: u64,
    files_available: u64,
    id: u64,
    flags: u64,
    name_max: u64,
    kind: u32,
    spare: [c_int; 5],
}

/// How full the made-up computer's one disk is, in place of this computer's: the sandbox loads this library before the C library.
/// The numbers are Settings' (`df` in packages/settings/tests/fixtures/system.json). No other folder is a disk of its own.
#[no_mangle]
pub unsafe extern "C" fn statvfs(path: *const c_char, out: *mut Space) -> c_int {
    if path.is_null() || out.is_null() || std::ffi::CStr::from_ptr(path) != c"/" {
        return -1;
    }
    let free = 1_287_458_000_896 / 4096;
    out.write(Space {
        block: 4096,
        fragment: 4096,
        blocks: 1_999_844_147_200 / 4096,
        free,
        available: free,
        name_max: 255,
        ..Default::default()
    });
    0
}

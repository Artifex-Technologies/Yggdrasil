//! Efficiency mode, as on Windows 11: a program you pick gets the lowest processor priority (nice 19) and the idle disk
//! class (it reads and writes only when nothing else wants the disk); turning it off puts back what it had before.
//!
//! Linux keeps both per thread, so every thread of the process is changed (threads it starts later inherit it). What it had
//! before is kept in memory, per thread, while the Task Manager runs. An ordinary account may always lower a priority, but
//! raise it again only as far as the program's "Max nice priority" limit (RLIMIT_NICE, usually 0: not at all) allows; then
//! the disk class is put back and the processor priority stays low until the program restarts, and the Task Manager says
//! so before turning it on.

use std::collections::HashMap;
use std::io;

/// The lowest processor priority.
pub const IDLE_NICE: i32 = 19;
/// linux/ioprio.h
const IOPRIO_WHO_PROCESS: libc::c_int = 1;
const IOPRIO_CLASS_SHIFT: i32 = 13;
pub const IOPRIO_CLASS_IDLE: i32 = 3;
/// CAP_SYS_NICE: may raise priorities freely.
const CAP_SYS_NICE: u32 = 23;

pub fn ioprio_value(class: i32, level: i32) -> i32 {
    (class << IOPRIO_CLASS_SHIFT) | level
}

pub fn ioprio_class(value: i32) -> i32 {
    value >> IOPRIO_CLASS_SHIFT
}

/// A process in Efficiency mode, whoever put it there: the lowest priority and the idle disk class (its main thread).
pub fn is_in(pid: u32, nice: i64) -> bool {
    nice == IDLE_NICE as i64 && get_ioprio(pid).is_ok_and(|v| ioprio_class(v) == IOPRIO_CLASS_IDLE)
}

/// A thread's processor and disk priority.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Prio {
    pub nice: i32,
    pub ioprio: i32,
}

/// What a process had before Efficiency mode: its main thread's, and each thread's.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Saved {
    pub main: Prio,
    threads: HashMap<u32, Prio>,
}

impl Saved {
    /// What a process started under Efficiency mode (a helper of an app put in it) goes back to: its app's.
    pub fn for_child(&self) -> Saved {
        Saved { main: self.main, threads: HashMap::new() }
    }
}

/// How turning it off went.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Back {
    /// Linux did not let the processor priority go back up (RLIMIT_NICE): it stays low until the program restarts.
    pub nice_refused: bool,
}

fn errno() -> i32 {
    io::Error::last_os_error().raw_os_error().unwrap_or(0)
}

fn get_nice(tid: u32) -> io::Result<i32> {
    // -1 is also a nice value: only errno tells an error
    unsafe { *libc::__errno_location() = 0 };
    let n = unsafe { libc::getpriority(libc::PRIO_PROCESS, tid as libc::id_t) };
    if n == -1 && errno() != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(n)
}

fn set_nice(tid: u32, nice: i32) -> io::Result<()> {
    if unsafe { libc::setpriority(libc::PRIO_PROCESS, tid as libc::id_t, nice) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub fn get_ioprio(tid: u32) -> io::Result<i32> {
    let v = unsafe { libc::syscall(libc::SYS_ioprio_get, IOPRIO_WHO_PROCESS, tid as libc::c_int) };
    if v < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(v as i32)
}

fn set_ioprio(tid: u32, value: i32) -> io::Result<()> {
    if unsafe { libc::syscall(libc::SYS_ioprio_set, IOPRIO_WHO_PROCESS, tid as libc::c_int, value) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// The process's threads, the main one first.
fn threads(pid: u32) -> Vec<u32> {
    let mut v: Vec<u32> = std::fs::read_dir(format!("/proc/{pid}/task"))
        .map(|d| d.flatten().filter_map(|e| e.file_name().to_str()?.parse().ok()).filter(|&t| t != pid).collect())
        .unwrap_or_default();
    v.insert(0, pid);
    v
}

/// Puts a process into Efficiency mode; what it had before comes back.
pub fn turn_on(pid: u32) -> io::Result<Saved> {
    let main = Prio { nice: get_nice(pid)?, ioprio: get_ioprio(pid)? };
    // the main thread first: when that is not allowed (another account's), nothing has changed
    set_nice(pid, IDLE_NICE)?;
    let mut saved = Saved { main, threads: HashMap::from([(pid, main)]) };
    let idle = ioprio_value(IOPRIO_CLASS_IDLE, 0);
    set_ioprio(pid, idle)?;
    for tid in threads(pid).into_iter().skip(1) {
        // a thread that ended in between is simply left out
        let (Ok(nice), Ok(ioprio)) = (get_nice(tid), get_ioprio(tid)) else { continue };
        saved.threads.insert(tid, Prio { nice, ioprio });
        let _ = set_nice(tid, IDLE_NICE);
        let _ = set_ioprio(tid, idle);
    }
    Ok(saved)
}

/// Takes a process out of Efficiency mode: each thread gets back what it had (threads started since get the main thread's).
pub fn turn_off(pid: u32, saved: &Saved) -> io::Result<Back> {
    let mut back = Back::default();
    for tid in threads(pid) {
        let want = saved.threads.get(&tid).copied().unwrap_or(saved.main);
        if let Err(e) = set_ioprio(tid, want.ioprio) {
            if tid == pid {
                return Err(e);
            }
            continue;
        }
        match set_nice(tid, want.nice) {
            Ok(()) => {}
            Err(e) if matches!(e.raw_os_error(), Some(libc::EACCES) | Some(libc::EPERM)) => back.nice_refused = true,
            Err(e) if tid == pid => return Err(e),
            Err(_) => {}
        }
    }
    Ok(back)
}

/// The soft "Max nice priority" (RLIMIT_NICE) from /proc/PID/limits; None when it is not there.
pub fn parse_nice_limit(limits: &str) -> Option<u64> {
    let line = limits.lines().find(|l| l.starts_with("Max nice priority"))?;
    let soft = line.trim_start_matches("Max nice priority").split_whitespace().next()?;
    if soft == "unlimited" {
        Some(u64::MAX)
    } else {
        soft.parse().ok()
    }
}

/// CAP_SYS_NICE in a /proc/PID/status (CapEff).
pub fn parse_cap_sys_nice(status: &str) -> bool {
    status
        .lines()
        .find_map(|l| l.strip_prefix("CapEff:"))
        .and_then(|v| u64::from_str_radix(v.trim(), 16).ok())
        .is_some_and(|caps| caps & (1 << CAP_SYS_NICE) != 0)
}

/// Whether Linux lets the processor priority go back to `nice` from Efficiency mode: always when it was the lowest already,
/// else only within the program's RLIMIT_NICE (a nice of n needs a limit of at least 20 - n), or with CAP_SYS_NICE.
pub fn can_go_back(nice: i32, limit: Option<u64>, cap_sys_nice: bool) -> bool {
    nice >= IDLE_NICE || cap_sys_nice || limit.is_some_and(|l| (20 - nice as i64) as u64 <= l)
}

/// The same for a running process (its limit) and this program (its capability).
pub fn can_go_back_for(pid: u32, nice: i32) -> bool {
    let limit = std::fs::read_to_string(format!("/proc/{pid}/limits")).ok().and_then(|s| parse_nice_limit(&s));
    let cap = std::fs::read_to_string("/proc/self/status").is_ok_and(|s| parse_cap_sys_nice(&s));
    can_go_back(nice, limit, cap)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::process::CommandExt;

    const IOPRIO_CLASS_BE: i32 = 2;

    /// A stand-in process of the test's own, ended when the test ends (also when it fails).
    struct StandIn(std::process::Child);

    impl Drop for StandIn {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    fn stat_nice(pid: u32) -> i64 {
        crate::procs::parse_stat(&std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap()).unwrap().nice
    }

    #[test]
    fn a_stand_in_goes_into_efficiency_mode_and_back() {
        let s = StandIn(std::process::Command::new("sleep").arg("30").spawn().expect("sleep"));
        let pid = s.0.id();
        let before = Prio { nice: get_nice(pid).unwrap(), ioprio: get_ioprio(pid).unwrap() };
        assert_eq!(before.nice as i64, stat_nice(pid));
        let saved = turn_on(pid).unwrap();
        assert_eq!(saved.main, before);
        assert_eq!(stat_nice(pid), 19, "/proc/PID/stat shows nice 19");
        assert_eq!(ioprio_class(get_ioprio(pid).unwrap()), IOPRIO_CLASS_IDLE);
        assert!(is_in(pid, stat_nice(pid)), "read back from the process itself");
        let back = turn_off(pid, &saved).unwrap();
        assert_eq!(get_ioprio(pid).unwrap(), before.ioprio, "the disk class comes back");
        assert!(!is_in(pid, stat_nice(pid)));
        if back.nice_refused {
            // an ordinary account under RLIMIT_NICE 0 (the usual): the priority stays low, as the Task Manager says
            assert_eq!(stat_nice(pid), 19);
            assert!(!can_go_back_for(pid, before.nice));
        } else {
            assert_eq!(stat_nice(pid), before.nice as i64);
        }
    }

    #[test]
    fn a_stand_in_that_was_low_already_comes_all_the_way_back() {
        // started at nice 19 and best-effort level 4: going back needs no raise, so it works for any account
        let mut cmd = std::process::Command::new("sleep");
        cmd.arg("30");
        unsafe {
            cmd.pre_exec(|| {
                libc::setpriority(libc::PRIO_PROCESS, 0, 19);
                libc::syscall(libc::SYS_ioprio_set, IOPRIO_WHO_PROCESS, 0, ioprio_value(IOPRIO_CLASS_BE, 4));
                Ok(())
            })
        };
        let s = StandIn(cmd.spawn().expect("sleep"));
        let pid = s.0.id();
        let be4 = ioprio_value(IOPRIO_CLASS_BE, 4);
        assert_eq!((stat_nice(pid), get_ioprio(pid).unwrap()), (19, be4));
        let saved = turn_on(pid).unwrap();
        assert_eq!((stat_nice(pid), ioprio_class(get_ioprio(pid).unwrap())), (19, IOPRIO_CLASS_IDLE));
        assert!(can_go_back_for(pid, saved.main.nice));
        assert_eq!(turn_off(pid, &saved).unwrap(), Back { nice_refused: false });
        assert_eq!((stat_nice(pid), get_ioprio(pid).unwrap()), (19, be4));
    }

    #[test]
    fn limits_and_capabilities() {
        let limits = "Limit                     Soft Limit           Hard Limit           Units     \n\
                      Max open files            1024                 524288               files     \n\
                      Max nice priority         0                    0                    \n\
                      Max realtime priority     0                    0                    \n";
        assert_eq!(parse_nice_limit(limits), Some(0));
        assert_eq!(parse_nice_limit("Max nice priority         unlimited            unlimited\n"), Some(u64::MAX));
        assert_eq!(parse_nice_limit("Max open files 1 1\n"), None);
        assert!(parse_cap_sys_nice("Name:\tx\nCapEff:\t0000000000800000\n"));
        assert!(!parse_cap_sys_nice("CapEff:\t0000000000000000\n"));
        assert!(parse_cap_sys_nice("CapEff:\t000001ffffffffff\n"));
        // RLIMIT_NICE 0: lowering is fine, going back up from 19 is not, unless it was 19 already
        assert!(!can_go_back(0, Some(0), false));
        assert!(can_go_back(19, Some(0), false));
        // a limit of 20 allows nice 0 again, not -5
        assert!(can_go_back(0, Some(20), false));
        assert!(!can_go_back(-5, Some(20), false));
        assert!(can_go_back(-5, Some(0), true));
        assert!(!can_go_back(0, None, false));
    }

    #[test]
    fn io_classes() {
        assert_eq!(ioprio_value(IOPRIO_CLASS_IDLE, 0), 0x6000);
        assert_eq!(ioprio_class(ioprio_value(IOPRIO_CLASS_BE, 4)), IOPRIO_CLASS_BE);
    }
}

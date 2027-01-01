//! Efficiency mode, as on Windows 11: a program you pick gets the lowest processor priority (nice 19) and the idle disk
//! class (it reads and writes only when nothing else wants the disk); turning it off puts back what it had before.
//!
//! Linux keeps both per thread, so every thread of the process is changed (threads it starts later inherit it). What it had
//! before is kept in memory, per thread, while the Task Manager runs. An ordinary account may always lower a priority, but
//! raise it again only as far as the program's "Max nice priority" limit (RLIMIT_NICE) allows. Labyrinth OS gives every
//! session 20 (back down to nice 0, never below), so turning it off is complete there; where a higher priority than that was
//! had, it comes back to the limit's. Elsewhere the limit is usually 0, not at all: then the disk class is put back and the
//! processor priority stays low until the program restarts, and the Task Manager says so before turning it on and again
//! when it is turned off.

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
    /// Linux did not let the processor priority go back up at all (RLIMIT_NICE): it stays low until the program restarts.
    pub nice_refused: bool,
    /// It went back up only as far as the limit allows (this nice; under Labyrinth's limit 0, normal), not to the higher
    /// priority it had before.
    pub nice_capped: Option<i32>,
}

impl Back {
    /// Several processes' together (an app's).
    pub fn and(self, other: Back) -> Back {
        Back { nice_refused: self.nice_refused || other.nice_refused, nice_capped: self.nice_capped.max(other.nice_capped) }
    }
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

/// Takes a process out of Efficiency mode: each thread gets back what it had (threads started since get the main thread's), its
/// processor priority as far as the limit allows.
pub fn turn_off(pid: u32, saved: &Saved) -> io::Result<Back> {
    let mut back = Back::default();
    let lowest = lowest_nice(nice_limit(pid));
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
            Err(e) if matches!(e.raw_os_error(), Some(libc::EACCES) | Some(libc::EPERM)) => {
                // a higher priority than the limit allows: as far back as it does (Labyrinth's: normal, nice 0)
                let to = want.nice.max(lowest);
                if to < IDLE_NICE && set_nice(tid, to).is_ok() {
                    back.nice_capped = back.nice_capped.max(Some(to));
                } else {
                    back.nice_refused = true;
                }
            }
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

/// A running process's RLIMIT_NICE.
fn nice_limit(pid: u32) -> Option<u64> {
    std::fs::read_to_string(format!("/proc/{pid}/limits")).ok().and_then(|s| parse_nice_limit(&s))
}

/// The lowest nice value a program's RLIMIT_NICE lets an ordinary account give it, 20 - the limit: Labyrinth's 20 allows nice
/// 0, the usual 0 nothing below 20 (no raise at all).
pub fn lowest_nice(limit: Option<u64>) -> i32 {
    20 - limit.unwrap_or(0).min(40) as i32
}

/// The processor priority turning Efficiency mode off gives back to one that had `nice`: all of it when it was the lowest
/// already or with CAP_SYS_NICE, else as far as the program's RLIMIT_NICE allows; IDLE_NICE when not at all.
pub fn back_to(nice: i32, limit: Option<u64>, cap_sys_nice: bool) -> i32 {
    if cap_sys_nice {
        nice
    } else {
        nice.max(lowest_nice(limit)).min(IDLE_NICE)
    }
}

/// Whether turning it off later leaves a running process's processor priority at the lowest (its limit, this program's
/// capability).
pub fn stays_low_for(pid: u32, nice: i32) -> bool {
    let cap = std::fs::read_to_string("/proc/self/status").is_ok_and(|s| parse_cap_sys_nice(&s));
    nice < IDLE_NICE && back_to(nice, nice_limit(pid), cap) == IDLE_NICE
}

/// What the Task Manager says once Efficiency mode is off for `name`: its processes' `back` together, `failed` when one could
/// not be changed back.
pub fn off_note(name: &str, back: Back, failed: bool) -> String {
    if back.nice_refused {
        format!(
            "Turned off Efficiency mode for {name}. Its processor priority stays low until it restarts, because this system's \"Max nice \
             priority\" limit (RLIMIT_NICE) doesn't let it go back up."
        )
    } else if failed {
        format!("Turned off Efficiency mode for {name}, but some of its processes couldn't be changed back")
    } else if let Some(n) = back.nice_capped {
        format!("Turned off Efficiency mode for {name}. Its processor priority only went back up as far as its limit allows (nice {n}).")
    } else {
        format!("Turned off Efficiency mode for {name}")
    }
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

    /// This test's own CAP_SYS_NICE (root outside a container): with it every priority comes back, whatever the limit.
    fn have_cap_sys_nice() -> bool {
        std::fs::read_to_string("/proc/self/status").is_ok_and(|s| parse_cap_sys_nice(&s))
    }

    /// A stand-in `sleep` with RLIMIT_NICE `limit` (soft and hard) at nice `nice`, where this account may give them: lowering a
    /// limit needs no privilege, raising it above the hard one does (`ulimit -Hr`), and a nice below 20 - limit needs the limit.
    /// The tests read back what it got.
    fn stand_in(limit: u64, nice: i32) -> StandIn {
        let mut cmd = std::process::Command::new("sleep");
        cmd.arg("30");
        unsafe {
            cmd.pre_exec(move || {
                libc::setrlimit(libc::RLIMIT_NICE, &libc::rlimit { rlim_cur: limit, rlim_max: limit });
                libc::setpriority(libc::PRIO_PROCESS, 0, nice);
                Ok(())
            })
        };
        StandIn(cmd.spawn().expect("sleep"))
    }

    #[test]
    fn under_labyrinths_limit_turning_it_off_gives_back_normal_priority() {
        // Labyrinth OS gives every session RLIMIT_NICE 20 (its /etc/security/limits.d/20-labyrinth-nice.conf); a stand-in gets
        // it where the hard limit here allows that (CI's container has it: YGGDRASIL_TEST_NICE_LIMIT_REQUIRED)
        let s = stand_in(20, 0);
        let pid = s.0.id();
        if nice_limit(pid) != Some(20) {
            assert!(
                std::env::var_os("YGGDRASIL_TEST_NICE_LIMIT_REQUIRED").is_none(),
                "RLIMIT_NICE 20 could not be given: the hard limit here is below it (`ulimit -Hr`)"
            );
            eprintln!("skipped: the hard RLIMIT_NICE here is below 20 (`ulimit -Hr`), so Labyrinth's limit cannot be tried");
            return;
        }
        let before = Prio { nice: get_nice(pid).unwrap(), ioprio: get_ioprio(pid).unwrap() };
        assert_eq!((before.nice, stat_nice(pid)), (0, 0), "started at normal priority");
        assert!(!stays_low_for(pid, before.nice), "nothing to warn about before turning it on");
        let saved = turn_on(pid).unwrap();
        assert_eq!(saved.main, before);
        assert_eq!(stat_nice(pid), 19, "/proc/PID/stat shows nice 19");
        assert_eq!(ioprio_class(get_ioprio(pid).unwrap()), IOPRIO_CLASS_IDLE);
        assert!(is_in(pid, stat_nice(pid)), "read back from the process itself");
        assert_eq!(turn_off(pid, &saved).unwrap(), Back::default());
        assert_eq!((stat_nice(pid), get_ioprio(pid).unwrap()), (0, before.ioprio), "all the way back");
        assert!(!is_in(pid, stat_nice(pid)));
        // one that had a higher priority than normal (root's renice to -5) comes back as far as the limit allows: normal
        turn_on(pid).unwrap();
        let high = Saved { main: Prio { nice: -5, ioprio: before.ioprio }, threads: HashMap::new() };
        let back = turn_off(pid, &high).unwrap();
        if have_cap_sys_nice() {
            assert_eq!((stat_nice(pid), back), (-5, Back::default()));
        } else {
            assert_eq!((stat_nice(pid), back), (0, Back { nice_refused: false, nice_capped: Some(0) }));
        }
        assert_eq!(get_ioprio(pid).unwrap(), before.ioprio);
    }

    #[test]
    fn where_the_limit_is_missing_the_priority_stays_low_and_the_task_manager_says_so() {
        // RLIMIT_NICE 0, the usual outside Labyrinth (lowering a limit needs no privilege, so this runs anywhere)
        let s = stand_in(0, 0);
        let pid = s.0.id();
        assert_eq!(nice_limit(pid), Some(0));
        turn_on(pid).unwrap();
        assert_eq!(stat_nice(pid), 19);
        assert_eq!(ioprio_class(get_ioprio(pid).unwrap()), IOPRIO_CLASS_IDLE);
        // one put in before the Task Manager opened goes back to the defaults: nice 0, the disk class that follows the nice
        let back = turn_off(pid, &Saved::default()).unwrap();
        assert_ne!(ioprio_class(get_ioprio(pid).unwrap()), IOPRIO_CLASS_IDLE, "the disk class comes back all the same");
        if have_cap_sys_nice() {
            assert_eq!((stat_nice(pid), back), (0, Back::default()));
            return;
        }
        assert_eq!((stat_nice(pid), back), (19, Back { nice_refused: true, nice_capped: None }), "Linux refused the raise");
        assert!(stays_low_for(pid, 0), "said before turning it on");
        let note = off_note("Sleep", back, false);
        assert!(note.contains("stays low until it restarts") && note.contains("RLIMIT_NICE"), "{note}");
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
        assert!(!stays_low_for(pid, saved.main.nice));
        assert_eq!(turn_off(pid, &saved).unwrap(), Back::default());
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
        // RLIMIT_NICE 0 (or none read): lowering is fine, going back up from 19 is not, unless it was 19 already
        assert_eq!(back_to(0, Some(0), false), 19);
        assert_eq!(back_to(19, Some(0), false), 19);
        assert_eq!(back_to(0, None, false), 19);
        // Labyrinth's 20 allows nice 0 again, and -5 as far as 0
        assert_eq!(back_to(0, Some(20), false), 0);
        assert_eq!(back_to(10, Some(20), false), 10);
        assert_eq!(back_to(-5, Some(20), false), 0);
        // GameMode's group limit (nice -10: 30), unlimited, and CAP_SYS_NICE
        assert_eq!(back_to(-5, Some(30), false), -5);
        assert_eq!(back_to(-20, Some(u64::MAX), false), -20);
        assert_eq!(back_to(-5, Some(0), true), -5);
        assert_eq!((lowest_nice(Some(1)), lowest_nice(Some(40)), lowest_nice(Some(u64::MAX))), (19, -20, -20));
    }

    #[test]
    fn what_it_says_when_turned_off() {
        let refused = Back { nice_refused: true, nice_capped: None };
        let capped = Back { nice_refused: false, nice_capped: Some(0) };
        // an app's processes together: a refusal anywhere is said, and the lowest priority one came back to
        assert_eq!(Back::default().and(capped).and(refused), Back { nice_refused: true, nice_capped: Some(0) });
        assert_eq!(capped.and(Back { nice_capped: Some(5), ..capped }).nice_capped, Some(5));
        assert_eq!(off_note("Steam", Back::default(), false), "Turned off Efficiency mode for Steam");
        assert!(off_note("Steam", refused, true).contains("stays low until it restarts"));
        assert!(off_note("Steam", Back::default(), true).ends_with("some of its processes couldn't be changed back"));
        assert!(off_note("Steam", capped, false).contains("as far as its limit allows (nice 0)"));
    }

    #[test]
    fn io_classes() {
        assert_eq!(ioprio_value(IOPRIO_CLASS_IDLE, 0), 0x6000);
        assert_eq!(ioprio_class(ioprio_value(IOPRIO_CLASS_BE, 4)), IOPRIO_CLASS_BE);
    }
}

//! The process that reads a picture is locked in before it looks at it. A picture can come from anywhere, and what reads one is a lot of
//! code: with a mistake in it, a made-up picture could run a program of its own. In here that has the picture and nothing else: no
//! file can be opened (also none of the person's), nothing reaches the network, no other program is started or touched, and no memory
//! becomes code. When the lock cannot be set, nothing is read.

use std::io::{Error, Result};

/// The most memory it can take.
const MEMORY: u64 = 6 << 30;
/// And the longest that it can keep a processor busy, in seconds.
const SECONDS: u64 = 60;

fn done(code: libc::c_long) -> Result<()> {
    if code < 0 {
        Err(Error::last_os_error())
    } else {
        Ok(())
    }
}

fn limit(what: libc::__rlimit_resource_t, most: u64) -> Result<()> {
    let l = libc::rlimit { rlim_cur: most, rlim_max: most };
    done(unsafe { libc::setrlimit(what, &l) } as libc::c_long)
}

/// Locks this process in for good. It keeps its standard input (the picture), its standard output (the pixels) and its standard error,
/// and must have no other thread. OUT: how much it may write.
pub fn lock_in(out: u64) -> Result<()> {
    unsafe {
        // it ends with the viewer, nobody can look into it, and nothing it runs can get more rights
        done(libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) as libc::c_long)?;
        done(libc::prctl(libc::PR_SET_DUMPABLE, 0) as libc::c_long)?;
        done(libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) as libc::c_long)?;
        done(libc::syscall(libc::SYS_close_range, 3, u32::MAX, 0))?;
    }
    limit(libc::RLIMIT_CORE, 0)?;
    limit(libc::RLIMIT_AS, MEMORY)?;
    limit(libc::RLIMIT_CPU, SECONDS)?;
    limit(libc::RLIMIT_FSIZE, out)?;
    limit(libc::RLIMIT_NOFILE, 3)?;
    no_files();
    only(&allowed())
}

/// Landlock: no file of the computer, whatever call is used. A second lock beside the filter, for kernels that have it.
fn no_files() {
    #[repr(C)]
    struct Ruleset {
        fs: u64,
        net: u64,
        scoped: u64,
    }
    unsafe {
        let none = std::ptr::null::<Ruleset>();
        let abi = libc::syscall(libc::SYS_landlock_create_ruleset, none, 0, 1u32);
        // what each version of it knows: the rights on files, those of the network, and signals and sockets of others
        let fs = match abi {
            ..1 => return,
            1 => (1 << 13) - 1,
            2 => (1 << 14) - 1,
            3 | 4 => (1 << 15) - 1,
            _ => (1 << 16) - 1,
        };
        let rules = Ruleset { fs, net: if abi >= 4 { 3 } else { 0 }, scoped: if abi >= 6 { 3 } else { 0 } };
        let size = if abi >= 6 {
            24
        } else if abi >= 4 {
            16
        } else {
            8
        };
        let fd = libc::syscall(libc::SYS_landlock_create_ruleset, &rules, size as usize, 0u32);
        if fd >= 0 {
            libc::syscall(libc::SYS_landlock_restrict_self, fd, 0u32);
            libc::close(fd as i32);
        }
    }
}

/// The calls that it needs: reading and writing what is open, memory, and ending.
fn allowed() -> Vec<libc::c_long> {
    vec![
        libc::SYS_read,
        libc::SYS_pread64,
        libc::SYS_write,
        libc::SYS_lseek,
        libc::SYS_fstat,
        libc::SYS_munmap,
        libc::SYS_mremap,
        libc::SYS_madvise,
        libc::SYS_brk,
        libc::SYS_futex,
        libc::SYS_getrandom,
        libc::SYS_clock_gettime,
        libc::SYS_sched_yield,
        // (its own number, and how many processors there are)
        libc::SYS_gettid,
        libc::SYS_sched_getaffinity,
        libc::SYS_sigaltstack,
        libc::SYS_rt_sigreturn,
        libc::SYS_rt_sigprocmask,
        libc::SYS_exit,
        libc::SYS_exit_group,
    ]
}

#[cfg(target_arch = "x86_64")]
const ARCH: u32 = 0xc000_003e;
#[cfg(target_arch = "aarch64")]
const ARCH: u32 = 0xc000_00b7;

/// The seccomp filter: ALLOWED, and memory that is not to become code. To open a file is refused: the standard library tries it when it
/// counts the processors, and does without. Anything else ends the process.
fn only(allowed: &[libc::c_long]) -> Result<()> {
    let line = |code: u32, k: u32, jt: u8, jf: u8| libc::sock_filter { code: code as u16, jt, jf, k };
    let load = |at: u32| line(libc::BPF_LD | libc::BPF_W | libc::BPF_ABS, at, 0, 0);
    let end = |with: u32| line(libc::BPF_RET | libc::BPF_K, with, 0, 0);
    let equal = |k: u32, jt: u8, jf: u8| line(libc::BPF_JMP | libc::BPF_JEQ | libc::BPF_K, k, jt, jf);
    // struct seccomp_data: the call's number at 0, the kind of processor at 4, the arguments from 16 on, 8 bytes each
    let mut filter = vec![load(4), equal(ARCH, 1, 0), end(libc::SECCOMP_RET_KILL_PROCESS), load(0)];
    for call in allowed {
        filter.push(equal(*call as u32, 0, 1));
        filter.push(end(libc::SECCOMP_RET_ALLOW));
    }
    for call in [libc::SYS_mmap, libc::SYS_mprotect] {
        filter.extend([
            equal(call as u32, 0, 4),
            load(16 + 2 * 8),
            line(libc::BPF_JMP | libc::BPF_JSET | libc::BPF_K, libc::PROT_EXEC as u32, 0, 1),
            end(libc::SECCOMP_RET_KILL_PROCESS),
            end(libc::SECCOMP_RET_ALLOW),
        ]);
    }
    filter.extend([
        equal(libc::SYS_openat as u32, 0, 1),
        end(libc::SECCOMP_RET_ERRNO | libc::EACCES as u32),
        end(libc::SECCOMP_RET_KILL_PROCESS),
    ]);
    let program = libc::sock_fprog { len: filter.len() as u16, filter: filter.as_mut_ptr() };
    done(unsafe { libc::syscall(libc::SYS_seccomp, libc::SECCOMP_SET_MODE_FILTER, 0, &program) })
}

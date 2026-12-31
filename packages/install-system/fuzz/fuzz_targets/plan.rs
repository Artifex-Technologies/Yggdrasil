//! The plan, fuzzed: any bytes on standard input are read and checked as the program does, and given to the whole program on
//! a computer that runs nothing (every program "fails" and is only written down). Never a panic; a refused plan (exit code 2)
//! runs no program; every run ends with DONE or an ERROR line.
#![no_main]

use install_system::install::Host;
use install_system::py::{Fail, R};
use install_system::sys::{Beside, Clock, Head, Job, Output, System};
use libfuzzer_sys::fuzz_target;

#[derive(Default)]
struct Nothing {
    calls: usize,
    last: String,
}

impl System for Nothing {
    fn run(&mut self, _argv: &[String], _stdin: Option<&str>) -> R<Output> {
        self.calls += 1;
        Ok(Output { code: 1, stdout: String::new(), stderr: "not run\n".into() })
    }
    fn together(&mut self, jobs: &[Vec<Vec<String>>]) -> R<Vec<Job>> {
        Ok(jobs.iter().map(|job| Job { outputs: job.iter().take(1).map(|argv| self.run(argv, None).unwrap()).collect(), ms: 0 }).collect())
    }
    fn stream(&mut self, _argv: &[String], _quiet_ms: Option<u64>, _line: &mut dyn FnMut(Option<&str>) -> R<Option<String>>) -> R<(i32, String)> {
        self.calls += 1;
        Ok((1, String::new()))
    }
    fn sleep_ms(&mut self, _ms: u64) {}
    fn lower_priority(&mut self) {}
    fn own_mounts(&mut self) -> std::io::Result<()> {
        Ok(())
    }
    fn node_ready(&mut self, _node: &str) -> bool {
        true
    }
    fn clock(&mut self) -> Clock {
        std::sync::Arc::new(|| 0)
    }
    fn random(&mut self, n: usize) -> Vec<u8> {
        vec![0; n]
    }
    fn account_exists(&mut self, login: &str) -> bool {
        login == "taken"
    }
    fn fat_free(&mut self, _dev: &str) -> Option<i128> {
        None
    }
    fn fat_holds(&mut self, _dev: &str, _path: &str) -> Option<bool> {
        None
    }
    fn beside(&mut self, _argv: &[String]) -> R<Box<dyn Beside>> {
        self.calls += 1;
        Err(Fail::Crash("not run".into()))
    }
    fn held(&mut self, _disk: &str) -> bool {
        false
    }
    fn first_bytes(&mut self, _argv: &[String], _n: usize) -> R<Head> {
        self.calls += 1;
        Ok(Head { bytes: vec![], code: Some(1), stderr: "not run\n".into() })
    }
    fn euid(&mut self) -> u32 {
        0
    }
    fn out(&mut self, line: &str) -> R<()> {
        self.last = line.to_string();
        Ok(())
    }
    fn err(&mut self, _line: &str) {}
}

fuzz_target!(|data: &[u8]| {
    if let Ok(plan) = install_system::read_plan(data) {
        // checked for an OS on each boot loader (YGG-443: a boot partition only with systemd-boot)
        for boot_loader in [install_system::conf::Loader::Grub, install_system::conf::Loader::SystemdBoot] {
            let os = install_system::conf::Os { boot_loader, ..Default::default() };
            let mut exists = |l: &str| l == "taken";
            let _ = install_system::plan::check_plan(
                &plan,
                &os,
                &mut install_system::plan::Ask { zoneinfo: "/usr/share/zoneinfo", account_exists: &mut exists },
            );
        }
        let _ = plan.dumps();
        let _ = plan.py_str();
    }
    // the whole program; the live system's places point nowhere, so no install gets past its first check
    let host = Host {
        integration_dirs: vec![],
        os_release: "/nonexistent".into(),
        zoneinfo: "/usr/share/zoneinfo".into(),
        efi: "/nonexistent".into(),
        resolv_conf: "/nonexistent".into(),
        nm_connections: "/nonexistent".into(),
        prefetch: "/nonexistent".into(),
        updates: "/nonexistent".into(),
        pacman_db: "/nonexistent".into(),
        pacman_conf: "/nonexistent".into(),
        copytoram: "/nonexistent".into(),
        cmdline: "/nonexistent".into(),
        pacman_gnupg: "/nonexistent".into(),
        keys: "/nonexistent/keys".into(),
        mkinitcpio_conf: "/nonexistent".into(),
        dmi: "/nonexistent".into(),
        sys_block: "/nonexistent".into(),
        dev: "/nonexistent".into(),
        meminfo: "/nonexistent".into(),
        medium_check: "/nonexistent".into(),
        boot_medium: "/nonexistent".into(),
        install_lock: "/nonexistent/install.lock".into(),
        tpm: "/nonexistent".into(),
    };
    let env = install_system::Env { sfs: Some("/nonexistent".into()), target: Some("/nonexistent/target".into()) };
    let mut sys = Nothing::default();
    let code = install_system::main_with(&[], Box::new(std::io::Cursor::new(data.to_vec())), &env, host, &mut sys);
    assert!([1, 2].contains(&code), "{code}");
    assert!(code != 2 || sys.calls == 0, "a refused plan ran a program");
    assert!(sys.last.starts_with("DONE") || sys.last.starts_with("ERROR "), "{}", sys.last);
});

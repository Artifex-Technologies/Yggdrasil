//! Which programs of this user run now, by name, read in /proc. The desktop's scopes tell of the apps it started; this also sees
//! one started from a terminal, at sign-in or by another program.

use std::collections::BTreeSet;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

use yggdrasil_gametime::{base, parse_cmdline};

/// The names, in lower case: of each process's program, and of what it calls itself; for one that runs another's code, of that
/// too: `python /usr/bin/pip` is `pip`, and `electron /usr/lib/obsidian/app.asar` is `obsidian` (every folder in the path).
pub fn programs(proc: &Path) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    // SAFETY: always succeeds
    let me = unsafe { libc::geteuid() };
    for e in std::fs::read_dir(proc).into_iter().flatten().flatten() {
        let dir = e.path();
        let pid = e.file_name().to_str().is_some_and(|n| n.bytes().all(|b| b.is_ascii_digit()));
        if !pid || !std::fs::metadata(&dir).is_ok_and(|m| m.uid() == me) {
            continue;
        }
        if let Ok(exe) = std::fs::read_link(dir.join("exe")) {
            let exe = exe.to_string_lossy();
            // a program updated while it runs
            out.insert(base(exe.strip_suffix(" (deleted)").unwrap_or(&exe)).to_lowercase());
        }
        let Ok(raw) = std::fs::read(dir.join("cmdline")) else { continue };
        let argv = parse_cmdline(&raw);
        let Some(first) = argv.first() else { continue };
        let program = base(first).to_lowercase();
        if let Some(code) = argv[1..].iter().find(|a| !a.starts_with('-')) {
            if program.starts_with("electron") {
                out.extend(code.split('/').filter(|p| !p.is_empty()).map(str::to_lowercase));
            } else if program.starts_with("python") || program.starts_with("node") {
                out.insert(base(code).to_lowercase());
            }
        }
        out.insert(program);
    }
    out
}

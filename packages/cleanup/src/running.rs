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
    let mut add = |name: &str| {
        let name = name.to_lowercase();
        // pip3.13
        if name.strip_prefix("pip").is_some_and(|v| v.bytes().all(|b| b.is_ascii_digit() || b == b'.')) {
            out.insert("pip".to_string());
        }
        out.insert(name);
    };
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
            add(base(exe.strip_suffix(" (deleted)").unwrap_or(&exe)));
        }
        let Ok(raw) = std::fs::read(dir.join("cmdline")) else { continue };
        let argv = parse_cmdline(&raw);
        let Some(first) = argv.first() else { continue };
        let program = own_names(first, &mut add).to_lowercase();
        if program.starts_with("electron") {
            let code = argv[1..].iter().find(|a| !a.starts_with('-'));
            code.into_iter().flat_map(|c| c.split('/')).filter(|p| !p.is_empty()).for_each(&mut add);
        } else if program.starts_with("python") {
            python_code(&argv[1..]).into_iter().for_each(&mut add);
        } else if program.starts_with("node") {
            node_code(&argv[1..]).into_iter().for_each(&mut add);
        }
    }
    out
}

/// What a process calls itself in its first argument: a path, whose name may have a space in it, or a title of its own, whose
/// first word is the program (npm is "npm install foo", all in this one argument).
fn own_names<'a>(first: &'a str, add: &mut impl FnMut(&str)) -> &'a str {
    // Chromium's helpers have their options in it too
    let whole = first.split(" -").next().unwrap_or(first);
    let word = whole.split(' ').next().unwrap_or(whole);
    add(base(word));
    // the paths in a title ("npm install ./code") are no program's
    let whole = if word.contains(['/', '\\']) { base(whole) } else { whole };
    add(whole);
    whole
}

/// The script Python runs, or the module after `-m`; None for `-c` and for no script at all.
fn python_code(args: &[String]) -> Option<&str> {
    let mut args = args.iter().map(String::as_str);
    while let Some(arg) = args.next() {
        let Some(letters) = arg.strip_prefix('-').filter(|l| !l.is_empty() && !l.starts_with('-')) else {
            match arg {
                "--check-hash-based-pycs" => args.next(),
                "--" => return args.next().map(base),
                _ if arg.starts_with("--") => continue,
                _ => return Some(base(arg)),
            };
            continue;
        };
        // several options in one ("-Im pip"), and a value right behind its letter ("-Wignore")
        if let Some(at) = letters.find(['m', 'c', 'W', 'X']) {
            let value = Some(&letters[at + 1..]).filter(|v| !v.is_empty()).or_else(|| args.next());
            match letters.as_bytes()[at] {
                b'm' => return value?.split('.').next(),
                b'c' => return None,
                _ => {}
            }
        }
    }
    None
}

/// The script Node runs.
fn node_code(args: &[String]) -> Option<&str> {
    const WITH_VALUE: [&str; 7] = ["-r", "--require", "--import", "--loader", "--experimental-loader", "-C", "--conditions"];
    let mut args = args.iter().map(String::as_str);
    while let Some(arg) = args.next() {
        if WITH_VALUE.contains(&arg) {
            args.next();
        } else if !arg.starts_with('-') {
            return Some(base(arg));
        }
    }
    None
}

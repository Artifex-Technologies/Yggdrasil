//! minos-cloud: link local folders to cloud folders and verify they match.
//!
//!   minos-cloud link NAME LOCAL_DIR REMOTE     e.g. link docs ~/Documents/Github "proton:My files/Documents/Github"
//!   minos-cloud links
//!   minos-cloud verify [NAME]                  exit 0 only if every file was matched by hash
//!   minos-cloud unlink NAME
//!   minos-cloud park-uploads [N]               set aside the uploads waiting in Proton Drive's cache when there are more than N (default 50)
//!   minos-cloud resume-uploads                 write the parked files back through the mount (the unit runs both)
//!   minos-cloud proton-defaults                add replace_existing_draft = true to rclone's `proton` remote when it is missing
//!                                              (the unit runs it before rclone; the config's contents are never printed)
//!
//! Read-only: verification never changes either side. Needs `rclone` on PATH.

use std::path::PathBuf;
use std::process::ExitCode;

use minos_core::cloud::{self, Link, Problem};
use minos_core::held;

/// The Proton Drive mount's unit runs these two around rclone; they need no link file.
fn upload_command(args: &[&str]) -> Option<ExitCode> {
    let (parked, cache) = (held::parked_dir()?, cloud::cache_root()?);
    match args {
        ["park-uploads", rest @ ..] => {
            let limit = rest.first().and_then(|n| n.parse().ok()).unwrap_or(held::PARK_ABOVE);
            let (data, meta) = (cache.join("vfs").join("proton"), cache.join("vfsMeta").join("proton"));
            Some(match held::park(&data, &meta, &parked, limit) {
                Ok(0) => ExitCode::SUCCESS,
                Ok(n) => {
                    println!("{n} waiting uploads set aside; they are written back once the mount is up");
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("cannot set the waiting uploads aside: {e}");
                    ExitCode::from(1)
                }
            })
        }
        // the unit's ExecStartPost must return at once, so the slow part runs as its own process
        ["resume-uploads"] => {
            if !parked.is_dir() {
                return Some(ExitCode::SUCCESS);
            }
            let exe = std::env::current_exe().ok()?;
            Some(match std::process::Command::new(exe).arg("resume-uploads-run").stdin(std::process::Stdio::null()).spawn() {
                Ok(_) => ExitCode::SUCCESS,
                Err(e) => {
                    eprintln!("cannot start writing the parked uploads back: {e}");
                    ExitCode::from(1)
                }
            })
        }
        ["resume-uploads-run"] => {
            let mount = dirs::home_dir()?.join("ProtonDrive");
            let left = held::resume(&parked, &mount);
            Some(if left == 0 { ExitCode::SUCCESS } else { ExitCode::from(1) })
        }
        _ => None,
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args == ["proton-defaults"] {
        return match cloud::ensure_proton_replace_draft() {
            Ok(changed) => {
                if changed {
                    println!("rclone's proton remote now replaces a stale upload draft (replace_existing_draft = true)");
                }
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("{e}");
                ExitCode::from(1)
            }
        };
    }
    if let Some(code) = upload_command(&args.iter().map(String::as_str).collect::<Vec<_>>()) {
        return code;
    }
    let Some(path) = cloud::links_path() else {
        eprintln!("no config directory on this system");
        return ExitCode::from(2);
    };
    let mut links = cloud::load_links(&path);

    match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        ["link", name, local, remote] => {
            let local = PathBuf::from(local);
            if !local.is_dir() {
                eprintln!("{} is not a folder", local.display());
                return ExitCode::from(2);
            }
            links.retain(|l| l.name != *name);
            links.push(Link { name: name.to_string(), local, remote: remote.to_string() });
            if let Err(e) = cloud::save_links(&path, &links) {
                eprintln!("cannot save links: {e}");
                return ExitCode::from(2);
            }
            println!("linked {name}");
            ExitCode::SUCCESS
        }
        ["unlink", name] => {
            links.retain(|l| l.name != *name);
            match cloud::save_links(&path, &links) {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => {
                    eprintln!("cannot save links: {e}");
                    ExitCode::from(2)
                }
            }
        }
        ["links"] => {
            for l in &links {
                let state = cloud::last_report(&l.name).map(|r| r.summary()).unwrap_or_else(|| "not verified".into());
                println!("{}\t{} <-> {}\t{}", l.name, l.local.display(), l.remote, state);
            }
            ExitCode::SUCCESS
        }
        ["verify"] | ["verify", _] => {
            let wanted = args.get(1);
            let todo: Vec<&Link> = links.iter().filter(|l| wanted.is_none_or(|w| &l.name == w)).collect();
            if todo.is_empty() {
                eprintln!("no matching link (see `minos-cloud links`)");
                return ExitCode::from(2);
            }
            let mut all_ok = true;
            for l in todo {
                match cloud::verify_link(l) {
                    Ok(r) => {
                        println!("{}: {}", l.name, r.summary());
                        for p in r.problems.iter().take(50) {
                            match p {
                                Problem::MissingLocal(f) => println!("  missing locally:   {f}"),
                                Problem::MissingRemote(f) => println!("  not uploaded yet:  {f}"),
                                Problem::SizeDiffers(f) => println!("  size differs:      {f}"),
                                Problem::HashDiffers(f) => println!("  CONTENT differs:   {f}"),
                            }
                        }
                        if r.problems.len() > 50 {
                            println!("  ... and {} more", r.problems.len() - 50);
                        }
                        all_ok &= r.is_fully_verified();
                    }
                    Err(e) => {
                        eprintln!("{}: {e}", l.name);
                        all_ok = false;
                    }
                }
            }
            if all_ok {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(1)
            }
        }
        _ => {
            eprintln!(
                "usage: minos-cloud link NAME LOCAL REMOTE | links | verify [NAME] | unlink NAME | park-uploads [N] | resume-uploads | proton-defaults"
            );
            ExitCode::from(2)
        }
    }
}

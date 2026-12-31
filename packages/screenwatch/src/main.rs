//! yggdrasil-screenwatch: watches for a screen that stands still (what the user service runs).
//!
//!   yggdrasil-screenwatch           watch
//!   yggdrasil-screenwatch status    what stands still now and what was written down last; also over SSH
//!
//! With no screen in trouble this is one blocking wait: no connection, no thread, nothing that comes round.

use yggdrasil_screenwatch::record::{self, Record};
use yggdrasil_screenwatch::system::{self, System, Waiter};
use yggdrasil_screenwatch::watch::{left_open, Next, Watch, World};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(mut world) = System::new() else {
        eprintln!("yggdrasil-screenwatch: no XDG_RUNTIME_DIR: not in a sign-in");
        std::process::exit(1);
    };
    match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        [] => {}
        ["status"] => return print!("{}", system::status(&world.run, world.record.as_deref())),
        _ => {
            eprintln!("usage: yggdrasil-screenwatch [status]");
            std::process::exit(2);
        }
    }
    // before the first look, so no note is slept through
    let waiter = Waiter::new(&world.run).unwrap_or_else(|e| {
        eprintln!("yggdrasil-screenwatch: {} cannot be watched: {e}", world.run.display());
        std::process::exit(1);
    });
    let last = record::path().and_then(|p| Record::load(&p));
    if let Some(r) = left_open(&mut world, last) {
        if world.tell_left(&r) {
            world.keep(&Record { told: true, ..r });
        }
    }
    let mut watch = Watch::new(&world);
    loop {
        match watch.look(&mut world) {
            Next::Note => waiter.wait(),
            Next::After(d) => {
                std::thread::sleep(d);
                waiter.drain();
            }
        }
    }
}

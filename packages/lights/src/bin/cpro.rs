//! /usr/lib/yggdrasil/lights-cpro: one built-in effect for one LED channel of a Corsair Commander Pro (lights::cpro has the
//! commands and why they are sent once). Root, because the device node also sets the fan and pump speeds; this program builds
//! lighting commands only. `--dry-run` prints the commands and opens nothing.
//!
//! Exit codes: 0 sent and nothing refused, 1 the device refused a command, 2 the request is not understood, 3 no Commander Pro,
//! 4 the device could not be opened or written.

use lights::cpro::{self, Port};
use std::path::Path;

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let dry = args.first().is_some_and(|a| a == "--dry-run");
    if dry {
        args.remove(0);
    }
    let r = match cpro::request(&args) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("lights-cpro: {e}");
            std::process::exit(2);
        }
    };
    let packets = cpro::apply(r.channel, r.leds, &r.effect, r.brightness);
    if dry {
        for p in &packets {
            let used = p.iter().rposition(|b| *b != 0).map_or(1, |i| i + 1).max(2);
            println!("{}", p[..used].iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(" "));
        }
        return;
    }
    let nodes = cpro::find(Path::new("/sys"));
    let Some(node) = nodes.first() else {
        eprintln!("lights-cpro: no Corsair Commander Pro is connected");
        std::process::exit(3);
    };
    let went = cpro::Device::open(node).and_then(|mut d| {
        let d: &mut dyn Port = &mut d;
        cpro::exchange(d, &packets)
    });
    match went {
        Err(e) => {
            eprintln!("lights-cpro: {}: {e}", node.display());
            std::process::exit(4);
        }
        Ok(rep) => {
            println!(
                "channel {}: {} sent ({} commands: {} answered, {} answer(s) went to the fan driver, {} refused)",
                r.channel + 1,
                r.effect.mode.name(),
                rep.sent,
                rep.accepted,
                rep.unanswered,
                rep.refused.len()
            );
            if !rep.done() {
                eprintln!(
                    "lights-cpro: the device refused: {}",
                    rep.refused.iter().map(|b| format!("0x{b:02x}")).collect::<Vec<_>>().join(", ")
                );
                std::process::exit(1);
            }
        }
    }
}

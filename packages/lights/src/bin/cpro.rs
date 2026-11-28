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
    let ask = match cpro::ask(&args) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("lights-cpro: {e}");
            std::process::exit(2);
        }
    };
    let packets = match &ask {
        cpro::Ask::Effect(r) => cpro::commands(r),
        cpro::Ask::Read => cpro::read(),
        cpro::Ask::Flash(channel, leds, colour) => cpro::flash(*channel, *leds, *colour),
    };
    let hex = |b: &[u8]| b.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(" ");
    if dry {
        for p in &packets {
            let used = p.iter().rposition(|b| *b != 0).map_or(1, |i| i + 1).max(2);
            println!("{}", hex(&p[..used]));
        }
        return;
    }
    let nodes = cpro::find(Path::new("/sys"));
    let Some(node) = nodes.first() else {
        eprintln!("lights-cpro: no Corsair Commander Pro is connected");
        std::process::exit(3);
    };
    let mut device = match cpro::Device::open(node) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("lights-cpro: {}: {e}", node.display());
            std::process::exit(4);
        }
    };
    let port: &mut dyn Port = &mut device;
    if ask == cpro::Ask::Read {
        // each question and its raw answer; an answer may be one to the fan driver's own command (they arrive here too)
        match cpro::answers(port, &packets) {
            Ok(got) => {
                for (p, a) in packets.iter().zip(got) {
                    println!("asked {}: {}", hex(&p[..2]), a.map_or("no answer".to_string(), |a| hex(&a)));
                }
            }
            Err(e) => {
                eprintln!("lights-cpro: {}: {e}", node.display());
                std::process::exit(4);
            }
        }
        return;
    }
    let what = match &ask {
        cpro::Ask::Effect(r) => format!("channel {}: {}", r.channel + 1, r.effect.mode.name()),
        cpro::Ask::Flash(channel, leds, _) => format!("channel {}: one live frame on {} LEDs", channel + 1, (*leds).min(50)),
        cpro::Ask::Read => String::new(),
    };
    match cpro::exchange(port, &packets) {
        Err(e) => {
            eprintln!("lights-cpro: {}: {e}", node.display());
            std::process::exit(4);
        }
        Ok(rep) => {
            println!(
                "{what} sent ({} commands: {} answered, {} answer(s) went to the fan driver, {} refused)",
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

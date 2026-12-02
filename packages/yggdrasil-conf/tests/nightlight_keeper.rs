//! Night Light's keeper thread (nightlight::spawn) in a made-up home: what it sends to the screens for a command, the settings
//! written a moment after, and a change the other program writes heard at once (inotify), not at its next look (YGG-217).
//! Its own test program: the folders come from XDG_CONFIG_HOME and XDG_STATE_HOME, set before anything reads them.

use std::sync::mpsc::{channel, Receiver};
use std::time::Duration;

use yggdrasil_conf::nightlight::{self, Cmd};

fn next(rx: &Receiver<Option<[f64; 9]>>, within: Duration) -> Option<Option<[f64; 9]>> {
    rx.recv_timeout(within).ok()
}

#[test]
fn the_keeper_sends_saves_and_hears_the_other_program() {
    let home = std::env::temp_dir().join(format!("nightlight-keeper-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    // SAFETY: set before any thread of this test program reads the environment
    unsafe {
        std::env::set_var("HOME", &home);
        std::env::set_var("XDG_CONFIG_HOME", home.join("config"));
        std::env::set_var("XDG_STATE_HOME", home.join("state"));
    }
    let conf = home.join("config/yggdrasil/nightlight.conf");
    let (sent, heard) = channel();
    let tx = nightlight::spawn(Box::new(move |m| sent.send(m).is_ok()));
    assert_eq!(next(&heard, Duration::from_secs(5)), Some(None), "off at the start: no tint");

    // switched on by hand: the tint at once, the settings written a moment after
    tx.send(Cmd::Toggle(true)).unwrap();
    let on = next(&heard, Duration::from_secs(5)).expect("the tint is sent");
    assert_eq!(on, nightlight::matrix(nightlight::Settings::default().temp));
    std::thread::sleep(Duration::from_millis(900));
    assert!(nightlight::parse(&std::fs::read_to_string(&conf).unwrap()).light, "written");

    // the other program (Settings) writes a warmer one: heard at once, not a minute later
    let warmer = nightlight::Settings { temp: 2500, light: true, ..Default::default() };
    let tmp = conf.with_extension("conf.new");
    std::fs::write(&tmp, nightlight::build(&warmer)).unwrap();
    std::fs::rename(&tmp, &conf).unwrap();
    assert_eq!(next(&heard, Duration::from_secs(3)), Some(nightlight::matrix(2500)), "the other program's tint followed");

    // nothing else wakes it to send anything: no schedule, so it only waits
    assert_eq!(next(&heard, Duration::from_secs(2)), None);
    drop(tx);
    std::thread::sleep(Duration::from_millis(200));
    std::fs::remove_dir_all(&home).unwrap();
}

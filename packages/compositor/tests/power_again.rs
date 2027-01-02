//! A screen turned off and on again in one go (`power NAME again`, outputpower.rs; YGG-863): what yggdrasil-screenwatch's button does
//! for a screen that the driver has left frozen. Headless screens take it only with YGGDRASIL_COMPOSITOR_POWER_AGAIN=1.

mod common;

use common::*;
use wayland_protocols::ext::session_lock::v1::client::ext_session_lock_manager_v1::ExtSessionLockManagerV1;
use wayland_protocols_wlr::output_power_management::v1::client::{
    zwlr_output_power_manager_v1::ZwlrOutputPowerManagerV1, zwlr_output_power_v1::Mode,
};
use wayland_protocols_wlr::screencopy::v1::client::zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1;

/// Two headless screens that `power NAME again` works for, as it does for real ones.
fn with_again(outputs: &str) -> Compositor {
    Compositor::start_env(&["--outputs", outputs, "--size", "800x600"], &[("YGGDRASIL_COMPOSITOR_POWER_AGAIN", "1")], |_| {})
}

/// The `outputs` line of a screen.
fn line(comp: &Compositor, name: &str) -> String {
    let lines = comp.must("outputs");
    lines.iter().find(|l| l.split(' ').next() == Some(name)).unwrap_or_else(|| panic!("no {name}: {lines:?}")).clone()
}

/// The command is refused for that reason, and `outputs` does not offer it.
fn refused(comp: &Compositor, name: &str, why: &str) {
    let e = comp.ctl(&format!("power {name} again")).expect_err("refused");
    assert!(e.contains(why), "{e}");
    assert!(!line(comp, name).ends_with(" again"), "{}", line(comp, name));
}

#[test]
fn a_screen_goes_off_and_on_again_and_everything_stays_where_it_is() {
    let _l = limit(60, "off and on again");
    let comp = with_again("2");
    let mut c = comp.connect();
    let w = c.window("test.w", "W");
    c.draw(&w, (200, 100), 0xff0000ff);
    comp.must("workspace 2");
    comp.must("workspace 1");
    comp.must("pointer 900 300");
    let mgr: ZwlrOutputPowerManagerV1 = c.globals.bind(&c.qh, 1..=1, ()).expect("wlr-output-power");
    let _control = mgr.get_output_power(&c.wl_outputs[1], &c.qh, 1);
    c.until("the mode", |s| s.power.get(&1) == Some(&1));
    settle(&comp);
    let all = |comp: &Compositor| ["windows", "workspace", "cursor", "focus", "screens", "main"].map(|q| comp.must(q));
    let before = all(&comp);
    assert!(comp.must("outputs").iter().all(|l| l.ends_with(" again")), "{:?}", comp.must("outputs"));

    // held while its GPU does not switch it off: it is off and comes back by itself
    comp.must("refuse-frames HEADLESS-2 on");
    comp.must("power HEADLESS-2 again");
    c.until("off", |s| s.power[&1] == 0);
    assert!(line(&comp, "HEADLESS-2").ends_with(" power=off"), "{}", line(&comp, "HEADLESS-2"));
    // one at a time, of all screens
    refused(&comp, "HEADLESS-2", "HEADLESS-2 is being turned off and on already");
    refused(&comp, "HEADLESS-1", "HEADLESS-2 is being turned off and on already");
    // the wheel over it, which lights a dark screen, leaves it to that
    comp.must("wheel 1");
    assert!(line(&comp, "HEADLESS-2").ends_with(" power=off"), "{}", line(&comp, "HEADLESS-2"));
    comp.must("refuse-frames HEADLESS-2 off");
    c.until("on again", |s| s.power[&1] == 1);
    settle(&comp);
    assert_eq!(all(&comp), before);
    // (a second command may have waited until the first was through)
    refused(&comp, "HEADLESS-2", "HEADLESS-2 was turned off and on just now");
    assert!(line(&comp, "HEADLESS-1").ends_with(" again"), "{}", line(&comp, "HEADLESS-1"));

    // the same with nothing in its way
    let from = comp.log_len();
    comp.must("power HEADLESS-1 again");
    comp.wait(5, "on again", |c| !line(c, "HEADLESS-1").ends_with(" again") && !line(c, "HEADLESS-1").contains("power=off"));
    refused(&comp, "HEADLESS-1", "HEADLESS-1 was turned off and on just now");
    assert!(comp.logged(from, "HEADLESS-1: turned off and on again, as asked"));
    assert_eq!(all(&comp), before);
}

#[test]
fn a_screen_that_is_to_come_back_stays_off_when_it_is_turned_off_meanwhile() {
    let _l = limit(60, "off and on again, overtaken");
    let comp = with_again("2");
    let mut c = comp.connect();
    let mgr: ZwlrOutputPowerManagerV1 = c.globals.bind(&c.qh, 1..=1, ()).expect("wlr-output-power");
    let control = mgr.get_output_power(&c.wl_outputs[1], &c.qh, 1);
    comp.must("refuse-frames HEADLESS-2 on");
    comp.must("power HEADLESS-2 again");
    // as yggdrasil-idle does it
    control.set_mode(Mode::Off);
    c.roundtrip();
    comp.must("refuse-frames HEADLESS-2 off");
    comp.wait(5, "it is dark", |c| c.screenshot("HEADLESS-2").count((0, 0, 800, 600), (0, 0, 0)) == 800 * 600);
    settle(&comp);
    refused(&comp, "HEADLESS-2", "HEADLESS-2 is off");
    assert!(line(&comp, "HEADLESS-2").ends_with(" power=off"));
    // (and the other can be: nothing is under way)
    assert!(line(&comp, "HEADLESS-1").ends_with(" again"));
    // the next input lights it as ever
    comp.must("power HEADLESS-2 on");
    assert!(line(&comp, "HEADLESS-2").ends_with(" again"));

    // unplugged meanwhile: nothing waits for it, and plugged in again it is on
    comp.must("refuse-frames HEADLESS-2 on");
    comp.must("power HEADLESS-2 again");
    comp.must("remove-output HEADLESS-2");
    assert!(line(&comp, "HEADLESS-1").ends_with(" again"), "{}", line(&comp, "HEADLESS-1"));
    assert!(comp.ctl("power HEADLESS-2 again").unwrap_err().contains("no output HEADLESS-2"));
    comp.must("add-output 800x600 HEADLESS-2");
    assert!(line(&comp, "HEADLESS-2").ends_with(" again"), "{}", line(&comp, "HEADLESS-2"));
}

#[test]
fn a_screen_that_cannot_be_switched_off_is_lit_again() {
    let _l = limit(60, "never off");
    let comp = with_again("1");
    comp.must("refuse-frames HEADLESS-1 on");
    let from = comp.log_len();
    comp.must("power HEADLESS-1 again");
    comp.wait(30, "it is lit", |c| !line(c, "HEADLESS-1").contains("power=off"));
    assert!(comp.logged(from, "HEADLESS-1: couldn't be turned off and on again"));
    refused(&comp, "HEADLESS-1", "HEADLESS-1 was turned off and on just now");
}

#[test]
fn a_screen_that_is_streamed_copied_or_locked_is_not_turned_off_and_on() {
    let _l = limit(60, "who may not");
    // a headless screen is none to turn off and on, unless a test says so
    let plain = Compositor::start(&["--outputs", "1", "--size", "800x600"]);
    refused(&plain, "HEADLESS-1", "HEADLESS-1 is no real screen");
    drop(plain);

    let comp = with_again("2");
    let offered = |name: &str| comp.wait(5, "it is offered", |c| line(c, name).ends_with(" again"));
    // a virtual screen, and the monitors it keeps off
    comp.must("virtual-output add IPAD 800x600 alone");
    refused(&comp, "IPAD", "IPAD is a virtual screen");
    refused(&comp, "HEADLESS-1", "HEADLESS-1 is kept off by a virtual screen");
    comp.must("virtual-output remove IPAD");
    offered("HEADLESS-1");
    comp.must("virtual-output add IPAD 800x600");
    refused(&comp, "IPAD", "IPAD is a virtual screen");
    offered("HEADLESS-1");
    comp.must("virtual-output remove IPAD");

    // another terminal has the screens; the session is locked
    comp.must("away on");
    refused(&comp, "HEADLESS-1", "while another terminal has the screens");
    comp.must("away off");
    offered("HEADLESS-1");
    let mut l = comp.connect();
    let mgr: ExtSessionLockManagerV1 = l.globals.bind(&l.qh, 1..=1, ()).unwrap();
    let lock = mgr.lock(&l.qh, ());
    l.until("locked", |s| s.locked);
    refused(&comp, "HEADLESS-1", "while the session is locked");
    lock.unlock_and_destroy();
    l.roundtrip();
    offered("HEADLESS-1");

    // recorded through ext-image-copy-capture: for as long as the session is there
    let mut c = comp.connect();
    let (_, session) = c.capture_output(0, false);
    refused(&comp, "HEADLESS-1", "HEADLESS-1 is being recorded or streamed");
    offered("HEADLESS-2");
    session.destroy();
    c.roundtrip();
    offered("HEADLESS-1");
    // through wlr-screencopy: one picture is a screenshot, the next one of the same program is more
    let mgr: ZwlrScreencopyManagerV1 = c.globals.bind(&c.qh, 3..=3, ()).expect("wlr-screencopy");
    copy(&mut c, &mgr, 0, None, false);
    offered("HEADLESS-1");
    let mut other = comp.connect();
    let others: ZwlrScreencopyManagerV1 = other.globals.bind(&other.qh, 3..=3, ()).expect("wlr-screencopy");
    copy(&mut other, &others, 0, None, false);
    offered("HEADLESS-1");
    copy(&mut c, &mgr, 0, None, false);
    refused(&comp, "HEADLESS-1", "HEADLESS-1 is being recorded or streamed");
    offered("HEADLESS-2");

    // a copy, and the screen it copies
    let rules =
        "hl.monitor({ output = \"HEADLESS-2\", mode = \"800x600@60.00\", position = \"auto\", scale = 1, mirror = \"HEADLESS-1\" })\n";
    std::fs::create_dir_all(comp.dir.join("home/.config/yggdrasil")).unwrap();
    std::fs::write(comp.dir.join("home/.config/yggdrasil/monitors.lua"), rules).unwrap();
    comp.must("reload");
    refused(&comp, "HEADLESS-1", "HEADLESS-1 shows the same as another screen");
    refused(&comp, "HEADLESS-2", "HEADLESS-2 shows the same as another screen");
    // one that Settings has off
    std::fs::write(comp.dir.join("home/.config/yggdrasil/monitors.lua"), "hl.monitor({ output = \"HEADLESS-2\", disabled = true })\n")
        .unwrap();
    comp.must("reload");
    refused(&comp, "HEADLESS-2", "HEADLESS-2 is disabled");
}

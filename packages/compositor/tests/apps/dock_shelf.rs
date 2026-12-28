//! A dock whose icons got smaller: what lies beside its shelf (YGG-589).
use super::*;

/// Beside a thin shelf the pointer is on what lies below, but for the time a menu is open; hidden, the dock comes out along the whole edge.
#[test]
fn beside_a_thin_shelf() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(500, "a thin shelf");
    for edge in ["bottom", "left", "right"] {
        let mut t = Dock::start(LAPTOP, &panel, 36, &format!("dock_pos = {edge}\ndock_icon = 72\n"));
        let (_k, _p) = t.c.input();
        let all = Anchor::Top | Anchor::Bottom | Anchor::Left | Anchor::Right;
        let ground = t.c.layer_with(0, Layer::Bottom, "test-ground", all, (0, 0), -1, KeyboardInteractivity::None);
        t.c.draw_layer(&ground, 0xff102030);
        let _w = t.open(3);
        t.quiet();
        let (s, i) = (t.surface(), t.icon(20));
        assert!(i.size.0 < 40, "{i:?}");
        let (mx, my) = i.middle();
        let beside = match edge {
            "bottom" => (mx, s.at.1 + 4),
            "left" => (s.at.0 + s.size.0 - 4, my),
            _ => (s.at.0 + 4, my),
        };
        let on = |t: &mut Dock, at| {
            t.ctl("pointer", at);
            t.c.roundtrip();
            t.c.state.pointer_on == Some(ground.surface.id())
        };
        assert!(on(&mut t, beside), "{edge}: beside the shelf");
        assert!(!on(&mut t, (mx, my)), "{edge}: on it");
        for again in 0..2 {
            t.ctl("pointer", (mx, my));
            t.d.comp.must("click right");
            t.wait_popup("the menu", true);
            t.sleep(300);
            assert!(!on(&mut t, beside), "{edge} {again}: beside the shelf with a menu open");
            t.d.comp.must("click");
            t.wait_popup("the menu closed by a click beside the shelf", false);
            t.sleep(300);
            assert!(on(&mut t, beside), "{edge} {again}: beside the shelf after it");
        }
        t.conf("dock_autohide = yes");
        t.ctl("pointer", (640, 300));
        let out = |c: &Compositor| layer(&c.layers(), "yggdrasil-dock").is_some_and(|d| d.size.0 > 0);
        for at in [2, 200, 400, 600, 717, 900, 1277] {
            let p = match edge {
                "bottom" => (at, 719),
                "left" if at < 720 => (0, at),
                "right" if at < 720 => (1279, at),
                _ => continue,
            };
            t.d.comp.wait(LONG, "the dock hidden", |c| !out(c) && layer(&c.layers(), "yggdrasil-dock-edge").is_some());
            t.sleep(200);
            // (a corner can be the bar's)
            t.ctl("pointer", p);
            let end = Instant::now() + Duration::from_secs(5);
            while !out(&t.d.comp) && Instant::now() < end {
                t.sleep(30);
            }
            assert!(out(&t.d.comp), "{edge} {p:?}");
            t.sleep(500);
            assert!(out(&t.d.comp), "{edge} {p:?}: it stays");
            if at == 400 {
                assert!(on(&mut t, beside), "{edge}: beside the shelf that came out");
            }
            t.ctl("pointer", (640, 300));
        }
    }
}

/// The panel started again: the open apps stand in the compositor's order, nobody is lost.
#[test]
fn many_windows_are_all_there() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(200, "many windows");
    let mut t = Dock::start(LAPTOP, &panel, 2, "");
    let w: Vec<_> = [9, 5, 7].iter().map(|a| t.open(*a)).collect();
    t.wait_order("three", &[0, 1, 9, 5, 7]);
    w[1].toplevel.set_minimized();
    w[1].surface.commit();
    t.sleep(500);
    assert_eq!(t.order(), [0, 1, 9, 5, 7], "minimized");
    t.ctl("pointer", t.at(5));
    t.d.comp.must("click");
    t.sleep(500);
    assert_eq!(t.order(), [0, 1, 9, 5, 7], "restored");
    assert!(t.d.comp.focus().contains(&id(5)));
    let clients = t.d.comp.must("clients");
    let sent = clients.iter().find(|l| l.contains(&id(9))).and_then(|l| l.split('\t').next()).unwrap();
    for c in [&format!("send {sent} 2"), "key super+shift+2", "workspace 2"] {
        t.d.comp.must(c);
        t.sleep(400);
        assert_eq!(t.order(), [0, 1, 9, 5, 7], "{c}");
    }
}

/// The dock's screen is unplugged in a drag: the dock is on the other one, as it was, and answers.
#[test]
fn the_screen_goes_in_a_drag() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(200, "a screen unplugged");
    let mut t = Dock::start(&["--outputs", "2", "--size", "1280x720"], &panel, 4, "");
    let _open = [t.open(8), t.open(9)];
    t.wait_order("the dock", &[0, 1, 2, 3, 8, 9]);
    let list = t.list();
    let (from, to) = (t.icon(8).middle(), t.icon(1).middle());
    assert!(from.0 > 1280);
    t.ctl("pointer", from);
    t.d.comp.must("press");
    t.goes("pointer", from, to);
    t.wait_order("dragged", &[0, 8, 1, 2, 3, 9]);
    t.d.comp.must("remove-output HEADLESS-2");
    t.d.comp.wait(LONG, "the dock on the other screen", |c| {
        layer(&c.layers(), "yggdrasil-dock").is_some_and(|d| d.output == "HEADLESS-1" && d.size.0 > 0)
    });
    t.d.at_rest();
    t.d.comp.must("release");
    t.sleep(300);
    t.wait_order("as it was", &[0, 1, 2, 3, 8, 9]);
    assert_eq!(t.list(), list);
    t.ctl("pointer", t.icon(8).middle());
    t.d.comp.must("click");
    t.d.comp.wait(LONG, "it answers", |c| c.focus().contains(&id(8)));
}

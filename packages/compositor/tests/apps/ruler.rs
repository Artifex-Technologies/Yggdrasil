//! Screen Ruler (YGG-61): `yggdrasil-colorpicker --ruler` on the frozen screen: from the pointer to where the colour changes, from
//! corner to corner, by mouse and by keyboard. The size is what lands on the clipboard (a stand-in for wl-copy writes it down).

use super::words::Desk;
use super::*;

/// The screen with a white window.
fn with_a_window() -> Option<(Desk, Client, WinInfo)> {
    let d = Desk::with("YGGDRASIL_TEST_COLORPICKER", "--ruler", "", "")?;
    let mut c = Client::connect(&d.comp.wayland);
    let w = c.window("sheet", "Sheet");
    c.draw(&w, (240, 100), 0xffffffff);
    d.comp.wait(10, "the window", |x| x.window("sheet").is_some_and(|w| w.rect().2 > 0));
    let sheet = d.comp.window("sheet").unwrap();
    Some((d, c, sheet))
}

/// What the tool copied once these control words were given.
fn measured(d: &Desk, then: &[String]) -> String {
    let mut app = d.choosing();
    for line in then {
        d.comp.must(line);
    }
    assert_eq!(app.wait_exit(20), Some(0), "{}", app.log());
    d.given("copied")
}

#[test]
fn the_lines_run_to_the_windows_edges_and_a_click_copies_the_size() {
    let _l = limit(90, "the ruler over a window");
    let Some((d, _c, sheet)) = with_a_window() else { return };
    let (x, y, w, h) = sheet.rect();
    let middle = format!("pointer {} {}", x + w / 2, y + h / 2);
    let mut app = d.choosing();
    d.comp.must(&middle);
    // the line, in the accent colour, reaches across the white window and no farther
    let accent = |p: &Picture, x: i32| {
        let (r, g, b) = p.at(x as usize, (y + h / 2) as usize);
        (i32::from(r) - i32::from(b)).abs() > 40 || r.abs_diff(g) > 40
    };
    d.comp.wait(10, "the line", |c| accent(&c.screenshot("HEADLESS-1"), x + w / 4));
    let pic = d.comp.screenshot("HEADLESS-1");
    keep_shot(&pic, "ruler");
    assert!(accent(&pic, x + 2) && accent(&pic, x + w - 3), "from edge to edge");
    d.comp.must("key Escape");
    assert_eq!(app.wait_exit(20), Some(0), "{}", app.log());
    assert_eq!(d.words("copied"), "", "Escape copies nothing");
    assert_eq!(measured(&d, &[middle, "click".into()]), format!("{w} × {h}"));
    d.comp.wait(10, "the notification", |_| d.words("said").contains(&format!("|{w} × {h}|Copied")));
}

#[test]
fn a_drag_and_the_keyboard_measure_from_corner_to_corner() {
    let _l = limit(90, "the ruler from corner to corner");
    let Some((d, _c, _)) = with_a_window() else { return };
    let drag = ["pointer 100 100", "press", "pointer 219 149", "release"].map(String::from);
    assert_eq!(measured(&d, &drag), "120 × 50");
    let keys = [vec!["pointer 300 300", "key space"], vec!["key Right"; 9], vec!["key Down"; 4], vec!["key Return"]].concat();
    assert_eq!(measured(&d, &keys.into_iter().map(String::from).collect::<Vec<_>>()), "10 × 5");
}

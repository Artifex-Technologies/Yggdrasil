//! A window bigger than its screen (YGG-436): a new window is told the room it has (xdg_toplevel.configure_bounds), and one
//! whose program keeps it bigger than that room anyway (a GTK 3 dialog holding one long unbroken line, as VS Code's "open the
//! external website?") is drawn shrunk until all of it shows, a click on it reaching the program at the right spot in its own
//! pixels.

mod common;

use common::*;

fn blueish((r, g, b): (u8, u8, u8)) -> bool {
    b > 200 && r < 60 && g < 60
}

#[test]
fn a_window_bigger_than_its_screen_is_drawn_shrunk_and_takes_clicks_where_they_land() {
    let _limit = limit(60, "a_window_bigger_than_its_screen_is_drawn_shrunk_and_takes_clicks_where_they_land");
    let comp = Compositor::start(&["--size", "1600x900"]);
    let mut c = comp.connect();
    let w = c.window("toolong", "Too long");
    assert_eq!(c.state.wins[w.index].bounds, (1600, 900), "told the room it has");

    // red, with a blue box at its far right end, 4000 x 200 however small it is asked to be
    let marks = [(3800, 0, 200, 200, 0xff0000ff)];
    c.state.wins[w.index].size = (0, 0);
    c.draw_marked(&w, (4000, 200), 0xffff0000, &marks);
    comp.wait(5, "asked to be smaller", |_| true);
    c.roundtrip();
    assert!(c.state.wins[w.index].size.0 > 0 && c.state.wins[w.index].size.0 < 1600, "asked for less: {:?}", c.state.wins[w.index]);
    c.state.wins[w.index].size = (0, 0);
    c.draw_marked(&w, (4000, 200), 0xffff0000, &marks);

    // all of it on the screen, its right end too
    let blue = std::cell::Cell::new(None);
    comp.wait(5, "the window's right end drawn on the screen", |comp| {
        let p = comp.screenshot("HEADLESS-1");
        let mut found = None;
        for y in (0..p.h).step_by(2) {
            let xs: Vec<usize> = (0..p.w).filter(|&x| blueish(p.at(x, y))).collect();
            if let (Some(a), Some(b)) = (xs.first(), xs.last()) {
                found = Some(((a + b) / 2, y));
                break;
            }
        }
        if found.is_some() {
            blue.set(found);
        }
        found.is_some()
    });
    let (bx, by) = blue.get().unwrap();
    assert!(bx < 1600, "the far right end is on the screen: {bx}");

    // a click on it reaches the program inside the blue box, in its own pixels (4000 wide)
    let (_kb, _ptr) = c.input();
    comp.must(&format!("pointer {} {}", bx, by + 4));
    comp.must("click");
    c.until("the click reached the program", |s| !s.buttons.is_empty());
    let at = c.state.pointer_at;
    assert!(at.0 >= 3800.0 && at.0 < 4000.0, "the click lands in the blue box in the program's own pixels: {at:?}");
    assert!(at.1 >= 0.0 && at.1 < 200.0, "{at:?}");
}

//! The cards beside the dock's icons on every edge, screen and scale (YGG-589).
use super::*;

struct Screen {
    args: Vec<String>,
    px: (i32, i32),
    scale: f64,
    name: &'static str,
    off: f64,
}

fn screens() -> Vec<Screen> {
    let one = |w: i32, h: i32, s: f64| Screen {
        args: vec!["--output".into(), format!("{w}x{h}@{s}")],
        px: (w, h),
        scale: s,
        name: "HEADLESS-1",
        off: 0.0,
    };
    let mut v = vec![one(1024, 600, 1.0), one(1280, 720, 1.25), one(1920, 1080, 1.5), one(2560, 1440, 2.0), one(1024, 600, 1.25)];
    v.push(Screen {
        args: ["--output", "1600x900@1.25", "--output", "1920x1080@1.5"].map(String::from).to_vec(),
        px: (1920, 1080),
        scale: 1.5,
        name: "HEADLESS-2",
        off: 1280.0,
    });
    v
}

/// The box of what is in one colour (within 2) or, without one, of what differs from `was`, outside `not`; in pixels.
fn boxed(pic: &Picture, is: impl Fn(usize, usize) -> bool) -> Option<(i32, i32, i32, i32)> {
    let mut r: Option<(i32, i32, i32, i32)> = None;
    for y in 0..pic.h {
        for x in 0..pic.w {
            if is(x, y) {
                let (x, y) = (x as i32, y as i32);
                let (a, b, c, d) = r.unwrap_or((x, y, x, y));
                r = Some((a.min(x), b.min(y), c.max(x), d.max(y)));
            }
        }
    }
    r.map(|(a, b, c, d)| (a, b, c - a + 1, d - b + 1))
}

/// The part of the dock's surface that is `thick` from the screen's edge, all of it without one.
fn shelf(edge: &str, (x, y, w, h): (i32, i32, i32, i32), thick: Option<i32>) -> (i32, i32, i32, i32) {
    match (edge, thick) {
        (_, None) => (x, y, w, h),
        ("left", Some(t)) => (x, y, t, h),
        ("right", Some(t)) => (x + w - t, y, t, h),
        (_, Some(t)) => (x, y + h - t, w, t),
    }
}

#[test]
fn cards_at_every_scale() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(1500, "cards at scales");
    let mut bad: Vec<String> = vec![];
    for s in screens() {
        for edge in ["left", "right", "bottom"] {
            for text in [100, 250] {
                for hidden in [false, true] {
                    if hidden && ((text == 250) != (s.scale == 1.5) || ![1.0, 1.5].contains(&s.scale)) {
                        continue;
                    }
                    let this = format!("{}x{}@{} {edge} {text} {hidden}", s.px.0, s.px.1, s.scale);
                    if std::env::var("YGGDRASIL_TEST_ONLY").is_ok_and(|only| !only.split(',').any(|o| this.contains(o))) {
                        continue;
                    }
                    let args: Vec<&str> = s.args.iter().map(String::as_str).collect();
                    let mut t = Dock::start(&args, &panel, 12, &format!("dock_pos = {edge}\ntext_scale = {text}\n"));
                    let mut wins = vec![];
                    for app in [0, 11] {
                        wins.push(t.open(app));
                    }
                    for _ in 0..20 {
                        wins.push(t.open(5));
                    }
                    let k = s.scale;
                    let zoom = (text as f64 / 100.0).min(1.75);
                    let (lw, lh) = ((s.px.0 as f64 / k) as i32, (s.px.1 as f64 / k) as i32);
                    let away = (s.off as i32 + lw * 3 / 10, 5);
                    let corner = (s.off as i32 + if edge == "right" { 3 } else { lw - 4 }, if edge == "bottom" { 60 } else { lh - 4 });
                    t.ctl("pointer", away);
                    t.d.at_rest();
                    let lay = layer(&t.d.comp.layers(), "yggdrasil-dock").cloned().unwrap();
                    if lay.output != s.name {
                        bad.push(format!("the dock on {}", lay.output));
                        continue;
                    }
                    let before = t.d.comp.screenshot(s.name);
                    let bar = 28.0 * zoom;
                    let icon = |t: &Dock, app: usize| {
                        let pic = t.d.comp.screenshot(s.name);
                        let c = colour(app);
                        boxed(&pic, |x, y| {
                            let p = pic.at(x, y);
                            p.0.abs_diff(c.0) <= 2 && p.1.abs_diff(c.1) <= 2 && p.2.abs_diff(c.2) <= 2
                        })
                    };
                    let places: Vec<_> = [5, 11].iter().map(|a| (*a, icon(&t, *a).expect("its icon"))).collect();
                    if hidden {
                        t.conf("dock_autohide = yes");
                        t.d.comp.wait(LONG, "hidden", |c| layer(&c.layers(), "yggdrasil-dock").is_none());
                        let (w, h) = ((s.px.0 as f64 / k) as i32, (s.px.1 as f64 / k) as i32);
                        // the strip's far corner, away from the dock's shelf
                        let strip = match edge {
                            "left" => (0, h - 3),
                            "right" => (w - 1, h - 3),
                            _ => (3, h - 1),
                        };
                        t.ctl("pointer", (s.off as i32 + strip.0, strip.1));
                        t.d.comp.wait(LONG, "out again", |c| layer(&c.layers(), "yggdrasil-dock").is_some_and(|d| d.size.0 > 0));
                    }
                    for (app, at) in places {
                        for menu in [false, true] {
                            let what = format!(
                                "{}x{}@{k} {edge} text {text} hidden {hidden} app {app} {}",
                                s.px.0,
                                s.px.1,
                                if menu { "menu" } else { "list" }
                            );
                            let mid = (at.0 as f64 + at.2 as f64 / 2.0, at.1 as f64 + at.3 as f64 / 2.0);
                            t.ctl("pointer", ((s.off + mid.0 / k) as i32, (mid.1 / k) as i32));
                            if menu {
                                t.d.comp.must("click right");
                            }
                            // (a dock that has just come out: see the report, older than this item)
                            if hidden && !menu {
                                t.sleep(300);
                                t.ctl("pointer", ((s.off + mid.0 / k) as i32 + 1, (mid.1 / k) as i32));
                            }
                            t.wait_popup(&what, true);
                            t.sleep(900);
                            let pic = t.d.comp.screenshot(s.name);
                            // the dock's own room, and the lit icon in it, left out. A dock that comes and goes reserves none: its
                            // card stands beside the shelf that is drawn, thinner than the surface when the icons got smaller
                            let icon = (at.2 as f64 / k).round() as i32;
                            let (x, y, w, h) = shelf(edge, (lay.at.0, lay.at.1, lay.size.0, lay.size.1), hidden.then_some(icon + 24));
                            let (l0, l1) = ((x as f64 * k) as i32 - 2, (y as f64 * k) as i32 - 2);
                            let (l2, l3) = (l0 + (w as f64 * k) as i32 + 4, l1 + (h as f64 * k) as i32 + 4);
                            let Some(card) = boxed(&pic, |x, y| {
                                let (xi, yi) = (x as i32, y as i32);
                                let on_dock = xi >= l0 && xi < l2 && yi >= l1 && yi < l3;
                                !on_dock && y as f64 > bar * k + 1.0 && pic.at(x, y) != before.at(x, y)
                            }) else {
                                bad.push(format!("{what}: no card seen"));
                                continue;
                            };
                            if app >= 5 {
                                keep_shot(&pic, &format!("card-{}-{}-{edge}-{text}-{hidden}-{menu}-{app}", s.px.0, k));
                            }
                            let v = edge != "bottom";
                            let (from, long, size, middle) = if v {
                                (card.1 as f64, card.3 as f64, s.px.1 as f64, mid.1)
                            } else {
                                (card.0 as f64, card.2 as f64, s.px.0 as f64, mid.0)
                            };
                            let start = if v { bar * k } else { 0.0 };
                            let m = 10.0 * zoom * k;
                            let want = (middle - long / 2.0).min(size - m - long).max(start + m);
                            let gap = match edge {
                                "left" => card.0 - (l2 - 2),
                                "right" => (l0 + 2) - (card.0 + card.2),
                                _ => (l1 + 2) - (card.1 + card.3),
                            } as f64;
                            let ok = (from - want).abs() <= 2.5 && (gap - 4.0 * zoom * k).abs() <= 2.5;
                            let far = match edge {
                                "left" => (s.px.0 - card.0 - card.2) as f64,
                                "right" => card.0 as f64,
                                _ => card.1 as f64 - bar * k,
                            };
                            eprintln!(
                                "CARD {what}: {card:?} from {from} want {want:.0} gap {gap} want {:.0} far {far:.0}{}",
                                4.0 * zoom * k,
                                if ok { "" } else { " BAD" }
                            );
                            if !ok {
                                bad.push(what.clone());
                            }
                            // slowly over the ground between, then onto the card
                            if !menu {
                                let edge_of_card = match edge {
                                    "left" => (card.0 as f64 + 6.0, mid.1),
                                    "right" => ((card.0 + card.2) as f64 - 6.0, mid.1),
                                    _ => (mid.0, (card.1 + card.3) as f64 - 6.0),
                                };
                                for i in 1..=3 {
                                    let f = i as f64 / 3.0;
                                    let p = (mid.0 + (edge_of_card.0 - mid.0) * f, mid.1 + (edge_of_card.1 - mid.1) * f);
                                    t.ctl("pointer", ((s.off + p.0 / k) as i32, (p.1 / k) as i32));
                                    std::thread::sleep(Duration::from_millis(450));
                                    if !t.popup() {
                                        bad.push(format!("{what}: went at step {i}"));
                                        break;
                                    }
                                }
                            }
                            t.ctl("pointer", if menu { corner } else { away });
                            if menu {
                                t.d.comp.must("click");
                                t.ctl("pointer", away);
                            }
                            let end = Instant::now() + Duration::from_secs(4);
                            while t.popup() && Instant::now() < end {
                                std::thread::sleep(Duration::from_millis(50));
                            }
                            if t.popup() {
                                bad.push(format!("{what}: it does not go"));
                                t.conf("dock_gap = 7");
                                t.conf("dock_pos = bottom");
                                break;
                            }
                            if hidden {
                                let (w, h) = ((s.px.0 as f64 / k) as i32, (s.px.1 as f64 / k) as i32);
                                let strip = match edge {
                                    "left" => (0, h / 2),
                                    "right" => (w - 1, h / 2),
                                    _ => (w / 2, h - 1),
                                };
                                t.ctl("pointer", (s.off as i32 + strip.0, strip.1));
                                t.d.comp.wait(LONG, "out again", |c| layer(&c.layers(), "yggdrasil-dock").is_some_and(|d| d.size.0 > 0));
                            }
                        }
                    }
                    if !t.d.p.running() {
                        bad.push("ended".into());
                    }
                }
            }
        }
    }
    assert!(bad.is_empty(), "{bad:#?}");
}

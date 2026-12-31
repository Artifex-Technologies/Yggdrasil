//! The gallery (YGG-366): it draws the lines in sight and no others, and its photos are small ones.

use super::undo_tests::{apart, Window};
use super::*;

#[test]
fn the_lines_of_a_group_begin_under_its_heading() {
    let lines = |items, heads: &[usize]| gallery_lines(items, heads, 3).iter().map(|l| (l.start, l.end)).collect::<Vec<_>>();
    assert_eq!(lines(0, &[]), []);
    assert_eq!(lines(7, &[]), [(0, 3), (3, 6), (6, 7)]);
    assert_eq!(lines(7, &[0, 4]), [(0, 0), (0, 3), (3, 4), (4, 4), (4, 7)]);
}

#[test]
fn a_photo_keeps_its_shape() {
    let place = Rect::from_min_size(pos2(10.0, 10.0), vec2(100.0, 100.0));
    assert_eq!(photo_place(place, vec2(200.0, 50.0)), Rect::from_min_size(pos2(10.0, 47.5), vec2(100.0, 25.0)));
    assert_eq!(photo_place(place, vec2(20.0, 40.0)), Rect::from_min_size(pos2(50.0, 40.0), vec2(20.0, 40.0)), "a small one stays small");
}

#[test]
fn only_what_is_in_sight_is_drawn_and_made_small() {
    apart("gallery_tests::only_what_is_in_sight_is_drawn_and_made_small", |d| {
        let folder = d.join("home/Other");
        image::RgbImage::from_pixel(600, 200, image::Rgb([200, 30, 30])).save(folder.join("000.png")).unwrap();
        for n in 1..600 {
            std::fs::copy(folder.join("000.png"), folder.join(format!("{n:03}.png"))).unwrap();
        }
        std::fs::write(folder.join("001.png"), "no picture").unwrap();
        let mut w = Window::new(d);
        w.act(vec![Action::SetView(0, ViewMode::Gallery), Action::Go(0, folder.clone())]);
        let size = GALLERY_SIZES[w.app.st.gallery_size] as usize;
        let small = |w: &Window, name: &str| {
            let all = thumbs::with(&w.ctx, |t| t.pictures());
            all.iter().find(|(p, _)| p.ends_with(name)).map(|(_, size)| *size)
        };
        w.until("the first ones are made", |w| small(w, "000.png").is_some() && small(w, "001.png").is_some());
        assert_eq!(small(&w, "000.png"), Some(Some([size, size / 3])));
        assert_eq!(small(&w, "001.png"), Some(None), "it cannot be read, and is not tried again");
        assert!(w.says("000.png") && !w.says("599.png"));

        w.press(egui::Key::End, Default::default());
        w.until("the last one is in sight, and made", |w| w.says("599.png") && small(w, "599.png").is_some());
        assert!(!w.says("000.png"));
        let at = w.at("599.png");
        assert!((0.0..w.tall).contains(&at.y), "{at}");
        assert_eq!(small(&w, "300.png"), None, "what was only scrolled over is not made");

        w.press(egui::Key::Home, Default::default());
        w.until("back at the first", |w| w.says("000.png") && !w.says("599.png"));
    });
}

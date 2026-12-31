//! Makes a symbolic icon of a line drawing, such as Lucide's: every line becomes the filled shape it covers. GTK fills each path of a
//! symbolic icon with the text's colour, so a drawing of lines was a blob there; filled shapes look the same everywhere.
//!
//!     cargo run --example outline -- DRAWING.svg share/symbolic/NAME-symbolic.svg
//!
//! It stops when the shapes do not look as the lines did.

use resvg::tiny_skia::{Path, PathSegment, Pixmap, Stroke, Transform};
use resvg::usvg::{Group, Node, Options, Paint, Tree};
use std::fmt::Write;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [from, to] = &args[..] else { panic!("outline DRAWING.svg ICON.svg") };
    let drawing = std::fs::read_to_string(from).unwrap();
    let tree = Tree::from_str(&drawing, &Options::default()).unwrap();
    let size = tree.size();
    let mut shapes = vec![];
    collect(tree.root(), &mut shapes);
    let mut icon = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{0}\" height=\"{1}\" viewBox=\"0 0 {0} {1}\">",
        size.width(),
        size.height()
    );
    for (shape, even_odd) in &shapes {
        let rule = if *even_odd { " fill-rule=\"evenodd\"" } else { "" };
        write!(icon, "<path fill=\"currentColor\"{rule} d=\"{}\"/>", data(shape)).unwrap();
    }
    icon.push_str("</svg>\n");
    let (was, is) = (picture(&tree), picture(&Tree::from_str(&icon, &Options::default()).unwrap()));
    let worst = was.iter().zip(&is).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
    assert!(was.iter().any(|a| *a > 0) && worst <= 16, "{from}: the shapes look different ({worst})");
    std::fs::write(to, icon).unwrap();
}

/// The shapes a drawing covers, and whether they are filled by the even-odd rule.
fn collect(group: &Group, shapes: &mut Vec<(Path, bool)>) {
    for node in group.children() {
        match node {
            Node::Group(g) => {
                assert!(
                    g.opacity().get() == 1.0 && g.clip_path().is_none() && g.mask().is_none() && g.filters().is_empty(),
                    "only plain paths"
                );
                collect(g, shapes);
            }
            Node::Path(p) => {
                let mut add = |path: Path, even_odd| shapes.push((path.transform(p.abs_transform()).unwrap(), even_odd));
                if let Some(fill) = p.fill() {
                    assert!(matches!(fill.paint(), Paint::Color(_)) && fill.opacity().get() == 1.0, "one colour, not see-through");
                    add(p.data().clone(), fill.rule() == resvg::usvg::FillRule::EvenOdd);
                }
                if let Some(stroke) = p.stroke() {
                    assert!(stroke.dasharray().is_none() && stroke.opacity().get() == 1.0, "whole lines, not see-through");
                    let with = Stroke {
                        width: stroke.width().get(),
                        miter_limit: stroke.miterlimit().get(),
                        line_cap: match stroke.linecap() {
                            resvg::usvg::LineCap::Butt => resvg::tiny_skia::LineCap::Butt,
                            resvg::usvg::LineCap::Round => resvg::tiny_skia::LineCap::Round,
                            resvg::usvg::LineCap::Square => resvg::tiny_skia::LineCap::Square,
                        },
                        line_join: match stroke.linejoin() {
                            resvg::usvg::LineJoin::Round => resvg::tiny_skia::LineJoin::Round,
                            resvg::usvg::LineJoin::Bevel => resvg::tiny_skia::LineJoin::Bevel,
                            _ => resvg::tiny_skia::LineJoin::Miter,
                        },
                        dash: None,
                    };
                    add(p.data().stroke(&with, 64.0).expect("a line"), false);
                }
            }
            _ => panic!("only plain paths"),
        }
    }
}

/// A path's `d`, to a hundredth of a unit.
fn data(path: &Path) -> String {
    let mut d = String::new();
    let mut put = |what: char, points: &[resvg::tiny_skia::Point]| {
        d.push(what);
        for (i, v) in points.iter().flat_map(|p| [p.x, p.y]).enumerate() {
            let v = (v * 100.0).round() / 100.0;
            if i > 0 {
                d.push(' ');
            }
            // (no "-0")
            write!(d, "{}", v + 0.0).unwrap();
        }
    };
    for s in path.segments() {
        match s {
            PathSegment::MoveTo(p) => put('M', &[p]),
            PathSegment::LineTo(p) => put('L', &[p]),
            PathSegment::QuadTo(a, p) => put('Q', &[a, p]),
            PathSegment::CubicTo(a, b, p) => put('C', &[a, b, p]),
            PathSegment::Close => put('Z', &[]),
        }
    }
    d
}

/// How much of each pixel the drawing covers, 96 pixels wide. Drawn eight times as large: the edge of one pixel says little.
fn picture(tree: &Tree) -> Vec<u8> {
    const FINER: usize = 8;
    let side = 96 * FINER;
    let scale = side as f32 / tree.size().width();
    let mut pix = Pixmap::new(side as u32, side as u32).unwrap();
    resvg::render(tree, Transform::from_scale(scale, scale), &mut pix.as_mut());
    let covered = |x: usize, y: usize| {
        let of = (0..FINER * FINER).map(|i| pix.pixels()[(y * FINER + i / FINER) * side + x * FINER + i % FINER].alpha() as usize);
        (of.sum::<usize>() / (FINER * FINER)) as u8
    };
    (0..96 * 96).map(|i| covered(i % 96, i / 96)).collect()
}

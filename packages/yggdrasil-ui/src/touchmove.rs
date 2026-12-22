//! Moving and resizing a window with a finger. The title bar and the edges ask the compositor to move or resize the window with
//! the pointer (xdg_toplevel move/resize, through winit's drag_window), which needs a pointer button's serial: a finger has
//! none, so on a touchscreen nothing happened (an X1 Yoga in tablet mode, 2026-11-13).
//!
//! A move is asked of the compositor another way (yggdrasil-wm, `finger-move`), which then has the window follow the finger as
//! it follows a program's own request: a maximized window goes back to its earlier size under the finger (YGG-500). A resize is
//! done here: about 60 times a second the window is given the size the finger has taken its edge to.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

/// The edges a finger resizes the window by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Edges {
    pub left: bool,
    pub right: bool,
    pub top: bool,
    pub bottom: bool,
}

/// The smallest a window is made by a finger (logical pixels).
pub const MIN: (i32, i32) = (240, 160);

/// The window's rectangle (x, y, width, height) after the finger moved `edges` by `d` from where it started.
pub fn target(start: (i32, i32, i32, i32), edges: Edges, d: (i32, i32)) -> (i32, i32, i32, i32) {
    let (x, y, w, h) = start;
    let (mut nx, mut nw) = (x, w);
    if edges.right {
        nw = (w + d.0).max(MIN.0);
    } else if edges.left {
        nw = (w - d.0).max(MIN.0);
        nx = x + w - nw;
    }
    let (mut ny, mut nh) = (y, h);
    if edges.bottom {
        nh = (h + d.1).max(MIN.1);
    } else if edges.top {
        nh = (h - d.1).max(MIN.1);
        ny = y + h - nh;
    }
    (nx, ny, nw, nh)
}

/// A finger drags the window by its title area: the window follows it until it lifts. Asked from a thread of its own, so the
/// window goes on drawing while the compositor answers. Not while it resizes the window: a finger on the top edge is on the title
/// area too, as egui takes a finger for whatever is near it.
pub fn move_window() {
    if active() {
        return;
    }
    std::thread::spawn(|| {
        if let Some(desk) = yggdrasil_wm::Desk::detect() {
            // the window in front: a touch focuses the window it lands on
            desk.move_with_finger("active");
        }
    });
}

struct Grab {
    /// Which resize this is: the thread of one that ended must not go on with the next one's finger.
    number: u64,
    edges: Edges,
    /// Where the finger is (logical pixels, from the window's corner as it was when the finger touched: the compositor counts a
    /// finger's place from there until it lifts, wherever the window goes): when it touched, and now.
    start: (f64, f64),
    now: (f64, f64),
}

fn slot() -> &'static Arc<Mutex<Option<Grab>>> {
    static S: OnceLock<Arc<Mutex<Option<Grab>>>> = OnceLock::new();
    S.get_or_init(|| Arc::new(Mutex::new(None)))
}

pub fn active() -> bool {
    slot().lock().map(|g| g.is_some()).unwrap_or(false)
}

/// A finger started dragging `edges` at `local` (logical pixels in the window): resize until `end`.
pub fn begin(edges: Edges, local: (f64, f64)) {
    static LAST: AtomicU64 = AtomicU64::new(0);
    let number = LAST.fetch_add(1, Ordering::Relaxed);
    let s = slot().clone();
    {
        let Ok(mut g) = s.lock() else { return };
        if g.is_some() {
            return;
        }
        *g = Some(Grab { number, edges, start: local, now: local });
    }
    std::thread::spawn(move || follow(s, number));
}

pub fn update(local: (f64, f64)) {
    if let Ok(mut g) = slot().lock() {
        if let Some(g) = g.as_mut() {
            g.now = local;
        }
    }
}

pub fn end() {
    if let Ok(mut g) = slot().lock() {
        *g = None;
    }
}

/// The window under the finger: the one in front (a touch focuses the window it lands on).
fn own_window(desk: &yggdrasil_wm::Desk) -> Option<(String, (i32, i32, i32, i32))> {
    let w = desk.active_window()?;
    if w.fullscreen {
        return None;
    }
    let (at, size) = (w.at?, w.size?);
    Some((w.id, (at.0 as i32, at.1 as i32, size.0 as i32, size.1 as i32)))
}

fn follow(s: Arc<Mutex<Option<Grab>>>, number: u64) {
    let Some(desk) = yggdrasil_wm::Desk::detect() else {
        end();
        return;
    };
    let Some((id, start_rect)) = own_window(&desk) else {
        end();
        return;
    };
    let mut last = start_rect;
    loop {
        std::thread::sleep(Duration::from_millis(16));
        let grab = s
            .lock()
            .ok()
            .and_then(|g| g.as_ref().filter(|g| g.number == number).map(|g| (g.edges, (g.now.0 - g.start.0, g.now.1 - g.start.1))));
        let Some((edges, d)) = grab else { return };
        let t = target(start_rect, edges, (d.0.round() as i32, d.1.round() as i32));
        if t != last {
            desk.place(&id, t);
            last = t;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_finger_resizes_from_the_edge_it_holds() {
        let r = (100, 100, 800, 600);
        let se = Edges { left: false, right: true, top: false, bottom: true };
        assert_eq!(target(r, se, (100, 50)), (100, 100, 900, 650));
        let nw = Edges { left: true, right: false, top: true, bottom: false };
        assert_eq!(target(r, nw, (100, 50)), (200, 150, 700, 550), "the far corner stays put");
        // never smaller than MIN, and the far edge still stays put
        assert_eq!(target(r, nw, (700, 500)), (660, 540, 240, 160));
        let e = Edges { left: false, right: true, top: false, bottom: false };
        assert_eq!(target(r, e, (-900, 30)), (100, 100, 240, 600));
    }
}

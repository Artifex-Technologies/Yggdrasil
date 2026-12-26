//! A window's size at every text size. The text size is a zoom of the whole window (`theme`), so a window of a fixed size has
//! room for half as much at 200 %. An app names its sizes at 100 %: `open` makes the window that much larger, and `keep`,
//! called every frame, holds its smallest size to the text size too, as far as the screen has room.

use eframe::egui::{self, vec2, Vec2, ViewportBuilder, ViewportCommand, ViewportId};
use yggdrasil_wm::Rect;

/// An app's window at a text size of 100 %, in points.
#[derive(Clone, Copy, Debug)]
pub struct Sizes {
    pub usual: [f32; 2],
    pub least: [f32; 2],
}

impl Sizes {
    /// The window as it opens. An app learns how large the screen is only once its window is there: until then eframe takes
    /// the size down to the screen's and the compositor to the room its panels leave, and `keep` sets the smallest size.
    pub fn open(&self, window: ViewportBuilder) -> ViewportBuilder {
        self.at(window, crate::theme::text_zoom(&yggdrasil_conf::PanelConf::load()))
    }

    fn at(&self, window: ViewportBuilder, zoom: f32) -> ViewportBuilder {
        window.with_inner_size(self.usual.map(|v| v * zoom)).with_min_inner_size(self.least)
    }

    /// Call every frame, for an app's only window. Something is done only when the text size or the screen is another one, or the
    /// window has become smaller than its smallest size (back from maximized, say): the smallest size follows, and a window that
    /// is smaller than it is made larger (any other keeps its size).
    pub fn keep(&self, ctx: &egui::Context) {
        let Some(Due { zoom, screen, size, fixed }) = due(ctx) else { return };
        let (sizes, ctx) = (*self, ctx.clone());
        std::thread::spawn(move || {
            let desk = yggdrasil_wm::Desk::detect();
            let mine = desk.as_ref().and_then(|d| Some((d, mine(d)?)));
            let room = mine.as_ref().map_or_else(|| room_on(screen), |(_, m)| room(m.free));
            let least = sizes.least_in(room, zoom);
            ctx.data_mut(|d| d.get_temp_mut_or_default::<State>(egui::Id::unique(ID)).least = least);
            ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::MinInnerSize(least / zoom));
            if !smaller(size, least) {
                return;
            }
            match mine {
                Some((desk, m)) if !m.laid_out => {
                    let was = (m.at.0, m.at.1, size.x as i32, size.y as i32);
                    desk.place(&m.id, grown(was, (least.x.ceil() as i32, least.y.ceil() as i32), m.free));
                }
                None if !fixed => ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::InnerSize(size.max(least) / zoom)),
                _ => {}
            }
        });
    }

    /// The smallest size at the text size `zoom`, for a window that has `room` (both sizes in the desktop's logical pixels, which
    /// do not depend on the text size).
    pub fn least_in(&self, room: Vec2, zoom: f32) -> Vec2 {
        (Vec2::from(self.least) * zoom).min(room)
    }
}

/// What the compositor keeps free around a window that opens as large as it may (its `gaps_out`).
const GAP: f32 = 8.0;

/// The room a window has where the panels leave `free`: as much as one gets that opens there.
pub fn room(free: Rect) -> Vec2 {
    vec2(free.2 as f32, free.3 as f32) - Vec2::splat(2.0 * GAP)
}

/// The room on a screen where nothing says what the panels leave.
pub fn room_on(screen: Vec2) -> Vec2 {
    screen - vec2(2.0 * GAP, crate::chrome::PANELS)
}

fn smaller(size: Vec2, least: Vec2) -> bool {
    size.x + 1.0 < least.x || size.y + 1.0 < least.y
}

const ID: &str = "window-sizes";

/// Kept in the context from frame to frame (sizes in logical pixels).
#[derive(Clone, Copy, Default)]
struct State {
    least: Vec2,
    /// The last frame's text size and screen, and the window's size while it is under `least`; and those `due` last answered for.
    seen: (f32, Vec2, Vec2),
    done: (f32, Vec2, Vec2),
}

#[derive(Debug, PartialEq)]
struct Due {
    zoom: f32,
    screen: Vec2,
    size: Vec2,
    /// maximized or full screen
    fixed: bool,
}

/// The window as it is, when its sizes are to be looked at again.
fn due(ctx: &egui::Context) -> Option<Due> {
    let zoom = ctx.zoom_factor();
    let now = ctx.input(|i| {
        let v = i.viewport();
        let fixed = v.maximized == Some(true) || v.fullscreen == Some(true);
        Some(Due { zoom, screen: v.monitor_size? * zoom, size: i.content_rect().size() * zoom, fixed })
    })?;
    let id = egui::Id::unique(ID);
    let mut state: State = ctx.data(|d| d.get_temp(id)).unwrap_or_default();
    let on = (zoom, now.screen, if smaller(now.size, state.least) { now.size } else { Vec2::ZERO });
    if on == state.done {
        return None;
    }
    // the first frame with a new text size has the sizes in the points of the old one, and a window being resized has another
    // size in each: seen twice, it is so
    let sure = on == state.seen;
    state.seen = on;
    if sure {
        state.done = on;
    } else {
        ctx.request_repaint();
    }
    ctx.data_mut(|d| d.insert_temp(id, state));
    sure.then_some(now)
}

/// This program's window on Yggdrasil's desktop, where it can be made larger: a window that grows by itself is not moved by the
/// compositor.
struct Mine {
    id: String,
    at: (i32, i32),
    /// what the panels leave of its screen
    free: Rect,
    /// its place is the compositor's: snapped to a half of the screen, a tile, maximized or full screen
    laid_out: bool,
}

/// None when the desktop does not have it.
fn mine(desk: &yggdrasil_wm::Desk) -> Option<Mine> {
    let me = std::process::id();
    let w = desk.windows().into_iter().find(|w| w.pid == Some(me))?;
    let screen = desk.screens().into_iter().find(|s| Some(&s.name) == w.monitor.as_ref())?;
    let at = w.at?;
    let laid_out = w.laid_out || w.fullscreen || w.floating == Some(false);
    Some(Mine { id: w.id, at: (at.0 as i32, at.1 as i32), free: screen.monitor().free_area(), laid_out })
}

/// A window's rectangle once it is `size` (no smaller than it was), inside `free`.
fn grown((x, y, w, h): Rect, size: (i32, i32), free: Rect) -> Rect {
    let (w, h) = (w.max(size.0).min(free.2), h.max(size.1).min(free.3));
    (x.min(free.0 + free.2 - w).max(free.0), y.min(free.1 + free.3 - h).max(free.1), w, h)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZES: Sizes = Sizes { usual: [1060.0, 720.0], least: [560.0, 400.0] };

    /// Some frames of a window of `size` on `screen` (logical pixels) at the text size `zoom`: whether its sizes are looked at,
    /// which happens once and with these.
    fn asks(ctx: &egui::Context, zoom: f32, size: Vec2, screen: Vec2, fixed: bool) -> bool {
        let pass = |was: f32| {
            let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, size / was);
            let mut input = egui::RawInput { screen_rect: Some(rect), ..Default::default() };
            let v = input.viewports.get_mut(&ViewportId::ROOT).unwrap();
            v.native_pixels_per_point = Some(1.0);
            v.monitor_size = Some(screen / was);
            v.maximized = Some(fixed);
            let mut now = None;
            ctx.run_ui(input, |ui| now = due(ui.ctx())).drop_without_applying_deltas();
            now
        };
        // the frame that brings a new text size comes with the window and the screen in the old one's points
        let was = ctx.zoom_factor();
        ctx.set_zoom_factor(zoom);
        if was != zoom {
            assert_eq!(pass(was), None);
        }
        let due: Vec<_> = (0..4).filter_map(|_| pass(zoom)).collect();
        assert!(due.is_empty() || due == [Due { zoom, screen, size, fixed }], "{due:?}");
        ctx.data_mut(|d| {
            let least = SIZES.least_in(room((0, 32, screen.x as i32, screen.y as i32 - 125)), zoom);
            d.get_temp_mut_or_default::<State>(egui::Id::unique(ID)).least = least;
        });
        !due.is_empty()
    }

    #[test]
    fn the_sizes_are_looked_at_when_the_text_or_the_screen_changed() {
        let ctx = egui::Context::default();
        ctx.run_ui(Default::default(), |ui| assert_eq!(due(ui.ctx()), None, "no screen yet")).drop_without_applying_deltas();
        let (usual, screen) = (vec2(1060.0, 720.0), vec2(1920.0, 1080.0));
        assert!(asks(&ctx, 1.0, usual, screen, false));
        assert!(!asks(&ctx, 1.0, usual, screen, false), "nothing changed");
        assert!(!asks(&ctx, 1.0, vec2(700.0, 500.0), screen, false), "made smaller by hand");
        assert!(asks(&ctx, 1.5, usual, screen, false), "another text size");
        assert!(asks(&ctx, 1.5, usual, vec2(1366.0, 768.0), false), "another screen");
    }

    #[test]
    fn a_window_back_from_maximized_gets_the_size_its_text_needs() {
        let ctx = egui::Context::default();
        let screen = vec2(1920.0, 1080.0);
        asks(&ctx, 1.0, vec2(1060.0, 720.0), screen, false);
        asks(&ctx, 2.0, vec2(1904.0, 939.0), screen, true);
        assert!(asks(&ctx, 2.0, vec2(1060.0, 720.0), screen, false));
        // one that stays smaller (a tile) is not asked about over and over
        assert!(!asks(&ctx, 2.0, vec2(1060.0, 720.0), screen, false));
    }

    #[test]
    fn the_smallest_size_follows_the_text_size_as_far_as_the_screen_goes() {
        // between a bar and a dock
        let on = |w, h| room((0, 32, w, h - 125));
        assert_eq!(SIZES.least_in(on(1920, 1080), 1.0), vec2(560.0, 400.0));
        assert_eq!(SIZES.least_in(on(1920, 1080), 2.0), vec2(1120.0, 800.0));
        assert_eq!(SIZES.least_in(on(1920, 1080), 2.5), vec2(1400.0, 939.0));
        // no more than a window gets that opens there
        assert_eq!(SIZES.least_in(on(1366, 768), 2.5), vec2(1350.0, 627.0));
        assert_eq!(SIZES.least_in(on(1024, 600), 2.5), vec2(1008.0, 459.0));
    }

    #[test]
    fn a_window_grows_where_it_is_and_stays_between_the_panels() {
        let free = (0, 32, 1920, 968);
        assert_eq!(grown((100, 100, 1060, 720), (1120, 800), free), (100, 100, 1120, 800));
        // at the lower right corner
        assert_eq!(grown((1300, 500, 560, 400), (1120, 800), free), (800, 200, 1120, 800));
        // no smaller than it was, no larger than the room
        assert_eq!(grown((0, 32, 1900, 400), (1400, 1200), free), (0, 32, 1900, 968));
        // a screen of its own beside another
        assert_eq!(grown((2500, 0, 560, 400), (1120, 800), (1920, 0, 1366, 708)), (2166, 0, 1120, 708));
    }

    #[test]
    fn a_window_opens_as_much_larger_as_its_text() {
        let open = |text_scale| {
            let conf = yggdrasil_conf::PanelConf { text_scale, ..Default::default() };
            let window = SIZES.at(ViewportBuilder::default(), crate::theme::text_zoom(&conf));
            (window.inner_size.unwrap(), window.min_inner_size.unwrap())
        };
        assert_eq!(open(100), (vec2(1060.0, 720.0), vec2(560.0, 400.0)));
        assert_eq!(open(200), (vec2(2120.0, 1440.0), vec2(560.0, 400.0)));
        assert_eq!(open(900).0, vec2(2650.0, 1800.0), "250 % at most, whatever panel.conf says");
    }
}

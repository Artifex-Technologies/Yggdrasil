//! Windows of Limbo's guests (YGG-746): each has a frame in its guest's colour and a tag with its name, so that nobody takes one
//! for a window of this computer. What a guest is called and which colour it has says the socket its programs come in through
//! (wp_security_context_v1), which Limbo makes and names; nothing a program sends can change it, or take the frame away.
//!
//! In the lists of windows they have an app id of the guest's (`Guest::app_id`), so the dock and the switcher show the guest too.
//!
//! The frame is there in full screen and maximized too, inside the window's edges, and round every menu. A guest's picture never
//! reaches past its frame: a menu is cut to the size it gave, a drag's picture to `ICON_MAX`, and a pointer's picture that is larger
//! than `POINTER_MAX` or lies away from the pointer is not taken (`pointer_as_shown`).
//!
//! The tag stands on the middle of the window's top edge, outside it, where nothing of the window is hidden (YGG-750). Where there
//! is no room above, or it would lie on another tile, it stands inside on the bottom edge, at the right: at the top it would hide
//! the title. In full screen it hangs from the top edge and goes a few seconds after the window came to the front (`TAG_FULL`).
//! It goes while the pointer is on it, so that what lies under it can be seen and pressed (it never takes a press).

use std::cell::{Cell, RefCell};
use std::time::Duration;

use smithay::backend::renderer::element::memory::MemoryRenderBuffer;
use smithay::backend::renderer::element::Id;
use smithay::desktop::Window;
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::reexports::wayland_server::{Client, Resource};
use smithay::utils::{Logical, Physical, Point, Rectangle, Size};
use smithay::wayland::compositor::with_states;
use tiny_skia::Pixmap;
use yggdrasil_conf::guest;

use crate::draw::{draw_text, fill_rounded, text_width, Fonts};
use crate::look::{Look, Strip};
use crate::state::ClientState;

/// The engine Limbo tells the compositor its sockets are made by.
pub const LIMBO: &str = "io.github.artifex_technologies.limbo";
/// How an app id of Limbo's begins when a guest is behind the socket: `guest/NAME/COLOUR`, for a throwaway one
/// `guest/NAME/COLOUR/throwaway`.
const GUEST: &str = guest::BEGINS;
const THROWAWAY: &str = "/throwaway";

/// How wide the frame is, and how high the tag, in logical pixels.
pub const FRAME: i32 = 3;
pub const TAG_H: i32 = 20;
const TAG_TEXT: f32 = 14.0;
const TAG_PAD: f32 = 9.0;
/// The widest tag; a longer name is cut.
const TAG_MAX: f32 = 220.0;
/// How long the tag shows in full screen once the window is in front.
pub const TAG_FULL: Duration = Duration::from_secs(5);
/// How far from the window's right edge the tag stands on the bottom one.
const TAG_ASIDE: i32 = 16;
/// The largest picture a guest may show at the pointer, and beside it in a drag.
pub const POINTER_MAX: i32 = 128;
pub const ICON_MAX: i32 = 256;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Guest {
    pub name: String,
    pub colour: [u8; 3],
}

impl Guest {
    /// The guest that a security context's engine and app id name; None: not a guest of Limbo's. One that is not written as it
    /// should be is still a guest, without a name.
    pub fn named(engine: Option<&str>, app_id: Option<&str>) -> Option<Guest> {
        let rest = app_id.filter(|_| engine == Some(LIMBO))?.strip_prefix(GUEST)?;
        let rest = rest.strip_suffix(THROWAWAY).unwrap_or(rest);
        let (name, colour) = rest.split_once('/').unwrap_or((rest, ""));
        let good = (1..=64).contains(&name.len()) && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b));
        let name = if good { name.to_string() } else { "a Limbo guest".into() };
        Some(Guest { name, colour: guest::colour(colour) })
    }

    /// The guest whose program made `surface`.
    pub fn of(surface: &WlSurface) -> Option<Guest> {
        let client = surface.client()?;
        let context = client.get_data::<ClientState>()?.security_context.as_ref()?;
        Guest::named(context.sandbox_engine.as_deref(), context.app_id.as_deref())
    }

    pub fn of_window(w: &Window) -> Option<Guest> {
        Guest::of(w.toplevel()?.wl_surface())
    }

    /// The app id its windows have in those lists, whatever their programs call themselves: a guest is one group in the dock and
    /// the switcher, and none of its windows is found under an app of this computer (YGG-747).
    pub fn app_id(&self) -> String {
        guest::app_id(&self.name, self.colour)
    }

    /// A window's title as the lists of windows have it: the guest's name first, where a long title does not cut it off.
    pub fn titled(&self, title: &str) -> String {
        if title.is_empty() {
            self.name.clone()
        } else {
            format!("{}: {title}", self.name)
        }
    }

    /// The look of its windows: the session's with a wider border in the guest's colour, with the keyboard and without.
    pub fn look(&self, look: &Look) -> Look {
        let [r, g, b] = self.colour;
        Look { border: FRAME, active: [r, g, b, 255], inactive: [r, g, b, 255], ..look.clone() }
    }
}

/// The app id of a program that is no guest's: not one that would put its windows with a guest's.
pub fn own_app_id(app_id: String) -> String {
    if app_id.starts_with(GUEST) {
        app_id.replace('/', "-")
    } else {
        app_id
    }
}

/// Whether a client is a program of a throwaway guest: it has no clipboard and no drags (closed.rs).
pub fn closed(client: &Client) -> bool {
    let context = client.get_data::<ClientState>().and_then(|c| c.security_context.as_ref());
    context.is_some_and(|c| thrown_away(c.sandbox_engine.as_deref(), c.app_id.as_deref()))
}

fn thrown_away(engine: Option<&str>, app_id: Option<&str>) -> bool {
    engine == Some(LIMBO) && app_id.is_some_and(|a| a.starts_with(GUEST) && a.ends_with(THROWAWAY))
}

/// What is kept with a guest's surface: the ids of its frame's four sides, and since when it is in front in full screen.
#[derive(Default)]
pub struct Kept {
    ids: RefCell<Option<[Id; 4]>>,
    full_since: Cell<Option<Duration>>,
}

fn with_kept<T>(surface: &WlSurface, f: impl FnOnce(&Kept) -> T) -> T {
    with_states(surface, |st| {
        st.data_map.insert_if_missing(Kept::default);
        f(st.data_map.get::<Kept>().expect("kept with the surface just now"))
    })
}

/// Since when a full screen window is in front, asked with every frame that is drawn (`front`: whether it is now).
pub fn full_since(surface: &WlSurface, front: bool, now: Duration) -> Option<Duration> {
    with_kept(surface, |k| {
        k.full_since.set(front.then(|| k.full_since.get().unwrap_or(now)));
        k.full_since.get()
    })
}

/// What `full_since` found with the last frame.
pub fn shown_since(surface: &WlSurface) -> Option<Duration> {
    with_kept(surface, |k| k.full_since.get())
}

/// A square frame of `px` pixels in `colour` round `rect`, or inside its edges.
pub fn frame(surface: &WlSurface, rect: Rectangle<i32, Physical>, px: i32, colour: [u8; 3], inside: bool) -> Vec<Strip> {
    let ids = with_kept(surface, |k| k.ids.borrow_mut().get_or_insert_with(|| std::array::from_fn(|_| Id::new())).clone());
    let [r, g, b] = colour;
    sides(rect, px, inside).into_iter().zip(ids).map(|(geo, id)| Strip::new(id, geo, [r, g, b, 255])).collect()
}

/// The frame's top, bottom, left and right.
fn sides(rect: Rectangle<i32, Physical>, px: i32, inside: bool) -> [Rectangle<i32, Physical>; 4] {
    let out = if inside { 0 } else { px };
    let (x, y) = (rect.loc.x - out, rect.loc.y - out);
    let (w, h) = (rect.size.w + 2 * out, rect.size.h + 2 * out);
    let px = px.min(w).min(h).max(0);
    let r = |x: i32, y: i32, w: i32, h: i32| Rectangle::new((x, y).into(), (w, h.max(0)).into());
    [r(x, y, w, px), r(x, y + h - px, w, px), r(x, y + px, px, h - 2 * px), r(x + w - px, y + px, px, h - 2 * px)]
}

/// Where a window's tag is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TagAt {
    /// On the top edge, outside the window.
    Above,
    /// On the bottom edge, inside.
    Foot,
    /// From the top edge, inside: in full screen.
    Hangs,
}

/// The pictures of the tags, by guest, whether it hangs, and scale (its bits); a few guests at the scales of the screens.
#[derive(Default)]
pub struct Tags(Vec<(Guest, bool, u64, MemoryRenderBuffer)>);

/// How many are kept (the magnifier can have any scale).
const TAGS_KEPT: usize = 24;

impl Tags {
    pub fn picture(&mut self, fonts: &Fonts, guest: &Guest, at: TagAt, scale: f64) -> &MemoryRenderBuffer {
        let hangs = at == TagAt::Hangs;
        let i = match self.0.iter().position(|(g, h, s, _)| g == guest && *h == hangs && *s == scale.to_bits()) {
            Some(i) => i,
            None => {
                if self.0.len() >= TAGS_KEPT {
                    self.0.remove(0);
                }
                self.0.push((guest.clone(), hangs, scale.to_bits(), crate::switcher::to_buffer(&tag(fonts, guest, hangs, scale))));
                self.0.len() - 1
            }
        };
        &self.0[i].3
    }
}

/// The name as the tag has it, and the tag's size.
fn tag_text(fonts: &Fonts, name: &str) -> (String, Size<i32, Logical>) {
    let text = crate::switcher::clip(fonts, TAG_TEXT, name, TAG_MAX - 2.0 * TAG_PAD);
    let w = text_width(&fonts.bold, TAG_TEXT, &text) + 2.0 * TAG_PAD;
    (text, (w.ceil() as i32, TAG_H).into())
}

fn tag(fonts: &Fonts, guest: &Guest, hangs: bool, scale: f64) -> Pixmap {
    let (text, size) = tag_text(fonts, &guest.name);
    let (w, h) = crate::switcher::art_px(size, scale);
    let mut pix = Pixmap::new(w, h).expect("the tag's size");
    let ([r, g, b], f) = (guest.colour, scale as f32);
    // (the corners at the window's edge lie outside the picture)
    let round = 7.0 * f;
    fill_rounded(&mut pix, 0.0, if hangs { -round } else { 0.0 }, w as f32, h as f32 + round, round, (r, g, b, 255));
    let [r, g, b] = yggdrasil_conf::contrast::text_on(guest.colour);
    draw_text(&mut pix, &fonts.bold, TAG_TEXT * f, TAG_PAD * f, h as f32 / 2.0, (r, g, b, 255), &text);
    pix
}

/// Where the tag of a window that is drawn at `window` is, and how. `room` is what it may take above the window: the screen without the
/// bar; None: nothing (a tile, a maximized window).
pub fn tag_rect(
    fonts: &Fonts,
    name: &str,
    window: Rectangle<i32, Logical>,
    full: bool,
    room: Option<Rectangle<i32, Logical>>,
) -> (Rectangle<i32, Logical>, TagAt) {
    tag_place(tag_text(fonts, name).1, window, full, room)
}

fn tag_place(
    size: Size<i32, Logical>,
    window: Rectangle<i32, Logical>,
    full: bool,
    room: Option<Rectangle<i32, Logical>>,
) -> (Rectangle<i32, Logical>, TagAt) {
    let (x, y) = (window.loc.x + (window.size.w - size.w) / 2, window.loc.y);
    let put = |x: i32, y: i32| Rectangle::new(Point::from((x, y)), size);
    if full {
        return (put(x, y), TagAt::Hangs);
    }
    let above = put(x, y - size.h);
    // (it may reach past the screen's sides with its window, not under the bar)
    if room.is_some_and(|r| above.loc.y >= r.loc.y && y <= r.loc.y + r.size.h) {
        return (above, TagAt::Above);
    }
    let x = (window.loc.x + window.size.w - size.w - TAG_ASIDE).max(window.loc.x);
    (put(x, window.loc.y + window.size.h - size.h), TagAt::Foot)
}

/// Whether a guest's own pointer picture of `size` with its hotspot at `hot` is taken: not one that could be taken for a window, or
/// that lies away from the pointer.
pub fn pointer_taken(size: Size<i32, Logical>, hot: Point<i32, Logical>) -> bool {
    size.w <= POINTER_MAX && size.h <= POINTER_MAX && Rectangle::from_size(size).to_f64().contains(hot.to_f64())
}

#[cfg(test)]
mod tests {
    use super::*;
    use guest::GREY;

    #[test]
    fn only_limbos_guests_are_guests_and_none_of_them_goes_without_a_frame() {
        let named = |engine, id| Guest::named(Some(engine), Some(id));
        assert_eq!(named(LIMBO, "guest/lab/green"), Some(Guest { name: "lab".into(), colour: [52, 168, 83] }));
        // a program in Limbo's Wine, a Flatpak, one that says nothing
        assert_eq!(named(LIMBO, "games"), None);
        assert_eq!(named("org.flatpak", "guest/lab/green"), None);
        assert_eq!(Guest::named(Some(LIMBO), None), None);
        assert_eq!(Guest::named(None, Some("guest/lab/green")), None);
        // a colour from a newer Limbo, none, a name that is not one
        assert_eq!(named(LIMBO, "guest/lab/plaid"), Some(Guest { name: "lab".into(), colour: GREY }));
        assert_eq!(named(LIMBO, "guest/lab"), Some(Guest { name: "lab".into(), colour: GREY }));
        for bad in ["guest/", "guest//red", "guest/a b/red", "guest/a\u{202e}b/red"] {
            assert_eq!(named(LIMBO, bad).map(|g| g.name).as_deref(), Some("a Limbo guest"), "{bad}");
        }
        assert_eq!(named(LIMBO, &format!("guest/{}/red", "a".repeat(65))).unwrap().name, "a Limbo guest");
    }

    #[test]
    fn a_throwaway_guest_is_known_by_its_mark() {
        let green = Some(Guest { name: "lab".into(), colour: [52, 168, 83] });
        assert_eq!(Guest::named(Some(LIMBO), Some("guest/lab/green/throwaway")), green);
        let thrown = |engine, id| thrown_away(Some(engine), Some(id));
        // one that is not written as it should be has no clipboard either
        for id in ["guest/lab/green/throwaway", "guest/lab/throwaway", "guest/a b/plaid/throwaway"] {
            assert!(thrown(LIMBO, id), "{id}");
            assert!(!thrown("org.flatpak", id), "{id}");
        }
        for id in ["guest/lab/green", "guest/throwaway-1/green", "games", "throwaway"] {
            assert!(!thrown(LIMBO, id), "{id}");
        }
        assert!(!thrown_away(None, Some("guest/lab/green/throwaway")) && !thrown_away(Some(LIMBO), None));
    }

    #[test]
    fn a_guests_windows_have_the_guests_app_id_and_no_others() {
        let g = Guest::named(Some(LIMBO), Some("guest/lab/green/throwaway")).unwrap();
        assert_eq!(g.app_id(), "guest/lab/green");
        assert_eq!(guest::of(&g.app_id()), Some(("lab", g.colour)));
        let nameless = Guest::named(Some(LIMBO), Some("guest/a b/plaid")).unwrap();
        assert_eq!(nameless.app_id(), "guest/a Limbo guest/grey");
        assert_eq!(own_app_id("code".into()), "code");
        assert_eq!(own_app_id("guest/lab/green".into()), "guest-lab-green");
    }

    #[test]
    fn the_tag_hides_nothing_of_its_window_where_there_is_room() {
        let r = |x: i32, y: i32, w: i32, h: i32| Rectangle::<i32, Logical>::new((x, y).into(), (w, h).into());
        let (size, room) = (Size::from((60, TAG_H)), Some(r(0, 28, 1280, 692)));
        let place = |window, full, room| tag_place(size, window, full, room);
        let window = r(400, 100, 500, 300);
        assert_eq!(place(window, false, room), (r(620, 80, 60, 20), TagAt::Above));
        assert_eq!(place(r(400, 48, 500, 300), false, room), (r(620, 28, 60, 20), TagAt::Above), "just below the bar");
        assert_eq!(place(r(400, 47, 500, 300), false, room), (r(824, 327, 60, 20), TagAt::Foot), "no room");
        assert_eq!(place(window, false, None), (r(824, 380, 60, 20), TagAt::Foot), "a tile");
        assert_eq!(place(r(0, 0, 1280, 720), true, None), (r(610, 0, 60, 20), TagAt::Hangs));
        assert_eq!(place(r(400, 100, 50, 40), false, None).0, r(400, 120, 60, 20), "a window narrower than its tag");
    }

    #[test]
    fn a_title_begins_with_the_guests_name() {
        let g = Guest { name: "lab".into(), colour: GREY };
        assert_eq!((g.titled("Files"), g.titled("")), ("lab: Files".into(), "lab".into()));
    }

    #[test]
    fn a_frame_goes_all_the_way_round() {
        let rect = Rectangle::<i32, Physical>::new((10, 20).into(), (30, 12).into());
        for (inside, outer) in [(true, rect), (false, Rectangle::new((7, 17).into(), (36, 18).into()))] {
            let s = sides(rect, 3, inside);
            let on = |x: i32, y: i32| s.iter().filter(|r| r.contains(Point::from((x, y)))).count();
            for x in 0..60 {
                for y in 0..60 {
                    let p = Point::from((x, y));
                    let hole = Rectangle::new(outer.loc + Point::from((3, 3)), (outer.size.w - 6, outer.size.h - 6).into());
                    assert_eq!(on(x, y), usize::from(outer.contains(p) && !hole.contains(p)), "{x},{y}");
                }
            }
        }
        // a sliver is all frame
        let s = sides(Rectangle::new((0, 0).into(), (40, 2).into()), 3, true);
        assert!(s.iter().all(|r| r.size.h >= 0) && s[0].size == Size::from((40, 2)));
    }

    #[test]
    fn a_guests_pointer_is_small_and_at_the_pointer() {
        let taken = |w: i32, h: i32, x: i32, y: i32| pointer_taken((w, h).into(), (x, y).into());
        assert!(taken(24, 24, 0, 0) && taken(128, 128, 64, 64));
        assert!(!taken(129, 24, 0, 0) && !taken(24, 1000, 0, 0));
        assert!(!taken(24, 24, -300, 0) && !taken(24, 24, 24, 0));
    }
}

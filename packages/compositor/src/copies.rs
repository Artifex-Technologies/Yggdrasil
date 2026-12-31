//! A screen that shows another one's picture (Settings > Displays, "Duplicate": monitors.lua's `mirror`): lit, but no part of the
//! desktop. It is not in the space, no program is told of it, and nothing opens on it.
//!
//! What it copies is worked out anew each time the screens change (outputs.rs, `sources`): a screen whose source is off or
//! gone is a screen of its own until that one is back, so a laptop's lid never leaves the monitor beside it dark.
//!
//! The source's frame, the pointer in it, is drawn into a picture of its own at the source's size (only what changed), and that
//! picture goes onto the copy: whole, as large as it fits, black beside it. So a copy shows what its source does, the lock
//! screen and the window switcher included, at the copy's own refresh rate.

use std::rc::Rc;
use std::sync::Arc;

use smithay::backend::allocator::Fourcc;
use smithay::backend::renderer::damage::OutputDamageTracker;
use smithay::backend::renderer::element::memory::{MemoryRenderBuffer, MemoryRenderBufferRenderElement};
use smithay::backend::renderer::element::{Element, Id, Kind, RenderElement};
use smithay::backend::renderer::gles::{GlesRenderer, GlesTexture};
use smithay::backend::renderer::pixman::{PixmanRenderer, PixmanTexture};
use smithay::backend::renderer::utils::{CommitCounter, DamageBag, DamageSet, DamageSnapshot, OpaqueRegions};
use smithay::backend::renderer::{Bind, Frame, Offscreen, Renderer, Texture};
use smithay::output::Output;
use smithay::reexports::pixman;
use smithay::utils::{Buffer, Logical, Physical, Point, Rectangle, Scale, Size, Transform};

use crate::filter::screen_space;
use crate::state::{App, Draw};

/// Where a picture of `from` goes on a screen of `to`: as large as it fits whole, in the middle.
pub fn fitted(from: Size<i32, Physical>, to: Size<i32, Physical>) -> Rectangle<i32, Physical> {
    if from.w <= 0 || from.h <= 0 || to.w <= 0 || to.h <= 0 {
        return Rectangle::default();
    }
    let k = (to.w as f64 / from.w as f64).min(to.h as f64 / from.h as f64);
    let long = |v: i32, most: i32| ((v as f64 * k).round() as i32).clamp(1, most);
    let size = Size::from((long(from.w, to.w), long(from.h, to.h)));
    Rectangle::new(((to.w - size.w) / 2, (to.h - size.h) / 2).into(), size)
}

/// Where a point of a copy's glass (`at`, each from 0 to 1, as its picture is turned) is on its source, in the source's own
/// logical size: on the black beside the picture, the nearest edge.
pub fn through(copy: &Output, source: &Output, at: Point<f64, Logical>) -> Point<f64, Logical> {
    let (to, (from, scale)) = (screen_space(copy).0, screen_space(source));
    let r = fitted(from, to);
    let one = |p: f64, whole: i32, at: i32, size: i32, from: i32| {
        ((p * whole as f64 - at as f64) / size.max(1) as f64).clamp(0.0, 1.0) * from as f64 / scale
    };
    (one(at.x, to.w, r.loc.x, r.size.w, from.w), one(at.y, to.h, r.loc.y, r.size.h, from.h)).into()
}

/// The source drawn into a picture of its own.
struct Canvas<T, X> {
    target: T,
    texture: X,
    size: Size<i32, Physical>,
    scale: f64,
    tracker: OutputDamageTracker,
    /// it holds the last frame
    drawn: bool,
    /// what changed in it, for the copy's own damage tracking
    damage: DamageBag<i32, Physical>,
    id: Id,
    /// the pointer's picture as last drawn: the same one keeps its buffer, so a pointer at rest is no change
    pointer: Option<(Arc<crate::pointer::Picture>, MemoryRenderBuffer)>,
}

/// What a screen keeps while it is a copy, for the renderer that draws it.
#[derive(Default)]
pub struct Kept {
    gles: Option<Canvas<GlesTexture, GlesTexture>>,
    pixman: Option<Canvas<pixman::Image<'static, 'static>, PixTexture>>,
    /// it could not be drawn: said once
    told: bool,
}

impl Kept {
    fn failed(&mut self, copy: &Output, e: String) {
        if !std::mem::replace(&mut self.told, true) {
            eprintln!("yggdrasil-compositor: {}: the other screen's picture could not be drawn for it: {e}", copy.name());
        }
    }
}

/// Software drawing's picture: the memory is drawn into through one image and read through another, and stays while either is used.
#[derive(Clone)]
pub struct PixTexture {
    texture: PixmanTexture,
    _memory: Rc<Vec<std::cell::UnsafeCell<u32>>>,
}

fn canvas<T, X>((target, texture): (T, X), size: Size<i32, Physical>, scale: f64) -> Canvas<T, X> {
    Canvas {
        target,
        texture,
        size,
        scale,
        tracker: OutputDamageTracker::new(size, scale, Transform::Normal),
        drawn: false,
        damage: DamageBag::default(),
        id: Id::new(),
        pointer: None,
    }
}

impl<T, X: Clone> Canvas<T, X> {
    /// Draws the source's frame into it, and gives the element that shows it on `copy`.
    fn draw<R>(&mut self, app: &mut App, renderer: &mut R, copy: &Output, source: &Output) -> Result<CopyElement<X>, String>
    where
        R: Draw + Bind<T>,
        R::TextureId: Send + Clone + 'static,
    {
        let mut elements: Vec<R::Elem> = vec![];
        match app.pointer_picture(source) {
            Some((pic, (x, y))) => {
                if self.pointer.as_ref().is_none_or(|(p, _)| !Arc::ptr_eq(p, &pic) && **p != *pic) {
                    let size = (pic.w as i32, pic.h as i32);
                    let buf = MemoryRenderBuffer::from_slice(&pic.data, Fourcc::Argb8888, size, 1, Transform::Normal, None);
                    self.pointer = Some((pic.clone(), buf));
                }
                if let Some((_, buf)) = &self.pointer {
                    let (src, size) = crate::udev::pointer_rect(&pic, self.scale);
                    let at = (x as f64, y as f64);
                    let el =
                        MemoryRenderBufferRenderElement::from_buffer(renderer, at, buf, None, Some(src), Some(size), Kind::Unspecified);
                    elements.extend(el.ok().map(R::Elem::from));
                }
            }
            None => self.pointer = None,
        }
        let (shown, clear) = crate::readback::screen_elements(app, renderer, source, false);
        elements.extend(shown);
        let age = usize::from(std::mem::replace(&mut self.drawn, false));
        let mut into = renderer.bind(&mut self.target).map_err(|e| e.to_string())?;
        let r = self.tracker.render_output(renderer, &mut into, age, &elements, clear).map_err(|e| format!("{e:?}"))?;
        if let Some(d) = r.damage {
            self.damage.add(d.iter().copied());
        }
        self.drawn = true;
        Ok(CopyElement {
            id: self.id.clone(),
            texture: self.texture.clone(),
            size: self.size,
            at: fitted(self.size, screen_space(copy).0),
            edges: true,
            damage: self.damage.snapshot(),
        })
    }
}

/// The canvas in `kept`, made anew when the source's size or scale is another now.
fn at_size<'a, T, X>(
    kept: &'a mut Option<Canvas<T, X>>,
    source: &Output,
    make: impl FnOnce(Size<i32, Physical>) -> Result<(T, X), String>,
) -> Result<&'a mut Canvas<T, X>, String> {
    let (size, scale) = screen_space(source);
    match kept {
        Some(c) if c.size == size && c.scale == scale => {}
        _ => *kept = Some(canvas(make(size)?, size, scale)),
    }
    kept.as_mut().ok_or_else(|| "no picture for it".to_string())
}

/// What `copy` shows of `source`, with OpenGL ES (nothing, on black, when it cannot be drawn).
pub fn with_gles(app: &mut App, renderer: &mut GlesRenderer, kept: &mut Kept, copy: &Output, source: &Output) -> Vec<crate::state::Elem> {
    let made = at_size(&mut kept.gles, source, |size| {
        let t: GlesTexture = renderer.create_buffer(Fourcc::Abgr8888, (size.w, size.h).into()).map_err(|e| e.to_string())?;
        Ok((t.clone(), t))
    });
    match made.and_then(|c| c.draw(app, renderer, copy, source)) {
        Ok(e) => vec![e.into()],
        Err(e) => {
            kept.failed(copy, e);
            vec![]
        }
    }
}

/// The same in software drawing.
pub fn with_pixman(
    app: &mut App,
    renderer: &mut PixmanRenderer,
    kept: &mut Kept,
    copy: &Output,
    source: &Output,
) -> Vec<crate::state::PixElem> {
    let made = at_size(&mut kept.pixman, source, |size| {
        let (w, h) = (size.w.max(1) as usize, size.h.max(1) as usize);
        let memory: Rc<Vec<std::cell::UnsafeCell<u32>>> = Rc::new((0..w * h).map(|_| std::cell::UnsafeCell::new(0)).collect());
        let image = || {
            // SAFETY: h rows of w pixels each, which no reference is ever made to (UnsafeCell), used by this thread alone and kept by
            // `PixTexture`, which lies beside the image that is drawn into and goes with every element
            unsafe { pixman::Image::from_raw_mut(pixman::FormatCode::X8R8G8B8, w, h, memory.as_ptr() as *mut u32, w * 4, false) }
                .map_err(|_| "no picture for it in memory".to_string())
        };
        Ok((image()?, PixTexture { texture: PixmanTexture::from(image()?), _memory: memory.clone() }))
    });
    match made.and_then(|c| c.draw(app, renderer, copy, source)) {
        // Smithay reads nothing beside a picture there, so made larger or smaller its edges would be mixed with that: they are left out
        Ok(e) => vec![CopyElement { edges: e.size == e.at.size, ..e }.into()],
        Err(e) => {
            kept.failed(copy, e);
            vec![]
        }
    }
}

/// The source's picture on its copy. Opaque; never a scanout candidate.
pub struct CopyElement<X> {
    id: Id,
    texture: X,
    size: Size<i32, Physical>,
    at: Rectangle<i32, Physical>,
    /// whether its outermost pixels are shown
    edges: bool,
    damage: DamageSnapshot<i32, Physical>,
}

/// What changed in a picture of `size`, on the copy that shows it `to` that large: a pixel more on each side, since a pixel made
/// larger or smaller has a share of its neighbours.
fn scaled(d: Rectangle<i32, Physical>, size: Size<i32, Physical>, to: Size<i32, Physical>) -> Option<Rectangle<i32, Physical>> {
    if size == to {
        return Some(d);
    }
    let one = |at: i32, long: i32, from: i32, to: i32| {
        let k = to as f64 / from.max(1) as f64;
        let a = ((at - 1) as f64 * k).floor() as i32 - 1;
        let b = ((at + long + 1) as f64 * k).ceil() as i32 + 1;
        (a.max(0), b.min(to))
    };
    let (x, y) = (one(d.loc.x, d.size.w, size.w, to.w), one(d.loc.y, d.size.h, size.h, to.h));
    (x.1 > x.0 && y.1 > y.0).then(|| Rectangle::new((x.0, y.0).into(), (x.1 - x.0, y.1 - y.0).into()))
}

impl<X> Element for CopyElement<X> {
    fn id(&self) -> &Id {
        &self.id
    }
    fn current_commit(&self) -> CommitCounter {
        self.damage.current_commit()
    }
    fn src(&self) -> Rectangle<f64, Buffer> {
        let less = if self.edges { 0.0 } else { 1.0 };
        let long = |l: i32| (l as f64 - 2.0 * less).max(1.0);
        Rectangle::new((less, less).into(), (long(self.size.w), long(self.size.h)).into())
    }
    fn geometry(&self, _: Scale<f64>) -> Rectangle<i32, Physical> {
        self.at
    }
    fn transform(&self) -> Transform {
        Transform::Normal
    }
    fn damage_since(&self, _: Scale<f64>, commit: Option<CommitCounter>) -> DamageSet<i32, Physical> {
        match self.damage.damage_since(commit) {
            Some(d) => d.iter().filter_map(|d| scaled(*d, self.size, self.at.size)).collect(),
            None => DamageSet::from_slice(&[Rectangle::from_size(self.at.size)]),
        }
    }
    fn opaque_regions(&self, _: Scale<f64>) -> OpaqueRegions<i32, Physical> {
        OpaqueRegions::from_slice(&[Rectangle::from_size(self.at.size)])
    }
    fn kind(&self) -> Kind {
        Kind::Unspecified
    }
}

/// The texture that a renderer reads.
pub trait Readable<R: Renderer> {
    fn texture(&self) -> &R::TextureId;
}

impl Readable<GlesRenderer> for GlesTexture {
    fn texture(&self) -> &GlesTexture {
        self
    }
}

impl Readable<PixmanRenderer> for PixTexture {
    fn texture(&self) -> &PixmanTexture {
        &self.texture
    }
}

impl<R: Renderer, X: Readable<R>> RenderElement<R> for CopyElement<X>
where
    R::TextureId: Texture,
{
    fn draw(
        &self,
        frame: &mut R::Frame<'_, '_>,
        src: Rectangle<f64, Buffer>,
        dst: Rectangle<i32, Physical>,
        damage: &[Rectangle<i32, Physical>],
        opaque_regions: &[Rectangle<i32, Physical>],
        _: Option<&smithay::utils::user_data::UserDataMap>,
    ) -> Result<(), R::Error> {
        frame.render_texture_from_to(self.texture.texture(), src, dst, damage, opaque_regions, Transform::Normal, 1.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(x: i32, y: i32, w: i32, h: i32) -> Rectangle<i32, Physical> {
        Rectangle::new((x, y).into(), (w, h).into())
    }

    #[test]
    fn a_copy_is_whole_and_in_the_middle() {
        let fit = |a: (i32, i32), b: (i32, i32)| fitted(a.into(), b.into());
        assert_eq!(fit((1920, 1080), (1920, 1080)), r(0, 0, 1920, 1080));
        assert_eq!(fit((1920, 1080), (3840, 2160)), r(0, 0, 3840, 2160));
        assert_eq!(fit((3440, 1440), (1920, 1080)), r(0, 138, 1920, 804), "an ultrawide on a television: black above and below");
        assert_eq!(fit((1920, 1200), (1920, 1080)), r(96, 0, 1728, 1080), "a laptop on a television: black at the sides");
        assert_eq!(fit((1080, 1920), (1920, 1080)), r(656, 0, 608, 1080), "one that stands");
        assert_eq!(fit((0, 0), (1920, 1080)), Rectangle::default());
    }

    #[test]
    fn a_touch_on_a_copy_lands_on_what_it_shows() {
        let screen = |name: &str, w: i32, h: i32, scale: f64| {
            use smithay::output::{Mode, PhysicalProperties, Subpixel};
            let unknown = || "Unknown".to_string();
            let o = Output::new(
                name.into(),
                PhysicalProperties {
                    size: (0, 0).into(),
                    subpixel: Subpixel::Unknown,
                    make: unknown(),
                    model: unknown(),
                    serial_number: String::new(),
                },
            );
            let mode = Mode { size: (w, h).into(), refresh: 60_000 };
            o.change_current_state(Some(mode), None, Some(smithay::output::Scale::Fractional(scale)), None);
            o
        };
        // a laptop's 16:10 glass shows a 16:9 monitor at 1.25: 60 black rows above and below 1080
        let (glass, monitor) = (screen("eDP-1", 1920, 1200, 2.0), screen("DP-1", 2560, 1440, 1.25));
        let at = |x: f64, y: f64| through(&glass, &monitor, (x, y).into());
        assert_eq!(at(0.5, 0.5), (1024.0, 576.0).into());
        assert_eq!(at(0.0, 0.05), (0.0, 0.0).into(), "the picture's own corner");
        assert_eq!(at(1.0, 0.95), (2048.0, 1152.0).into());
        assert_eq!(at(0.25, 0.0), (512.0, 0.0).into(), "on the black: its edge");
    }

    #[test]
    fn a_change_is_drawn_again_with_its_neighbours() {
        let (size, half, twice) = ((200, 100).into(), (100, 50).into(), (400, 200).into());
        assert_eq!(scaled(r(10, 10, 20, 20), size, size), Some(r(10, 10, 20, 20)));
        assert_eq!(scaled(r(10, 10, 20, 20), size, half), Some(r(3, 3, 14, 14)));
        assert_eq!(scaled(r(10, 10, 20, 20), size, twice), Some(r(17, 17, 46, 46)));
        // never past the picture
        assert_eq!(scaled(r(0, 0, 200, 100), size, half), Some(r(0, 0, 100, 50)));
        assert_eq!(scaled(r(199, 99, 1, 1), size, twice), Some(r(395, 195, 5, 5)));
    }
}

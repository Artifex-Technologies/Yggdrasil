//! Tearing for full screen games (YGG-157): when a frame asks the GPU to flip at once (an asynchronous page flip) instead of
//! waiting for the vblank. A program asks with wp_tearing_control_v1 (its surface's committed hint, which the surface's element
//! reports as its presentation mode); the frame asks only when that program's picture is the full screen window on top, nothing
//! is drawn over it, and it went to the screen directly in the frame before (only the game's own buffer tears, never a
//! composited picture). Pure, so every rule is tested on its own; udev.rs asks it for each frame, headless.rs for its readout.
//!
//! Variable refresh does not hold it back: with both, frames inside the monitor's range go out at once and do not tear, and
//! above its top rate they tear instead of waiting (KWin's way). The off switch is display.conf's `tearing = off`
//! (yggdrasil_conf::display), read again live.

use smithay::backend::renderer::element::Element;
use smithay::backend::renderer::PresentationMode;
use smithay::output::Output;
use smithay::utils::{Physical, Rectangle};

/// Whether the frame's picture on top asks for tearing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ask {
    /// no full screen window covers the screen
    NotFull,
    /// the picture covering the screen does not ask (or none covers it)
    NotAsked,
    /// the picture covering the screen asks, but this is drawn over it (a notification, a menu, an Overlay layer)
    Over(&'static str),
    Asked,
}

/// Whether the frame asks: `elements` front to back without the pointer, `full` whether a full screen window covers the
/// screen, `kind` what an element is, for the log.
pub fn asked<E: Element>(elements: &[E], output: &Output, full: bool, kind: impl Fn(&E) -> &'static str) -> Ask {
    if !full {
        return Ask::NotFull;
    }
    let scale = output.current_scale().fractional_scale();
    let Some(top) = elements.iter().position(|e| covers(e.geometry(scale.into()), output)) else {
        return Ask::NotAsked;
    };
    match (elements[top].presentation_mode(), top) {
        (PresentationMode::Async, 0) => Ask::Asked,
        (PresentationMode::Async, _) => Ask::Over(kind(&elements[0])),
        _ => Ask::NotAsked,
    }
}

/// Whether a picture at `geo` covers all of `output`'s mode.
fn covers(geo: Rectangle<i32, Physical>, output: &Output) -> bool {
    output.current_mode().is_some_and(|m| geo.contains_rect(Rectangle::from_size(output.current_transform().transform_size(m.size))))
}

/// Why a frame that asks does not tear.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hold {
    /// display.conf's `tearing = off`
    Off,
    /// the screen is drawn in software (pixman): no buffer of the game's goes to the screen
    Software,
    /// the GPU's driver cannot flip asynchronously
    NoAsyncFlips,
    /// the GPU refused this game's buffer for an asynchronous flip (its format, or the test): remembered for the full screen
    /// spell, as Smithay then composites the frame, and asking again would switch between direct and copied every frame
    Refused,
    /// the pointer is drawn on the screen: an asynchronous flip may change only the primary plane
    Pointer,
    /// the game's picture did not go to the screen directly in the frame before (only its own buffer tears)
    Composited,
}

impl std::fmt::Display for Hold {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Hold::Off => "switched off (display.conf: tearing = off)",
            Hold::Software => "the screen is drawn in software",
            Hold::NoAsyncFlips => "this GPU cannot flip asynchronously",
            Hold::Refused => "the GPU does not flip this game's buffer asynchronously (its format, or the GPU's test)",
            Hold::Pointer => "the pointer is shown on the screen",
            Hold::Composited => "the game's picture is copied, not sent to the screen directly",
        })
    }
}

/// The frame's flip: Ok(true) asynchronous, Ok(false) at the vblank as always (the frame does not ask), Err why a frame that
/// asks waits for the vblank. `on` is the switch, `gles` whether the screen is drawn on the GPU, `gpu_async` whether its
/// driver flips asynchronously, `refused` whether the GPU refused the picture on top for an asynchronous flip in this full
/// screen spell, `pointer` whether the pointer is drawn on the screen, `direct` whether the picture on top went to the screen
/// directly in the frame before.
pub fn decide(on: bool, gles: bool, gpu_async: bool, ask: Ask, refused: bool, pointer: bool, direct: bool) -> Result<bool, Hold> {
    if ask != Ask::Asked {
        return Ok(false);
    }
    match () {
        _ if !on => Err(Hold::Off),
        _ if !gles => Err(Hold::Software),
        _ if !gpu_async => Err(Hold::NoAsyncFlips),
        _ if refused => Err(Hold::Refused),
        _ if pointer => Err(Hold::Pointer),
        _ if !direct => Err(Hold::Composited),
        _ => Ok(true),
    }
}

/// The presentation mode a frame asks of Smithay's DRM compositor.
pub fn mode(tear: Result<bool, Hold>) -> PresentationMode {
    if tear == Ok(true) {
        PresentationMode::Async
    } else {
        PresentationMode::VSync
    }
}

/// The log's words for a screen's tearing changing: None while nothing changed. `was` and `now` are whether frames went out
/// asynchronously; `why` the frame's decision, `ask` its ask, `refused` whether the GPU flipped with vsync a frame that asked.
pub fn change_told(was: bool, now: bool, tear: Result<bool, Hold>, ask: Ask, refused: bool) -> Option<String> {
    match (was, now) {
        (false, true) => Some("tearing on (asynchronous page flips for the full screen game)".into()),
        (true, false) => Some(format!(
            "tearing off: {}",
            match (tear, ask) {
                (Err(h), _) => h.to_string(),
                (_, Ask::Over(what)) => format!("drawn over it: {what}"),
                (_, Ask::NotFull) => "no full screen window covers the screen".into(),
                (Ok(true), _) if refused => "the GPU flipped with vsync (refused, or the planes changed)".into(),
                _ => "the game no longer asks".into(),
            }
        )),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use smithay::backend::renderer::element::Id;
    use smithay::backend::renderer::utils::{CommitCounter, DamageSet, OpaqueRegions};
    use smithay::output::{Mode, PhysicalProperties, Scale, Subpixel};
    use smithay::utils::{Buffer as BufferCoords, Point, Size};

    /// An element with a place, a size and a presentation mode, as a frame's elements have.
    struct E {
        id: Id,
        geo: Rectangle<i32, Physical>,
        mode: PresentationMode,
        kind: &'static str,
    }

    fn e(x: i32, y: i32, w: i32, h: i32, mode: PresentationMode, kind: &'static str) -> E {
        E { id: Id::new(), geo: Rectangle::new(Point::from((x, y)), Size::from((w, h))), mode, kind }
    }

    impl Element for E {
        fn id(&self) -> &Id {
            &self.id
        }
        fn current_commit(&self) -> CommitCounter {
            CommitCounter::default()
        }
        fn src(&self) -> Rectangle<f64, BufferCoords> {
            Rectangle::from_size(Size::from((self.geo.size.w as f64, self.geo.size.h as f64)))
        }
        fn geometry(&self, _scale: smithay::utils::Scale<f64>) -> Rectangle<i32, Physical> {
            self.geo
        }
        fn damage_since(&self, _: smithay::utils::Scale<f64>, _: Option<CommitCounter>) -> DamageSet<i32, Physical> {
            DamageSet::default()
        }
        fn opaque_regions(&self, _: smithay::utils::Scale<f64>) -> OpaqueRegions<i32, Physical> {
            OpaqueRegions::default()
        }
        fn presentation_mode(&self) -> PresentationMode {
            self.mode
        }
    }

    fn output() -> Output {
        let o = Output::new(
            "TEST-1".into(),
            PhysicalProperties {
                size: (0, 0).into(),
                subpixel: Subpixel::Unknown,
                make: "t".into(),
                model: "t".into(),
                serial_number: "t".into(),
            },
        );
        let mode = Mode { size: (1920, 1080).into(), refresh: 60_000 };
        o.change_current_state(Some(mode), None, Some(Scale::Integer(1)), None);
        o.set_preferred(mode);
        o
    }

    const ASYNC: PresentationMode = PresentationMode::Async;
    const VSYNC: PresentationMode = PresentationMode::VSync;

    fn ask(elements: &[E], full: bool) -> Ask {
        asked(elements, &output(), full, |e| e.kind)
    }

    #[test]
    fn a_full_screen_picture_that_asks_and_covers_the_screen_asks() {
        assert_eq!(ask(&[e(0, 0, 1920, 1080, ASYNC, "game")], true), Ask::Asked);
        // bigger than the screen still covers it
        assert_eq!(ask(&[e(-10, -10, 2000, 1100, ASYNC, "game")], true), Ask::Asked);
    }

    #[test]
    fn nothing_asks_outside_full_screen_or_without_the_hint() {
        assert_eq!(ask(&[e(0, 0, 1920, 1080, ASYNC, "game")], false), Ask::NotFull);
        assert_eq!(ask(&[e(0, 0, 1920, 1080, VSYNC, "game")], true), Ask::NotAsked);
        // smaller than the screen: no one picture covers it
        assert_eq!(ask(&[e(0, 0, 1280, 720, ASYNC, "game")], true), Ask::NotAsked);
        assert_eq!(ask(&[], true), Ask::NotAsked);
    }

    #[test]
    fn something_in_front_of_the_game_is_named() {
        let a = [e(1600, 20, 300, 80, VSYNC, "a notification"), e(0, 0, 1920, 1080, ASYNC, "game")];
        assert_eq!(ask(&a, true), Ask::Over("a notification"));
        // a picture covering the screen in front that does not ask: the game is not what is shown
        let b = [e(0, 0, 1920, 1080, VSYNC, "the lock"), e(0, 0, 1920, 1080, ASYNC, "game")];
        assert_eq!(ask(&b, true), Ask::NotAsked);
    }

    #[test]
    fn a_frame_that_does_not_ask_flips_at_the_vblank_whatever_else_holds() {
        for a in [Ask::NotFull, Ask::NotAsked, Ask::Over("x")] {
            assert_eq!(decide(false, false, false, a, true, true, false), Ok(false));
        }
        assert_eq!(decide(true, true, true, Ask::Asked, false, false, true), Ok(true));
    }

    #[test]
    fn each_hold_alone_keeps_the_vblank() {
        assert_eq!(decide(false, true, true, Ask::Asked, false, false, true), Err(Hold::Off));
        assert_eq!(decide(true, false, true, Ask::Asked, false, false, true), Err(Hold::Software));
        assert_eq!(decide(true, true, false, Ask::Asked, false, false, true), Err(Hold::NoAsyncFlips));
        assert_eq!(decide(true, true, true, Ask::Asked, true, false, true), Err(Hold::Refused));
        assert_eq!(decide(true, true, true, Ask::Asked, false, true, true), Err(Hold::Pointer));
        assert_eq!(decide(true, true, true, Ask::Asked, false, false, false), Err(Hold::Composited));
    }

    #[test]
    fn the_first_hold_in_order_is_the_one_told() {
        assert_eq!(decide(false, false, false, Ask::Asked, true, true, false), Err(Hold::Off));
        assert_eq!(decide(true, false, false, Ask::Asked, true, true, false), Err(Hold::Software));
        assert_eq!(decide(true, true, false, Ask::Asked, true, true, false), Err(Hold::NoAsyncFlips));
        assert_eq!(decide(true, true, true, Ask::Asked, true, true, false), Err(Hold::Refused));
        assert_eq!(decide(true, true, true, Ask::Asked, false, true, false), Err(Hold::Pointer));
    }

    #[test]
    fn only_a_frame_that_tears_asks_smithay_for_an_asynchronous_flip() {
        assert_eq!(mode(Ok(true)), ASYNC);
        assert_eq!(mode(Ok(false)), VSYNC);
        assert_eq!(mode(Err(Hold::Pointer)), VSYNC);
    }

    #[test]
    fn the_log_tells_each_change_and_why_it_stopped() {
        assert_eq!(change_told(false, false, Ok(false), Ask::NotFull, false), None);
        assert_eq!(change_told(true, true, Ok(true), Ask::Asked, false), None);
        assert!(change_told(false, true, Ok(true), Ask::Asked, false).unwrap().starts_with("tearing on"));
        let off = |tear, ask, refused| change_told(true, false, tear, ask, refused).unwrap();
        assert_eq!(off(Err(Hold::Pointer), Ask::Asked, false), "tearing off: the pointer is shown on the screen");
        assert_eq!(off(Ok(false), Ask::Over("a menu"), false), "tearing off: drawn over it: a menu");
        assert_eq!(off(Ok(false), Ask::NotAsked, false), "tearing off: the game no longer asks");
        assert_eq!(off(Ok(false), Ask::NotFull, false), "tearing off: no full screen window covers the screen");
        assert_eq!(off(Ok(true), Ask::Asked, true), "tearing off: the GPU flipped with vsync (refused, or the planes changed)");
    }
}

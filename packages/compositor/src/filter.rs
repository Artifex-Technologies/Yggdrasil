//! Colour filters (Settings > Accessibility, panel.conf's `color_filter`): greyscale, and three for colour blindness. Each is
//! one 3x3 matrix on a pixel's red, green and blue (`matrix`), applied after everything is drawn, to the whole screen:
//!
//! - **The GPU's own colour matrix** (the CRTC's `CTM` property, udev.rs) where the screen's CRTC has one and the screen is
//!   drawn with OpenGL ES: the filter times Night Light's tint, one matrix the display hardware applies as it scans out. Nothing
//!   more is drawn and direct scanout stays.
//! - **A shader pass** (`Screen::through`) where it has none (and on the headless and nested backends): the screen is drawn
//!   into a picture of its own on the GPU, and that picture through the filter's shader onto the screen; only what changed is
//!   drawn again, both times. While it is on, no window goes to the screen directly (scanout): its picture is in the pass.
//!   The pointer stays outside the pass (on its own plane, or drawn over the filtered picture).
//! - **Nothing in software drawing** (pixman: Safe Mode, a machine without OpenGL ES): Settings says so.
//!
//! The colour-blind filters are the Daltonize algorithm's, with its matrices: the colour is turned into the eye's cone responses (LMS), the
//! missing cone made from the other two (what the person sees), back into RGB; what is lost (the colour minus what is seen) is
//! moved into channels the person tells apart. Every step is linear, so the whole is one matrix: I + SHIFT x (I - seen). The
//! pixel is clamped to 0..1 at the end, as the shader did (the CTM clamps the same way).
use smithay::backend::allocator::Fourcc;
use smithay::backend::renderer::damage::OutputDamageTracker;
use smithay::backend::renderer::element::{Element, Id, Kind, RenderElement, RenderElementStates};
use smithay::backend::renderer::gles::{GlesError, GlesFrame, GlesRenderer, GlesTexProgram, GlesTexture, Uniform, UniformName};
use smithay::backend::renderer::gles::{UniformType, UniformValue};
use smithay::backend::renderer::utils::{CommitCounter, DamageBag, DamageSet, DamageSnapshot, OpaqueRegions};
use smithay::backend::renderer::{Bind, Offscreen};
use smithay::output::Output;
use smithay::utils::{Buffer, Physical, Rectangle, Scale, Size, Transform};
use yggdrasil_conf::ColorFilter;

use crate::ctm::{times, IDENTITY};
use crate::state::Elem;

/// Rec. 709's luma: how light a colour looks, as the grey it becomes.
const LUMA: [f64; 3] = [0.2126, 0.7152, 0.0722];
/// RGB to the cone responses (LMS) and back, row by row.
const TO_LMS: [f64; 9] = [17.8824, 43.5161, 4.11935, 3.45565, 27.1554, 3.86714, 0.0299566, 0.184309, 1.46709];
const TO_RGB: [f64; 9] =
    [0.0809444479, -0.130504409, 0.116721066, -0.0102485335, 0.0540193266, -0.113614708, -0.000365296938, -0.00412161469, 0.693511405];
/// What a protanope (no red cones), deuteranope (no green) and tritanope (no blue) sees, in LMS: the missing cone's response
/// made from the other two.
const PROTANOPIA: [f64; 9] = [0.0, 2.02344, -2.52581, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0];
const DEUTERANOPIA: [f64; 9] = [1.0, 0.0, 0.0, 0.494207, 0.0, 1.24827, 0.0, 0.0, 1.0];
const TRITANOPIA: [f64; 9] = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, -0.395913, 0.801109, 0.0];
/// Where what is lost goes: red's loss into green and blue (0.7 each), green's into green, blue's into blue.
const SHIFT: [f64; 9] = [0.0, 0.0, 0.0, 0.7, 1.0, 0.0, 0.7, 0.0, 1.0];

/// A filter's matrix, row by row (out = M x (r, g, b)); None for no filter.
pub fn matrix(f: ColorFilter) -> Option<[f64; 9]> {
    let daltonize = |sim: &[f64; 9]| {
        let seen = times(&TO_RGB, &times(sim, &TO_LMS));
        let lost: [f64; 9] = std::array::from_fn(|i| IDENTITY[i] - seen[i]);
        let moved = times(&SHIFT, &lost);
        std::array::from_fn(|i| IDENTITY[i] + moved[i])
    };
    Some(match f {
        ColorFilter::None => return None,
        ColorFilter::Greyscale => std::array::from_fn(|i| LUMA[i % 3]),
        ColorFilter::Protanopia => daltonize(&PROTANOPIA),
        ColorFilter::Deuteranopia => daltonize(&DEUTERANOPIA),
        ColorFilter::Tritanopia => daltonize(&TRITANOPIA),
    })
}

/// The filter's shader: the screen's picture (`tex`) times `colour_matrix`, clamped, opaque. GLSL ES 1.00, as Smithay's own
/// texture shaders (OpenGL ES 2 is all it may count on).
const SHADER: &str = r#"#version 100

//_DEFINES_

#if defined(EXTERNAL)
#extension GL_OES_EGL_image_external : require
#endif

#ifdef GL_FRAGMENT_PRECISION_HIGH
precision highp float;
#else
precision mediump float;
#endif
#if defined(EXTERNAL)
uniform samplerExternalOES tex;
#else
uniform sampler2D tex;
#endif

uniform float alpha;
uniform mat3 colour_matrix;
varying vec2 v_coords;

#if defined(DEBUG_FLAGS)
uniform float tint;
#endif

void main() {
    vec3 rgb = clamp(colour_matrix * texture2D(tex, v_coords).rgb, 0.0, 1.0);
    vec4 color = vec4(rgb, 1.0) * alpha;
#if defined(DEBUG_FLAGS)
    if (tint == 1.0)
        color = vec4(0.0, 0.2, 0.0, 0.2) + color * 0.8;
#endif
    gl_FragColor = color;
}
"#;

/// A screen's size in the space its elements are placed in (its mode turned as the screen is), and its scale.
pub fn screen_space(output: &Output) -> (Size<i32, Physical>, f64) {
    let size = output.current_mode().map(|m| output.current_transform().transform_size(m.size)).unwrap_or_default();
    (size, output.current_scale().fractional_scale())
}

/// The screen drawn into a picture of its own, for the filter to be drawn from.
struct Pass {
    texture: GlesTexture,
    size: Size<i32, Physical>,
    scale: f64,
    /// draws the screen's elements into the texture, only what changed
    tracker: OutputDamageTracker,
    /// the texture holds the last frame
    drawn: bool,
    /// what changed in the texture, for the screen's own damage tracking (the element's commits)
    damage: DamageBag<i32, Physical>,
    id: Id,
    matrix: [f64; 9],
    /// the states of the elements drawn into the texture in its last draw: which screen times each window's frames goes by
    /// these (`Screen::add_states_to`), as the screen's own frame has only the filter's element
    states: RenderElementStates,
}

impl Pass {
    fn new(renderer: &mut GlesRenderer, size: Size<i32, Physical>, scale: f64, matrix: [f64; 9]) -> Result<Pass, GlesError> {
        let texture: GlesTexture = renderer.create_buffer(Fourcc::Abgr8888, (size.w, size.h).into())?;
        Ok(Pass {
            texture,
            size,
            scale,
            tracker: OutputDamageTracker::new(size, scale, Transform::Normal),
            drawn: false,
            damage: DamageBag::default(),
            id: Id::new(),
            matrix,
            states: RenderElementStates::default(),
        })
    }

    fn draw(&mut self, renderer: &mut GlesRenderer, elements: &[Elem], clear: [f32; 4]) -> Result<(), String> {
        let age = usize::from(self.drawn);
        let mut fb = renderer.bind(&mut self.texture).map_err(|e| e.to_string())?;
        let r = self.tracker.render_output(renderer, &mut fb, age, elements, clear).map_err(|e| format!("{e:?}"))?;
        if let Some(d) = r.damage {
            self.damage.add(d.iter().copied());
        }
        self.states = r.states;
        self.drawn = true;
        Ok(())
    }
}

/// A screen's colour filter drawn with a shader: its pass while a filter is on (none otherwise: the picture is freed).
#[derive(Default)]
pub struct Screen {
    pass: Option<Pass>,
    /// the shader, built the first time a filter is on (on the screen's GPU)
    program: Option<GlesTexProgram>,
    /// the shader or the picture could not be made: the screen shows no filter (said once)
    broken: bool,
}

impl Screen {
    /// The states of the elements drawn through the filter in this frame, added to the frame's own (`states`), which have
    /// only the filter's element: so a window under a colour filter is timed by its screen as any other. Nothing while no
    /// filter is on.
    pub fn add_states_to(&self, states: &mut RenderElementStates) {
        if let Some(p) = &self.pass {
            states.states.extend(p.states.states.iter().map(|(id, s)| (id.clone(), *s)));
        }
    }

    /// The elements a screen shows: as they are without a filter (`matrix` None), else drawn into the pass's picture and given
    /// back as the one element that draws it through the filter. `clear` is the screen's background.
    pub fn through(
        &mut self,
        renderer: &mut GlesRenderer,
        output: &Output,
        matrix: Option<[f64; 9]>,
        elements: Vec<Elem>,
        clear: [f32; 4],
    ) -> Vec<Elem> {
        let Some(m) = matrix.filter(|_| !self.broken) else {
            self.pass = None;
            return elements;
        };
        match self.filtered(renderer, output, m, &elements, clear) {
            Ok(e) => vec![Elem::Filter(e)],
            Err(e) => {
                eprintln!("yggdrasil-compositor: {}: no colour filter: {e}", output.name());
                self.broken = true;
                self.pass = None;
                elements
            }
        }
    }

    fn filtered(
        &mut self,
        renderer: &mut GlesRenderer,
        output: &Output,
        m: [f64; 9],
        elements: &[Elem],
        clear: [f32; 4],
    ) -> Result<FilterElement, String> {
        let program = match &self.program {
            Some(p) => p.clone(),
            None => {
                let built = renderer
                    .compile_custom_texture_shader(SHADER, &[UniformName::new("colour_matrix", UniformType::Matrix3x3)])
                    .map_err(|e| format!("the shader did not build: {e}"))?;
                self.program.insert(built).clone()
            }
        };
        let (size, scale) = screen_space(output);
        // a new picture when the screen's size or scale changed (a new element: the screen drawn whole)
        if self.pass.as_ref().is_none_or(|p| p.size != size || p.scale != scale) {
            self.pass = Some(Pass::new(renderer, size, scale, m).map_err(|e| format!("no picture for it on the GPU: {e}"))?);
        }
        let pass = self.pass.as_mut().expect("made above");
        if pass.matrix != m {
            // another filter, or Night Light changed with it: all of it again through the new matrix
            pass.matrix = m;
            pass.damage.add([Rectangle::from_size(size)]);
        }
        pass.draw(renderer, elements, clear)?;
        Ok(FilterElement {
            id: pass.id.clone(),
            texture: pass.texture.clone(),
            size,
            damage: pass.damage.snapshot(),
            program,
            uniform: gl_matrix(&m),
        })
    }
}

/// A row-by-row matrix as OpenGL takes it (column by column, as `transpose` must be false in OpenGL ES 2).
fn gl_matrix(m: &[f64; 9]) -> [f32; 9] {
    std::array::from_fn(|i| m[(i % 3) * 3 + i / 3] as f32)
}

/// The screen's picture from the pass, drawn through the filter. Opaque and covering the screen; never a scanout candidate.
pub struct FilterElement {
    id: Id,
    texture: GlesTexture,
    size: Size<i32, Physical>,
    damage: DamageSnapshot<i32, Physical>,
    program: GlesTexProgram,
    uniform: [f32; 9],
}

impl Element for FilterElement {
    fn id(&self) -> &Id {
        &self.id
    }
    fn current_commit(&self) -> CommitCounter {
        self.damage.current_commit()
    }
    fn src(&self) -> Rectangle<f64, Buffer> {
        Rectangle::from_size((self.size.w as f64, self.size.h as f64).into())
    }
    fn geometry(&self, _: Scale<f64>) -> Rectangle<i32, Physical> {
        Rectangle::from_size(self.size)
    }
    fn transform(&self) -> Transform {
        Transform::Normal
    }
    fn damage_since(&self, _: Scale<f64>, commit: Option<CommitCounter>) -> DamageSet<i32, Physical> {
        self.damage.damage_since(commit).unwrap_or_else(|| DamageSet::from_slice(&[Rectangle::from_size(self.size)]))
    }
    fn opaque_regions(&self, _: Scale<f64>) -> OpaqueRegions<i32, Physical> {
        OpaqueRegions::from_slice(&[Rectangle::from_size(self.size)])
    }
    fn kind(&self) -> Kind {
        Kind::Unspecified
    }
}

impl RenderElement<GlesRenderer> for FilterElement {
    fn draw(
        &self,
        frame: &mut GlesFrame<'_, '_>,
        src: Rectangle<f64, Buffer>,
        dst: Rectangle<i32, Physical>,
        damage: &[Rectangle<i32, Physical>],
        opaque_regions: &[Rectangle<i32, Physical>],
        _: Option<&smithay::utils::user_data::UserDataMap>,
    ) -> Result<(), GlesError> {
        let m = Uniform::new("colour_matrix", UniformValue::Matrix3x3 { matrices: vec![self.uniform], transpose: false });
        frame.render_texture_from_to(&self.texture, src, dst, damage, opaque_regions, Transform::Normal, 1.0, Some(&self.program), &[m])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The Daltonize shader, step by step (GLSL's mat3 columns turned into rows here).
    fn old_shader(name: ColorFilter, c: [f64; 3]) -> [f64; 3] {
        let mul = |m: &[f64; 9], v: [f64; 3]| -> [f64; 3] { std::array::from_fn(|r| (0..3).map(|k| m[r * 3 + k] * v[k]).sum()) };
        if name == ColorFilter::Greyscale {
            let g = 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
            return [g; 3];
        }
        let sim = match name {
            ColorFilter::Protanopia => PROTANOPIA,
            ColorFilter::Deuteranopia => DEUTERANOPIA,
            _ => TRITANOPIA,
        };
        let seen = mul(&TO_RGB, mul(&sim, mul(&TO_LMS, c)));
        let err = [c[0] - seen[0], c[1] - seen[1], c[2] - seen[2]];
        let shift = [0.0, 0.7 * err[0] + err[1], 0.7 * err[0] + err[2]];
        std::array::from_fn(|i| (c[i] + shift[i]).clamp(0.0, 1.0))
    }

    fn apply(m: &[f64; 9], c: [f64; 3]) -> [f64; 3] {
        std::array::from_fn(|r| (0..3).map(|k| m[r * 3 + k] * c[k]).sum::<f64>().clamp(0.0, 1.0))
    }

    #[test]
    fn each_filter_is_one_matrix_that_does_what_the_old_shader_did() {
        assert_eq!(matrix(ColorFilter::None), None);
        let colours = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [1.0, 1.0, 0.0], [0.2, 0.5, 0.8], [0.05, 0.05, 0.08]];
        for f in ColorFilter::ALL.into_iter().skip(1) {
            let m = matrix(f).unwrap();
            for c in colours {
                let (have, want) = (apply(&m, c), old_shader(f, c));
                assert!(have.iter().zip(want).all(|(a, b)| (a - b).abs() < 1e-9), "{f:?} {c:?}: {have:?}, the shader {want:?}");
            }
            // white stays white, black black: a filter changes colours, not how bright the screen is
            assert!(apply(&m, [1.0; 3]).iter().all(|v| (v - 1.0).abs() < 1e-4), "{f:?}");
            assert_eq!(apply(&m, [0.0; 3]), [0.0; 3]);
        }
        // a protanope's red: kept red, with green and blue added so it stands apart from green
        let p = apply(&matrix(ColorFilter::Protanopia).unwrap(), [1.0, 0.0, 0.0]);
        assert!((p[1] - 0.509).abs() < 0.001 && (p[2] - 0.617).abs() < 0.001, "{p:?}");
        assert_eq!(matrix(ColorFilter::Greyscale).unwrap()[3..6], LUMA);
        // OpenGL's order: column by column
        assert_eq!(gl_matrix(&[1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0]), [1.0, 4.0, 7.0, 2.0, 5.0, 8.0, 3.0, 6.0, 9.0]);
    }

    /// The shader pass on Mesa's software OpenGL ES (no GPU, no screen; skipped without it): a screen of four colours drawn
    /// through each filter, every quarter read back as the matrix makes it; only what changed drawn again; the pass's picture
    /// freed when the filter goes.
    #[test]
    fn the_shader_pass_draws_a_screen_through_the_filter() {
        use crate::look::Strip;
        use smithay::backend::renderer::gles::GlesRenderbuffer;
        use smithay::backend::renderer::ExportMem;
        use smithay::output::{Mode, PhysicalProperties, Subpixel};

        let Some(mut r) = crate::look::storage::software_gles() else { return };
        let (w, h) = (64, 48);
        let props = PhysicalProperties {
            size: (0, 0).into(),
            subpixel: Subpixel::Unknown,
            make: String::new(),
            model: String::new(),
            serial_number: String::new(),
        };
        let output = Output::new("TEST-1".into(), props);
        output.change_current_state(Some(Mode { size: (w, h).into(), refresh: 60_000 }), None, None, None);
        // red, green and blue quarters; the fourth is the background, yellow
        let (red, green, blue) = (Id::new(), Id::new(), Id::new());
        let quarter = |id: &Id, x: i32, y: i32, rgba: [u8; 4]| {
            Elem::from(Strip::new(id.clone(), Rectangle::new((x, y).into(), (w / 2, h / 2).into()), rgba))
        };
        let scene = |top_left: (&Id, [u8; 4])| -> Vec<Elem> {
            vec![
                quarter(top_left.0, 0, 0, top_left.1),
                quarter(&green, w / 2, 0, [0, 255, 0, 255]),
                quarter(&blue, 0, h / 2, [0, 0, 255, 255]),
            ]
        };
        let clear = [1.0f32, 1.0, 0.0, 1.0];
        let mut screen = Screen::default();
        let mut target: GlesRenderbuffer = r.create_buffer(Fourcc::Abgr8888, (w, h).into()).unwrap();
        let mut tracker = OutputDamageTracker::from_output(&output);
        // the screen drawn from the elements (as the DRM compositor does), and read back: RGBA, top row first
        let mut show = |r: &mut GlesRenderer, els: &[Elem], age: usize| -> (Vec<u8>, bool) {
            let mut fb = r.bind(&mut target).unwrap();
            let changed = tracker.render_output(r, &mut fb, age, els, [0.0f32, 0.0, 0.0, 1.0]).unwrap().damage.is_some();
            let map = r.copy_framebuffer(&fb, Rectangle::from_size((w, h).into()), Fourcc::Abgr8888).unwrap();
            (r.map_texture(&map).unwrap().to_vec(), changed)
        };
        let at = |px: &[u8], x: i32, y: i32| -> [f64; 3] {
            let i = ((y * w + x) * 4) as usize;
            [px[i] as f64 / 255.0, px[i + 1] as f64 / 255.0, px[i + 2] as f64 / 255.0]
        };
        let near = |a: [f64; 3], b: [f64; 3]| a.iter().zip(b).all(|(a, b)| (a - b).abs() <= 1.5 / 255.0);
        for f in ColorFilter::ALL.into_iter().skip(1) {
            let m = matrix(f).unwrap();
            let els = screen.through(&mut r, &output, Some(m), scene((&red, [255, 0, 0, 255])), clear);
            assert!(matches!(els.as_slice(), [Elem::Filter(_)]), "{f:?}: one element, the filtered picture");
            let (px, _) = show(&mut r, &els, 0);
            let quarters =
                [(5, 5, [1.0, 0.0, 0.0]), (w - 5, 5, [0.0, 1.0, 0.0]), (5, h - 5, [0.0, 0.0, 1.0]), (w - 5, h - 5, [1.0, 1.0, 0.0])];
            for (x, y, c) in quarters {
                let (have, want) = (at(&px, x, y), apply(&m, c));
                assert!(near(have, want), "{f:?} at {x},{y}: {have:?}, the matrix makes {want:?}");
            }
        }
        // back to greyscale: drawn whole; then nothing changed: nothing drawn
        let m = matrix(ColorFilter::Greyscale).unwrap();
        let els = screen.through(&mut r, &output, Some(m), scene((&red, [255, 0, 0, 255])), clear);
        assert!(show(&mut r, &els, 1).1, "another filter: drawn again");
        let els = screen.through(&mut r, &output, Some(m), scene((&red, [255, 0, 0, 255])), clear);
        let Elem::Filter(f) = &els[0] else { panic!("filtered") };
        let before = f.current_commit();
        assert!(!show(&mut r, &els, 1).1, "nothing changed: nothing drawn");
        // the top left quarter turns white: only it is drawn again
        let white = Id::new();
        let els = screen.through(&mut r, &output, Some(m), scene((&white, [255; 4])), clear);
        let Elem::Filter(f) = &els[0] else { panic!("filtered") };
        let damage: Vec<_> = f.damage_since(Scale::from(1.0), Some(before)).into_iter().collect();
        assert_eq!(damage, [Rectangle::new((0, 0).into(), (w / 2, h / 2).into())], "only the quarter that changed");
        let (px, _) = show(&mut r, &els, 1);
        assert!(near(at(&px, 5, 5), [1.0; 3]), "white stays white: {:?}", at(&px, 5, 5));
        // the filter off: the elements as they are, the picture freed
        let els = screen.through(&mut r, &output, None, scene((&red, [255, 0, 0, 255])), clear);
        assert_eq!(els.len(), 3);
        assert!(screen.pass.is_none());
    }
}

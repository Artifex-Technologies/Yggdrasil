//! A screen's colour matrix (CTM): the desktop's own tint, and one a program sets through hyprland-ctm-control-v1.
//!
//! - **The desktop's tint** (YGG-219): Night Light (yggdrasil_conf::nightlight, run by the panel and Settings) sets one matrix
//!   for every screen through the control socket (`ctm set M0 ... M8`, `ctm clear`; wmctl.rs). It holds for screens plugged
//!   in later too, and setting the one in force again changes nothing (nothing is drawn for it).
//! - **hyprland-ctm-control-v1** stays for other programs (hyprsunset, if someone runs it): its matrices are multiplied with
//!   the desktop's tint, per screen.
//!
//! - One program at a time: the first manager bound while none is counts; another is told `blocked` (version 2) and what it
//!   sets is ignored. When the one that counts goes, every screen is back to no tint.
//! - A commit sets every screen at once: the ones it named to their matrix, the others to none (identity).
//! - The hardware backend puts a screen's matrix, times the colour filter's (filter.rs), into its CRTC's own colour matrix (the
//!   `CTM` property, as `kms_ctm` encodes it) where the CRTC has one and the screen is drawn with OpenGL ES; elsewhere into its
//!   gamma table (udev.rs): each colour scaled by its row of the matrix (`channels`), exact for the diagonal matrices of a
//!   colour temperature. Either costs nothing to draw. Headless, the matrices are only kept, for `ctl ctm` and the tests.
//!
//! protocols/hyprland-ctm-control-v1.xml is hyprland-protocols' (BSD-3-Clause, its notice inside the file).
use crate::state::App;
use smithay::output::Output;
use std::sync::Mutex;
use wayland_server::backend::ClientId;
use wayland_server::{Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource, Weak};

#[allow(dead_code, non_camel_case_types, non_upper_case_globals, non_snake_case, unused_imports, missing_docs, clippy::all)]
pub mod proto {
    use wayland_server;
    use wayland_server::protocol::*;
    pub mod __interfaces {
        use wayland_server::protocol::__interfaces::*;
        wayland_scanner::generate_interfaces!("protocols/hyprland-ctm-control-v1.xml");
    }
    use self::__interfaces::*;
    wayland_scanner::generate_server_code!("protocols/hyprland-ctm-control-v1.xml");
}

use proto::hyprland_ctm_control_manager_v1::{self, HyprlandCtmControlManagerV1};

/// No tint.
pub const IDENTITY: [f64; 9] = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0];

/// The matrices in force, and the program that sets them.
#[derive(Default)]
pub struct Ctm {
    /// the manager whose matrices count
    active: Option<Weak<HyprlandCtmControlManagerV1>>,
    /// each tinted screen's matrix set through the protocol, by name (a screen not listed has none)
    pub current: Vec<(String, [f64; 9])>,
    /// the desktop's own tint for every screen (Night Light), set through the control socket
    pub own: Option<[f64; 9]>,
}

/// The product of two matrices (row by row).
pub fn times(a: &[f64; 9], b: &[f64; 9]) -> [f64; 9] {
    let mut m = [0.0; 9];
    for r in 0..3 {
        for c in 0..3 {
            m[r * 3 + c] = (0..3).map(|k| a[r * 3 + k] * b[k * 3 + c]).sum();
        }
    }
    m
}

/// `ctm set`'s nine numbers: each finite, from 0 to 1 (a gamma table cannot brighten).
pub fn parse_matrix(words: &[&str]) -> Result<[f64; 9], String> {
    if words.len() != 9 {
        return Err(format!("nine numbers, row by row (got {})", words.len()));
    }
    let mut m = [0.0; 9];
    for (i, w) in words.iter().enumerate() {
        let v: f64 = w.parse().map_err(|_| format!("{w}: not a number"))?;
        if !v.is_finite() || !(0.0..=1.0).contains(&v) {
            return Err(format!("{w}: from 0 to 1"));
        }
        m[i] = v;
    }
    Ok(m)
}

/// One manager's side: told it is blocked, and the matrices set since its last commit.
pub struct Pending {
    blocked: bool,
    set: Vec<(String, [f64; 9])>,
}

pub fn create_global(dh: &DisplayHandle) {
    dh.create_global::<App, HyprlandCtmControlManagerV1, ()>(2, ());
}

/// What each colour of a screen is scaled by (red, green, blue): its row of the matrix summed (so a grey stays the grey the
/// matrix makes of it), from 0 to 1 (a gamma table cannot brighten past full).
pub fn channels(m: &[f64; 9]) -> [f64; 3] {
    [0, 1, 2].map(|r| (m[r * 3] + m[r * 3 + 1] + m[r * 3 + 2]).clamp(0.0, 1.0))
}

/// A gamma table of `len` steps for one colour scaled by `factor` (a straight line from 0 to `factor` of full).
pub fn ramp(factor: f64, len: usize) -> Vec<u16> {
    let last = len.saturating_sub(1).max(1) as f64;
    (0..len).map(|i| ((i as f64 / last) * factor.clamp(0.0, 1.0) * 65535.0).round() as u16).collect()
}

/// A number as the kernel's colour matrix (struct drm_color_ctm) takes it: S31.32 sign-magnitude fixed point, not two's
/// complement: the top bit the sign, then the magnitude's 31 bits of whole number and 32 of fraction.
pub fn s31_32(v: f64) -> u64 {
    let magnitude = (v.abs().min(2147483647.0) * 4294967296.0).round() as u64;
    if v < 0.0 && magnitude != 0 {
        magnitude | 1 << 63
    } else {
        magnitude
    }
}

/// A matrix (row by row) as a CTM blob's nine numbers, row by row as the kernel reads them (out = M x in).
pub fn kms_ctm(m: &[f64; 9]) -> [u64; 9] {
    m.map(s31_32)
}

impl App {
    /// A screen's matrix now: a program's (through the protocol) times the desktop's own tint; identity when it has neither.
    pub fn ctm_of(&self, name: &str) -> [f64; 9] {
        let program = self.ctm.current.iter().find(|(n, _)| n == name).map(|(_, m)| *m).unwrap_or(IDENTITY);
        match self.ctm.own {
            Some(own) => times(&program, &own),
            None => program,
        }
    }

    /// The colour filter's matrix (filter.rs), None without one.
    pub fn filter_matrix(&self) -> Option<[f64; 9]> {
        crate::filter::matrix(self.filter)
    }

    /// The desktop's tint for every screen (`ctm set` / `ctm clear`); the same one again changes nothing.
    pub fn set_own_ctm(&mut self, m: Option<[f64; 9]>) {
        let m = m.filter(|m| *m != IDENTITY);
        if self.ctm.own != m {
            self.ctm.own = m;
            self.wake();
        }
    }

    /// Every screen's matrix (`ctm`): its name and the nine numbers, row by row.
    pub fn ctm_lines(&self) -> Vec<String> {
        self.space
            .outputs()
            .map(|o| {
                let m = self.ctm_of(&o.name());
                format!("{}\t{}", o.name(), m.iter().map(|v| format!("{v:.3}")).collect::<Vec<_>>().join(" "))
            })
            .collect()
    }

    fn set_ctm(&mut self, set: Vec<(String, [f64; 9])>) {
        self.ctm.current = set.into_iter().filter(|(_, m)| *m != IDENTITY).collect();
        self.wake();
    }
}

impl GlobalDispatch<HyprlandCtmControlManagerV1, ()> for App {
    /// Not for a sandboxed client (YGG-158).
    fn can_view(client: Client, _: &()) -> bool {
        crate::state::privileged(&client)
    }

    fn bind(app: &mut App, _: &DisplayHandle, _: &Client, res: New<HyprlandCtmControlManagerV1>, _: &(), init: &mut DataInit<'_, App>) {
        let blocked = app.ctm.active.as_ref().is_some_and(|w| w.upgrade().is_ok());
        let m = init.init(res, Mutex::new(Pending { blocked, set: vec![] }));
        if !blocked {
            app.ctm.active = Some(m.downgrade());
        } else if m.version() >= 2 {
            m.blocked();
        }
    }
}

impl Dispatch<HyprlandCtmControlManagerV1, Mutex<Pending>> for App {
    fn request(
        app: &mut App,
        _: &Client,
        res: &HyprlandCtmControlManagerV1,
        request: hyprland_ctm_control_manager_v1::Request,
        data: &Mutex<Pending>,
        _: &DisplayHandle,
        _: &mut DataInit<'_, App>,
    ) {
        use hyprland_ctm_control_manager_v1::{Error, Request};
        match request {
            Request::SetCtmForOutput { output, mat0, mat1, mat2, mat3, mat4, mat5, mat6, mat7, mat8 } => {
                let m = [mat0, mat1, mat2, mat3, mat4, mat5, mat6, mat7, mat8];
                if m.iter().any(|v| !v.is_finite() || *v < 0.0) {
                    res.post_error(Error::InvalidMatrix, "the values are from 0 up");
                    return;
                }
                let Some(o) = Output::from_resource(&output) else { return };
                let mut p = data.lock().unwrap();
                if !p.blocked {
                    p.set.retain(|(n, _)| *n != o.name());
                    p.set.push((o.name(), m));
                }
            }
            Request::Commit => {
                let set = {
                    let mut p = data.lock().unwrap();
                    if p.blocked {
                        return;
                    }
                    std::mem::take(&mut p.set)
                };
                app.set_ctm(set);
            }
            Request::Destroy => {}
        }
    }

    fn destroyed(app: &mut App, _: ClientId, res: &HyprlandCtmControlManagerV1, _: &Mutex<Pending>) {
        if app.ctm.active.as_ref().is_some_and(|w| w.id() == res.id()) {
            app.ctm.active = None;
            app.set_ctm(vec![]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_desktops_tint_is_nine_numbers_and_multiplies_a_programs() {
        assert_eq!(parse_matrix(&["1", "0", "0", "0", "0.8", "0", "0", "0", "0.5"]), Ok([1.0, 0.0, 0.0, 0.0, 0.8, 0.0, 0.0, 0.0, 0.5]));
        assert!(parse_matrix(&["1"; 8]).is_err());
        assert!(parse_matrix(&["1", "0", "0", "0", "1.5", "0", "0", "0", "1"]).is_err(), "no brighter than full");
        assert!(parse_matrix(&["1", "0", "0", "0", "NaN", "0", "0", "0", "1"]).is_err());
        let warm = [1.0, 0.0, 0.0, 0.0, 0.8, 0.0, 0.0, 0.0, 0.5];
        assert_eq!(times(&IDENTITY, &warm), warm);
        assert_eq!(channels(&times(&warm, &warm)), [1.0, 0.6400000000000001, 0.25]);
    }

    #[test]
    fn a_tint_becomes_a_gamma_table_for_each_colour() {
        // hyprsunset's matrix for a warm temperature: a diagonal one
        assert_eq!(channels(&[1.0, 0.0, 0.0, 0.0, 0.8, 0.0, 0.0, 0.0, 0.55]), [1.0, 0.8, 0.55]);
        assert_eq!(channels(&IDENTITY), [1.0, 1.0, 1.0]);
        // more than full is full; a row's sum is what a grey gets
        assert_eq!(channels(&[2.0, 0.0, 0.0, 0.1, 0.2, 0.3, 0.0, 0.0, 0.0]), [1.0, 0.6000000000000001, 0.0]);
        let r = ramp(0.5, 256);
        assert_eq!((r.len(), r[0], r[255]), (256, 0, 32768));
        assert!(r.windows(2).all(|w| w[0] <= w[1]), "never darker for a brighter input");
        assert_eq!(*ramp(1.0, 1024).last().unwrap(), 65535);
        // no tint is a straight table, each step its own value: what a CRTC gets back when the session ends (udev.rs: untint)
        assert!(ramp(1.0, 256).iter().enumerate().all(|(i, v)| usize::from(*v) == i * 257));
    }

    #[test]
    fn a_colour_matrix_goes_to_the_kernel_in_s31_32_sign_magnitude() {
        const ONE: u64 = 1 << 32;
        const MINUS: u64 = 1 << 63;
        assert_eq!(s31_32(1.0), ONE);
        assert_eq!(s31_32(0.5), 1 << 31);
        assert_eq!(s31_32(0.0), 0);
        assert_eq!(s31_32(-0.0), 0, "no negative zero");
        // the sign is the top bit and the magnitude stays as it is: not two's complement
        assert_eq!(s31_32(-1.0), MINUS | ONE);
        assert_eq!(s31_32(-0.25), MINUS | 1 << 30);
        assert_ne!(s31_32(-1.0), (-(ONE as i64)) as u64);
        // whole numbers above 1 and fractions to 2^-32 (the tritanopia filter has 3.36)
        assert_eq!(s31_32(3.0), 3 * ONE);
        let v = 3.36558;
        let back = (s31_32(v) as f64) / ONE as f64;
        assert!((back - v).abs() <= 0.5 / ONE as f64, "{back}");
        let back = -((s31_32(-v) & !MINUS) as f64) / ONE as f64;
        assert!((back + v).abs() <= 0.5 / ONE as f64);
        // the largest magnitude there is, never spilling into the sign
        assert_eq!(s31_32(1e12) & MINUS, 0);
        assert_eq!(kms_ctm(&IDENTITY), [ONE, 0, 0, 0, ONE, 0, 0, 0, ONE]);
        assert_eq!(kms_ctm(&[0.0, -0.5, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 2.0])[1], MINUS | 1 << 31, "row by row");
    }
}

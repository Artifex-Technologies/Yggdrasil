//! How many points of its own a screen has, whatever its scale.

use wayland_client::protocol::wl_output;
use wayland_client::WEnum;

/// A screen's own points, as wl_output tells them. At a scale the compositor enlarges to them what is drawn here.
#[derive(Default)]
pub struct Real {
    size: (u32, u32),
    /// It stands on its side.
    turned: bool,
}

impl Real {
    pub fn hear(&mut self, e: &wl_output::Event) {
        match e {
            wl_output::Event::Geometry { transform: WEnum::Value(t), .. } => self.turned = *t as u32 % 2 == 1,
            wl_output::Event::Mode { flags: WEnum::Value(f), width, height, .. } if f.contains(wl_output::Mode::Current) => {
                self.size = ((*width).max(0) as u32, (*height).max(0) as u32);
            }
            _ => {}
        }
    }

    /// For a picture drawn as large as this, which is all there is while the screen has said nothing.
    pub fn points(&self, drawn: (u32, u32)) -> (u32, u32) {
        match self.size {
            (0, _) | (_, 0) => drawn,
            (w, h) if self.turned => (h, w),
            size => size,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_screens_own_points_are_what_it_says_the_way_it_stands() {
        use wl_output::{Event, Mode, Subpixel, Transform};
        let mut real = Real::default();
        assert_eq!(real.points((1707, 960)), (1707, 960), "nothing said yet");
        let mode = |flags, width, height| Event::Mode { flags: WEnum::Value(flags), width, height, refresh: 60_000 };
        real.hear(&mode(Mode::Current, 2560, 1440));
        real.hear(&mode(Mode::Preferred, 800, 600));
        assert_eq!(real.points((1707, 960)), (2560, 1440));
        real.hear(&Event::Geometry {
            x: 0,
            y: 0,
            physical_width: 0,
            physical_height: 0,
            subpixel: WEnum::Value(Subpixel::Unknown),
            make: String::new(),
            model: String::new(),
            transform: WEnum::Value(Transform::_270),
        });
        assert_eq!(real.points((960, 1707)), (1440, 2560));
    }
}

//! A picture's day on a screen: laid there as the still picture is (`yggdrasil_conf::wallfacts::Place`), and the moment whose light
//! it shows. The panel, the lock screen and Settings all come here, so that they show the same.

use crate::file::Day;
use crate::picture::{Look, Phase, View};
use crate::place::{self, Files};
use crate::sky::{self, Daylight, Place as Spot};
use yggdrasil_conf::scaler::{self, Picture};
use yggdrasil_conf::wallfacts::Place;
use yggdrasil_conf::wallpapers::Light;

/// What a picture's light depends on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Moment {
    /// Seconds since 1970.
    pub time: i64,
    pub place: Spot,
    /// How far the clock is ahead of UTC.
    pub hours: f64,
}

impl Moment {
    /// The computer's own clock, time zone and place. Nobody is asked over a network.
    pub fn now() -> Moment {
        let time = Moment::clock();
        extern "C" {
            // (not in the libc crate; it takes up a changed /etc/localtime, which localtime_r need not)
            fn tzset();
        }
        // SAFETY: localtime_r fills a struct of its own from a number of its own
        let ahead = unsafe {
            let mut tm: libc::tm = std::mem::zeroed();
            tzset();
            libc::localtime_r(&time, &mut tm);
            tm.tm_gmtoff
        };
        let hours = ahead as f64 / 3600.0;
        Moment { time, place: place::find(&Files::system(), hours).0, hours }
    }

    /// Only the time, in seconds since 1970.
    pub fn clock() -> i64 {
        // only in debug builds, as tests run them: no installed program looks for the variable
        #[cfg(debug_assertions)]
        if let Some(file) = std::env::var_os("YGGDRASIL_TEST_TIME") {
            if let Some(time) = std::fs::read_to_string(file).ok().and_then(|t| t.trim().parse().ok()) {
                return time;
            }
        }
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |t| t.as_secs() as i64)
    }

    /// Whether the sun is up, and when that is to be looked at again: at the next sunrise or sunset, or after two days in which there
    /// is none.
    pub fn sun(&self) -> (bool, i64) {
        let last = self.time.saturating_add(2 * 86_400);
        let Daylight { rise, set } = sky::daylight(self.time, last, self.place);
        (sky::sun(self.time, self.place).height >= sky::EDGE, rise.into_iter().chain(set).min().unwrap_or(last))
    }

    /// Whether a picture made for this moment, which looks different from `again` on (`Day::next`), is out of date: also when the
    /// clock was set back, and in another place or time zone.
    pub fn is_past(&self, again: i64, now: &Moment) -> bool {
        now.time >= again || now.time < self.time || (now.place, now.hours) != (self.place, self.hours)
    }
}

impl Day {
    /// What there is to see in the light that a person chose, at this moment, and when that looks different; None: never.
    pub fn lit(&self, light: Light, at: &Moment) -> (Look, Option<i64>) {
        let phase = match light {
            Light::Follows => return (self.look(at.time, at.place, at.hours), Some(self.next(at.time, at.place, at.hours))),
            Light::Sunrise => Phase::Sunrise,
            Light::Day => Phase::Day,
            Light::Sunset => Phase::Sunset,
            Light::Night => Phase::Night,
        };
        (self.still(phase), None)
    }

    /// Fills `out`, `w` x `h` points of blue, green, red and alpha, with the picture as it lies at `place`, as `scaler::cover` does
    /// with the still one. False when `stop` said so before it was done.
    pub fn cover(&self, look: &Look, place: &Place, out: &mut [u8], w: usize, h: usize, stop: impl Fn() -> bool) -> bool {
        let (pw, ph) = self.size();
        // each point a whole number of the screen's, from a whole one on: nothing in between has to be made
        let (scale, left, top) = (place.q as usize, place.left as usize / 2, place.top as usize / 2);
        if place.points && place.n == 1 && left + w <= pw * scale && top + h <= ph * scale {
            return self.paint(look, &View::new(scale, left, top, w, h), out).is_ok();
        }
        let mut small = vec![0; pw * ph * 4];
        if self.paint(look, &View::new(1, 0, 0, pw, ph), &mut small).is_err() {
            return false;
        }
        // (the scaler reads red first)
        small.as_chunks_mut::<4>().0.iter_mut().for_each(|point| point.swap(0, 2));
        scaler::cover(&Picture { w: pw, h: ph, alpha: true, data: small }, place, out, w, h, stop)
    }
}

//! The start button's own picture (Settings > Appearance > the bar's page). `start-picture` (packages/settings-helpers) checks the
//! chosen file and writes it here as a small PNG; the panel shows that one, and without it the operating system's logo.

use std::path::PathBuf;

/// The file's name in the settings folder, which the panel watches.
pub const NAME: &str = "start-button.png";

/// It is square and at most so many pixels wide: the largest start button (22 points) at a scale of 5.
pub const SIDE: u32 = 128;

pub fn path() -> PathBuf {
    crate::dirs::config().join(NAME)
}

/// Whether a file that is there is one the helper wrote: a PNG, square, and not larger than that.
pub fn is_ours(data: &[u8]) -> bool {
    let side = |at: usize| data.get(at..at + 4).and_then(|b| b.try_into().ok()).map(u32::from_be_bytes);
    data.starts_with(b"\x89PNG\r\n\x1a\n")
        && data.get(12..16) == Some(b"IHDR")
        && side(16) == side(20)
        && side(16).is_some_and(|s| (1..=SIDE).contains(&s))
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_a_small_square_png_is_ours() {
        let png = |w: u32, h: u32| [b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR", &w.to_be_bytes()[..], &h.to_be_bytes()].concat();
        assert!(super::is_ours(&png(128, 128)) && super::is_ours(&png(16, 16)));
        for bad in [png(129, 129), png(64, 63), png(0, 0), png(u32::MAX, u32::MAX), b"<svg/>".to_vec(), vec![], png(16, 16)[..20].to_vec()]
        {
            assert!(!super::is_ours(&bad), "{bad:?}");
        }
    }
}

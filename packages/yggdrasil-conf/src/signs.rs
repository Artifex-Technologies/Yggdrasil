//! The signs on the bar: what a person must see while it goes on. They are fixed here, by the id of the integration file that feeds
//! them (docs/INTEGRATIONS.md, "The screen sharing item"), so no add-on can make itself one, and no setting switches one off:
//! `bar-hidden`, which any program can write, does not count for them, and Settings has no switch for them.

pub struct Sign {
    /// The name of its integration file, without `.conf`.
    pub id: &'static str,
    /// Its icon, which the panel draws itself: an icon pack cannot leave it empty.
    pub icon: &'static str,
    /// What it says when its program gives it no text.
    pub word: &'static str,
}

pub const SIGNS: &[Sign] = &[Sign { id: "screen-sharing", icon: "screen-shared-symbolic", word: "Sharing" }];

/// The sign that the integration with this id feeds.
pub fn of(id: &str) -> Option<&'static Sign> {
    SIGNS.iter().find(|s| s.id == id)
}

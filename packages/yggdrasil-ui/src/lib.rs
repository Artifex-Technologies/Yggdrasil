//! The shared look of Yggdrasil's own apps, so Minos, Settings and whatever comes next match:
//! the palette and egui theme (`theme`), the system font (`fonts`) and the self-drawn title bar with the window buttons
//! (`chrome`: traffic lights, or Windows 11's in the Windows-style layout), and one window per app that its own command
//! toggles (`single`). Also what every app that shows names or files shares for privacy: the look-alike check of names
//! (`lookalike`, the same file as Heimdall's) and the privacy pack's switches (`privacy_prefs`). And drag and drop with other
//! programs on Wayland (`dnd`), which winit lacks, and small shared controls (`widgets`: the on/off switch, and the desktop
//! layout choice with a picture of each), and a line of text that scrolls when it does not fit (`marquee`, the
//! player's title), and a window's size at every text size (`winsize`). And the ring around what has the keyboard, with the page
//! that follows it (`focus`).

pub mod chrome;
pub mod contained;
pub mod dnd;
pub mod focus;
pub mod fonts;
pub mod lookalike;
pub mod marquee;
pub mod privacy_prefs;
pub mod single;
pub mod sysicon;
pub mod table;
#[cfg(feature = "testing")]
pub mod testing;
pub mod theme;
pub mod touchmove;
pub mod widgets;
pub mod winsize;

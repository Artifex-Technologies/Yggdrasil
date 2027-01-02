//! The session's start (yggdrasil-compositor-session), Safe Mode (yggdrasil-safe) and the session's small programs (the
//! magnifier, the screen reader switch), each a bin. What they share is in `run`.

pub mod gamestats;
pub mod known_good;
pub mod netdisk;
pub mod own_session;
pub mod run;
pub mod safe;
pub mod screen_reader;
pub mod zoom;

//! Yggdrasil's picture viewer: its window (`window`, `draw`), reading a picture (`reader` starts the process that does it, `seal` locks that in,
//! `decode` is what it does), the pictures of a folder (`folder`), and where a picture is in the window (`view`).

pub mod decode;
pub mod draw;
pub mod folder;
pub mod picker;
pub mod reader;
pub mod seal;
pub mod view;
pub mod window;

//! Yggdrasil's picture viewer: its window (`window`, `draw`), reading a picture (`reader` starts the process that does it, `seal` locks that in,
//! `decode` is what it does), the pictures of a folder (`folder`), where a picture is in the window (`view`), the words
//! in it (`text`), and the picture as a new file of another kind (`save`).

pub mod decode;
pub mod draw;
pub mod folder;
pub mod picker;
pub mod reader;
pub mod save;
pub mod seal;
pub mod text;
pub mod view;
pub mod window;

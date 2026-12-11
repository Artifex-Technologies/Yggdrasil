//! Sarina's own window on Yggdrasil, without the window: the wire of Sarina's local interface (`proto`, the only place
//! that knows its field names), the link to the host on its socket (`client`), what the window shows and the requests
//! that keep it current (`model`), an approval card's text with nothing hidden in it (`visible`), and a stand-in host
//! that plays scripted runs for the tests and `--demo` (`standin`).

pub mod client;
pub mod model;
pub mod proto;
#[cfg(feature = "demo")]
pub mod standin;
pub mod visible;

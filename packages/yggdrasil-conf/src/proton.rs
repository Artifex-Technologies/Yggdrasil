//! Proton's programs as the desktop knows them.

/// The menu entries of the Proton VPN app: the packages' and the Flatpak's.
pub const VPN_APPS: [&str; 2] = ["proton.vpn.app.gtk", "com.protonvpn.www"];

/// Proton VPN's state on the bar, in the list of what is hidden there (bar_hidden.rs).
pub const VPN_ITEM: &str = "proton-vpn";

//! Proton VPN's state on the bar, when its app is installed: connected or not, and the country of its server. It is read from what
//! NetworkManager has (status.rs, on its signals), never from the app's files or the keyring.
//!
//! NetworkManager calls a WireGuard connection "activated" before the server has answered at all, and leaves it so while the computer
//! sleeps. So its word alone is not enough: the tunnel must have received something since there was a doubt. The kernel counts only
//! what passed WireGuard's check, so what was received is from the server. Proton's kill switch is a connection of its own (type
//! `dummy`, pvpn-killswitch) and never counts as one.

use std::path::Path;

use crate::shell::Model;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Vpn {
    #[default]
    Off,
    /// It is being connected, or whether its server still answers is not known (the computer woke up, the network was gone).
    Wait,
    /// With the server's country, if its name says it for certain.
    On(Option<Country>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Country {
    pub code: &'static str,
    pub name: &'static str,
}

impl Vpn {
    pub fn icon(self) -> &'static str {
        match self {
            Vpn::On(_) => "network-vpn-symbolic",
            Vpn::Off | Vpn::Wait => "network-vpn-disconnected-symbolic",
        }
    }

    /// The text beside the icon: the country's two letters.
    pub fn short(self) -> &'static str {
        match self {
            Vpn::On(Some(c)) => c.code,
            _ => "",
        }
    }

    /// For the card under the pointer, the arrow's list and a screen reader.
    pub fn words(self) -> String {
        match self {
            Vpn::Off => "Proton VPN, not connected".into(),
            Vpn::Wait => "Proton VPN, waiting for its server".into(),
            Vpn::On(None) => "Proton VPN, connected".into(),
            Vpn::On(Some(c)) => format!("Proton VPN, connected, {}", c.name),
        }
    }
}

/// What the bar shows: nothing without the app, or when Settings hides it. The app's own tray icon is heard too, but only when it says
/// that there is no connection: the app knows when a server refuses it, NetworkManager does not.
pub fn shown(m: &Model) -> Option<Vpn> {
    let says = |state: &str| {
        m.tray.iter().any(|t| ["proton.vpn.app.gtk", "proton-vpn-app"].contains(&t.id.as_str()) && t.icon_name.contains(state))
    };
    m.proton_vpn.then(|| match m.status.vpn {
        Vpn::On(_) if says("state-error") => Vpn::Off,
        Vpn::On(_) if says("state-disconnected") => Vpn::Wait,
        vpn => vpn,
    })
}

/// Whether the bar has it: the app is installed and not hidden in Settings.
pub fn wanted(apps: &[crate::apps::App], hidden: &[String]) -> bool {
    use yggdrasil_conf::proton::{VPN_APPS, VPN_ITEM};
    apps.iter().any(|a| VPN_APPS.contains(&a.id.as_str())) && !hidden.iter().any(|h| h == VPN_ITEM)
}

/// The country a server's name says for certain: "CH#12", "US-NY#3" (a state), "JP-FREE#1", "CH#18-TOR", and "CH-US#1" (Secure Core:
/// in through Switzerland, Iceland or Sweden, out in the second country, which counts). None for every other name.
pub fn country(server: &str) -> Option<Country> {
    let (place, number) = server.split_once('#')?;
    let number = number.strip_suffix("-TOR").unwrap_or(number);
    if number.is_empty() || !number.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let first = known(place.split('-').next()?)?;
    match place.split_once('-').map(|(_, second)| second) {
        None | Some("FREE" | "TOR") => Some(first),
        Some(state) if first.code == "US" && state.len() == 2 => Some(first),
        Some(second) if ["CH", "IS", "SE"].contains(&first.code) => known(second),
        Some(_) => None,
    }
}

/// assets/countries.txt: ISO 3166's codes and the countries' usual names (from tzdata's iso3166.tab), and UK as Proton writes it.
fn known(code: &str) -> Option<Country> {
    include_str!("../assets/countries.txt").lines().filter_map(|l| l.split_once('\t')).find(|(c, _)| *c == code).map(Country::from)
}

impl From<(&'static str, &'static str)> for Country {
    fn from((code, name): (&'static str, &'static str)) -> Country {
        Country { code, name }
    }
}

/// The app's connection as NetworkManager has it.
#[derive(Clone, Debug, PartialEq)]
pub struct Link {
    uuid: String,
    server: String,
    activated: bool,
    wireguard: bool,
}

/// The fields `link` is read from: `nmcli -t -f FIELDS connection show --active`.
pub const FIELDS: &str = "TYPE,STATE,UUID,NAME";

/// The app's connection among the active ones. Its name is "ProtonVPN " and the server's. While one server takes over from another
/// both are there: the one that is up counts.
pub fn link(active: &str) -> Option<Link> {
    let links = active.lines().filter_map(|l| {
        let mut part = l.splitn(4, ':');
        let (kind, state, uuid, name) = (part.next()?, part.next()?, part.next()?, part.next()?);
        let server = name.strip_prefix("ProtonVPN ")?.to_string();
        let wireguard = kind == "wireguard";
        (wireguard || kind == "vpn").then(|| Link { uuid: uuid.into(), server, activated: state == "activated", wireguard })
    });
    links.max_by_key(|l| l.activated)
}

const TUNNEL: &str = "proton0";

/// Whether any tunnel is there that the app's connection could be (`sys`: /sys). Without one NetworkManager is not asked.
pub fn tunnel_there(sys: &Path) -> bool {
    let tunnel = |d: std::fs::DirEntry| d.file_name() == TUNNEL || d.path().join("tun_flags").exists();
    std::fs::read_dir(sys.join("class/net")).into_iter().flatten().flatten().any(tunnel)
}

/// What the app's tunnel has received so far, in bytes. None: there is none (OpenVPN's has another name).
pub fn received(sys: &Path) -> Option<u64> {
    std::fs::read_to_string(sys.join("class/net").join(TUNNEL).join("statistics/rx_bytes")).ok()?.trim().parse().ok()
}

/// Follows one connection: whether its server has answered since the last doubt.
#[derive(Debug, Default)]
pub struct Follow {
    uuid: String,
    /// What the tunnel had received when the doubt began; once its server has answered, at the last look.
    had: u64,
    answered: bool,
}

impl Follow {
    /// The state now. `doubt`: the network or the computer's sleep came between since the last time, or there is no network.
    pub fn state(&mut self, link: Option<&Link>, received: Option<u64>, doubt: bool) -> Vpn {
        let Some(link) = link else {
            // (if the connection is there after all, what its tunnel has now says nothing)
            *self = Follow { had: received.unwrap_or(0), ..Follow::default() };
            return Vpn::Off;
        };
        if self.uuid != link.uuid {
            let had = if self.uuid.is_empty() { self.had } else { 0 };
            *self = Follow { uuid: link.uuid.clone(), had, answered: false };
        }
        if doubt {
            (self.had, self.answered) = (received.unwrap_or(self.had), false);
            return Vpn::Wait;
        }
        // a tunnel that was made anew counts from nothing
        if received.is_some_and(|now| now < self.had) {
            (self.had, self.answered) = (0, false);
        }
        // (OpenVPN is up only once its server has answered, and goes down with the network under it)
        let answers = received.map_or(!link.wireguard, |now| now > self.had);
        self.answered = link.activated && (self.answered || answers);
        if self.answered {
            self.had = received.unwrap_or(self.had);
            Vpn::On(country(&link.server))
        } else {
            Vpn::Wait
        }
    }

    /// Whether only the server's answer is missing: nothing tells of it, so it is looked for. (OpenVPN needs one more look after a
    /// doubt, without one.)
    pub fn awaits(&self, link: Option<&Link>, received: Option<u64>) -> bool {
        link.is_some_and(|l| l.activated && (received.is_some() || !l.wireguard)) && !self.answered
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn code(server: &str) -> Option<&'static str> {
        country(server).map(|c| c.code)
    }

    #[test]
    fn a_country_only_where_the_servers_name_says_it_for_certain() {
        for (server, want) in [
            ("CH#12", "CH"),
            ("US-NY#12", "US"),
            ("US-CA#3", "US"), // California
            ("US-DE#3", "US"), // Delaware
            ("UK#7", "UK"),
            ("JP-FREE#1", "JP"),
            ("CH-FREE#1", "CH"),
            ("CH#18-TOR", "CH"),
            // Secure Core: where it comes out
            ("CH-US#1", "US"),
            ("IS-DE#1", "DE"),
            ("SE-UK#2", "UK"),
        ] {
            assert_eq!(code(server), Some(want), "{server}");
        }
        for server in [
            "",
            "Connection",
            "CH",
            "CH#",
            "ch#1",
            "CH#1a",
            "CH 1",
            "XX#1",
            "CH-XX#1",
            "DE-FR#1",
            "CK-SERVER#1",
            "Home",
            "My CH#1",
            "CH-US-NY#1",
            "#1",
            "US-NYC#1",
        ] {
            assert_eq!(code(server), None, "{server:?}");
        }
        assert_eq!(country("UK#1").unwrap().name, "United Kingdom");
        assert_eq!(country("KR#1").unwrap().name, "South Korea");
    }

    const WIREGUARD: &str = "802-11-wireless:activated:w1:Home\nwireguard:activated:p1:ProtonVPN CH-US#1\n";

    #[test]
    fn only_the_apps_own_connection_is_one() {
        let of = |t: &str| link(t).map(|l| (l.server, l.activated, l.wireguard));
        assert_eq!(of(WIREGUARD), Some(("CH-US#1".into(), true, true)));
        assert_eq!(of("vpn:activating:p1:ProtonVPN UK#7\n"), Some(("UK#7".into(), false, false)));
        // the kill switch alone, in all its forms, and other VPNs
        let kill = ["pvpn-killswitch", "pvpn-killswitch-perm", "pvpn-killswitch-ipv6", "pvpn-routed-killswitch", "ProtonVPN CH#1"];
        for name in kill {
            assert_eq!(of(&format!("dummy:activated:k1:{name}\n")), None, "{name}");
        }
        assert_eq!(of("vpn:activated:o1:Office\nwireguard:activated:o2:wg0\nwireguard:activated:o3:Not ProtonVPN CH#1\n"), None);
        assert_eq!(of("loopback:activated:l:lo\n\nnonsense\n"), None);
        // another server takes over
        let two = "wireguard:deactivating:p1:ProtonVPN CH#1\nwireguard:activated:p2:ProtonVPN JP#2\n";
        assert_eq!(of(two).unwrap().0, "JP#2");
    }

    /// What must never be said: connected, when it is not.
    #[test]
    fn it_is_connected_once_its_server_has_answered_since_the_last_doubt() {
        let ch = Vpn::On(country("CH-US#1"));
        let up = link(WIREGUARD);
        let coming = link("wireguard:activating:p1:ProtonVPN CH-US#1\n");
        let mut f = Follow::default();
        let mut state = |l: &Option<Link>, received, doubt| f.state(l.as_ref(), received, doubt);
        assert_eq!(state(&None, None, false), Vpn::Off);
        assert_eq!(state(&coming, None, false), Vpn::Wait, "it is being connected");
        assert_eq!(state(&coming, Some(92), false), Vpn::Wait);
        assert_eq!(state(&up, Some(0), false), Vpn::Wait, "NetworkManager says so, the server has not answered");
        assert_eq!(state(&up, Some(92), false), ch);
        assert_eq!(state(&up, Some(92), false), ch, "nothing new is no doubt");
        // it slept: what was received before counts no more
        assert_eq!(state(&up, Some(5000), true), Vpn::Wait);
        assert_eq!(state(&up, Some(5000), false), Vpn::Wait);
        assert_eq!(state(&up, Some(5092), false), ch);
        assert_eq!(state(&up, None, false), ch, "the count could not be read just now");
        // another server: its tunnel counts from nothing
        let other = link("wireguard:activated:p2:ProtonVPN JP-FREE#2\n");
        assert_eq!(state(&other, Some(0), false), Vpn::Wait);
        assert_eq!(state(&other, Some(92), false), Vpn::On(country("JP#1")));
        assert_eq!(state(&None, None, false), Vpn::Off);
        // one that was there when the panel started: what it received then says nothing
        assert_eq!(state(&up, Some(7000), true), Vpn::Wait);
        assert_eq!(state(&up, Some(7000), false), Vpn::Wait);
        // the same connection once more, with a new tunnel
        assert_eq!(state(&coming, Some(0), false), Vpn::Wait);
        assert_eq!(state(&up, Some(92), false), ch);
        // and so quickly that NetworkManager was not read in between
        assert_eq!(state(&up, Some(0), false), Vpn::Wait, "a new tunnel");
        assert_eq!(state(&up, Some(92), false), ch);
    }

    /// A reading that fails in between is no answer of the server.
    #[test]
    fn a_reading_that_fails_does_not_make_it_connected() {
        let (up, on) = (link(WIREGUARD), Vpn::On(country("CH-US#1")));
        let mut f = Follow::default();
        assert_eq!(f.state(up.as_ref(), Some(5000), true), Vpn::Wait);
        assert_eq!(f.state(up.as_ref(), None, false), Vpn::Wait, "no count");
        assert_eq!(f.state(up.as_ref(), Some(5000), false), Vpn::Wait);
        assert_eq!(f.state(None, Some(5000), false), Vpn::Off, "no connection heard of");
        assert_eq!(f.state(up.as_ref(), Some(5000), false), Vpn::Wait);
        assert_eq!(f.state(up.as_ref(), Some(5092), false), on);
    }

    #[test]
    fn openvpn_is_up_when_networkmanager_says_so_and_a_wireguard_without_the_apps_tunnel_is_not() {
        // while the answer of a WireGuard is missing, and only then, it is looked for
        let (mut f, up) = (Follow::default(), link(WIREGUARD));
        for (received, missing) in [(0, true), (92, false), (92, false)] {
            f.state(up.as_ref(), Some(received), false);
            assert_eq!(f.awaits(up.as_ref(), Some(received)), missing, "{received}");
        }
        let openvpn = link("vpn:activated:p1:ProtonVPN US-NY#12\n");
        let mut f = Follow::default();
        assert_eq!(f.state(openvpn.as_ref(), None, false), Vpn::On(country("US#1")));
        assert_eq!(f.state(openvpn.as_ref(), None, true), Vpn::Wait, "no network");
        assert!(f.awaits(openvpn.as_ref(), None), "one more look, without the doubt");
        assert_eq!(f.state(openvpn.as_ref(), None, false), Vpn::On(country("US#1")));
        assert!(!f.awaits(openvpn.as_ref(), None), "nothing to look for");
        assert_eq!(f.state(link("vpn:activating:p1:ProtonVPN US-NY#12\n").as_ref(), None, false), Vpn::Wait);
        let mut f = Follow::default();
        assert_eq!(f.state(up.as_ref(), None, false), Vpn::Wait);
        assert!(!f.awaits(up.as_ref(), None), "no tunnel to look at");
    }

    fn with_tray(vpn: Vpn, id: &str, icon: &str) -> Model {
        let mut m = crate::pills::tests::model(Default::default(), vec![], 1);
        m.status.vpn = vpn;
        (m.tray[0].id, m.tray[0].icon_name) = (id.into(), icon.into());
        m
    }

    #[test]
    fn the_apps_tray_icon_can_only_take_it_back() {
        let on = Vpn::On(country("CH#1"));
        for id in ["proton.vpn.app.gtk", "proton-vpn-app"] {
            let says = |vpn, state: &str| shown(&with_tray(vpn, id, &format!("/app/assets/icons/state-{state}.svg"))).unwrap();
            assert_eq!(says(on, "connected"), on);
            assert_eq!(says(on, "disconnected"), Vpn::Wait);
            assert_eq!(says(on, "error"), Vpn::Off);
            assert_eq!(says(Vpn::Wait, "connected"), Vpn::Wait);
            assert_eq!(says(Vpn::Off, "connected"), Vpn::Off);
        }
        assert_eq!(shown(&with_tray(on, "other", "state-error.svg")), Some(on), "another app's icon");
        assert_eq!(shown(&with_tray(on, "proton.vpn.app.gtk", "proton-vpn-sign")), Some(on), "one that says nothing");
    }

    #[test]
    fn it_is_wanted_with_the_app_unless_settings_hides_it() {
        let app = |id: &str| vec![crate::apps::App { id: id.into(), ..Default::default() }];
        assert!(wanted(&app("proton.vpn.app.gtk"), &[]) && wanted(&app("com.protonvpn.www"), &["weather".into()]));
        assert!(!wanted(&app("me.proton.Mail"), &[]) && !wanted(&[], &[]));
        assert!(!wanted(&app("proton.vpn.app.gtk"), &["proton-vpn".into()]));
    }
}

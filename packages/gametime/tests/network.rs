//! Waiting for a better network, with the real program in a box of its own (bwrap): its own network with a made-up Wi-Fi
//! interface and VPN, Heimdall's state written by hand, and a stand-in for systemctl that writes down what was started.

use std::process::Command;

/// The box's `step`s say what happened; the assertions are below, on what they printed.
const SCRIPT: &str = r#"
set -u
G=$1
U=clamav-freshclam-once.service
mkdir -p /run/heimdall-wifi-guard /run/bin /etc/yggdrasil
printf '#!/bin/sh\necho "started $*" >> /run/started\n' > /run/bin/systemctl
chmod +x /run/bin/systemctl
PATH=/run/bin:$PATH
state() { printf '{"wifi": "x", "iface": "wlan0", "level": "%s", "protections": {"vpn": %s}}' "$1" "$2" > /run/heimdall-wifi-guard/state.json; }
ask() { "$G" no-game --network "$U" > /run/said 2>&1; echo "$1: $?"; }
ip link add wlan0 type dummy && ip addr add 198.51.100.5/24 dev wlan0 && ip link set wlan0 up || exit 7
ip route add default via 198.51.100.1 dev wlan0 || exit 7

ask "no Heimdall"
state home false; ask "home"
state trusted false; ask "trusted"
state untrusted true; ask "Heimdall's VPN"
state untrusted false; ask "untrusted"; cat /run/said
"$G" no-game "$U" > /dev/null; echo "a chore that does not download: $?"
"$G" status | sed 's/^/status: /'
"$G" catch-up --system; echo "started: $(cat /run/started 2>/dev/null)"

# another VPN: traffic leaves through its own interface
ip link add wg0 type dummy && ip addr add 10.2.0.2/32 dev wg0 && ip link set wg0 up
ip route add 0.0.0.0/1 dev wg0; ip route add 128.0.0.0/1 dev wg0
ask "a VPN by its route"
ip link del wg0
ask "the VPN gone"
state home false
"$G" catch-up --system > /dev/null; echo "started: $(cat /run/started)"
ask "home again"
ls /var/lib/yggdrasil-gametime/since | wc -l

# a day on such networks
state untrusted false
rm /run/started
ask "untrusted"
touch -d '23 hours ago' /var/lib/yggdrasil-gametime/since/$U
"$G" catch-up --system; ask "after 23 hours"
touch -d '25 hours ago' /var/lib/yggdrasil-gametime/since/$U
"$G" catch-up --system > /dev/null; echo "started: $(cat /run/started)"
ask "after 25 hours"
ask "the next time"

printf '# mine\ngames = heroic\n' > /etc/yggdrasil/gametime.conf
"$G" network run; echo "network run: $?"; ask "switched off"
cat /etc/yggdrasil/gametime.conf; stat -c %a /etc/yggdrasil/gametime.conf
"$G" network wait; echo "network wait: $?"; ask "switched on"
cat /etc/yggdrasil/gametime.conf; ls -A /etc/yggdrasil
"$G" network maybe 2> /dev/null; echo "network maybe: $?"
"#;

const EXPECTED: &str = "\
no Heimdall: 0
home: 0
trusted: 0
Heimdall's VPN: 0
untrusted: 100
clamav-freshclam-once.service waits: untrusted network, no VPN. It runs within 5 minutes of a better network or a VPN, and after a day anyway.
a chore that does not download: 0
status: No game is running.
status: Updates are waiting: untrusted network, no VPN. Each runs after a day anyway.
status: Waiting (they start within 5 minutes of the game's end, or of a better network or a VPN):
status:   the computer's: clamav-freshclam-once.service
started: \n\
a VPN by its route: 0
the VPN gone: 100
started: started start --no-block -- clamav-freshclam-once.service
home again: 0
0
untrusted: 100
after 23 hours: 100
started: started start --no-block -- clamav-freshclam-once.service
after 25 hours: 0
the next time: 100
network run: 0
switched off: 0
# mine
games = heroic
network = run
644
network wait: 0
switched on: 100
# mine
games = heroic
gametime.conf
network maybe: 2
";

#[test]
fn a_chore_that_downloads_waits_on_an_untrusted_network() {
    let program = env!("CARGO_BIN_EXE_yggdrasil-gametime");
    let o = Command::new("bwrap")
        .args(["--unshare-all", "--uid", "0", "--gid", "0", "--cap-add", "CAP_NET_ADMIN", "--die-with-parent", "--clearenv"])
        .args(["--setenv", "PATH", "/usr/bin:/usr/sbin:/bin:/sbin", "--ro-bind", "/", "/", "--dev", "/dev", "--proc", "/proc"])
        .args(["--tmpfs", "/run", "--tmpfs", "/var/lib", "--tmpfs", "/etc", "--ro-bind", program, "/run/gametime"])
        .args(["sh", "-c", SCRIPT, "sh", "/run/gametime"])
        .output();
    let Ok(o) = o else { return eprintln!("skipped: no bwrap here") };
    let (said, trouble) = (String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    if o.status.code() == Some(7) || trouble.contains("bwrap:") {
        return eprintln!("skipped: no network of its own here ({})", trouble.trim());
    }
    assert_eq!(said, EXPECTED, "{trouble}");
}

/// The recipe gives the drop-in that asks about the network to the chores that download, and to units it has at all.
#[test]
fn every_chore_that_downloads_is_in_the_recipe() {
    let recipe = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../pkgbuilds/yggdrasil-gametime/PKGBUILD")).unwrap();
    let list = |name: &str| -> Vec<String> {
        let body = recipe.split_once(&format!("\n{name}=(")).unwrap().1.split_once("\n)").unwrap().0;
        body.lines().flat_map(|l| l.split('#').next().unwrap().split_whitespace()).map(str::to_string).collect()
    };
    let all = [list("_wait_system"), list("_wait_user")].concat();
    let network = list("_wait_network");
    assert_eq!(network.len(), 5);
    for u in &network {
        assert!(all.contains(u), "{u} would get no drop-in");
    }
}

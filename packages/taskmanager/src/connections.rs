//! Which program is connected to what, and which ports are open: the kernel's own list (net.rs asks for the TCP sockets with their
//! byte counters, /proc/net has the UDP ones), with the process that holds each. Addresses are shown as they are: nothing is asked
//! of anyone about them.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

use eframe::egui::text::{LayoutJob, TextWrapping};

use super::*;
use net::{NetSampler, INET_DIAG_INFO};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum State {
    Connected,
    Connecting,
    Closing,
    /// Connected to nobody: it takes what comes in at its port.
    Waiting,
}

impl State {
    fn words(self) -> &'static str {
        match self {
            State::Connected => "Connected",
            State::Connecting => "Connecting",
            State::Closing => "Closing",
            State::Waiting => "Waiting",
        }
    }
}

/// One socket of a program.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Link {
    pub inode: u64,
    pub uid: u32,
    /// The process that holds it; None for another account's, and for one that hides its files.
    pub pid: Option<u32>,
    pub tcp: bool,
    pub state: State,
    pub own: SocketAddr,
    pub far: SocketAddr,
    /// Received and sent since it opened; Linux counts neither for UDP.
    pub bytes: Option<(u64, u64)>,
}

/// An IPv4 address in an IPv6 one's clothes (::ffff:192.0.2.1) is the IPv4 address.
fn plain(ip: IpAddr, port: u16) -> SocketAddr {
    SocketAddr::new(ip.to_canonical(), port)
}

/// One inet_diag_msg (net.rs) as a connection.
fn from_diag(b: &[u8]) -> Option<Link> {
    let info = net::attributes(b)?;
    let ip = |at: usize| match b[0] as libc::c_int {
        libc::AF_INET => Some(IpAddr::V4(Ipv4Addr::from(<[u8; 4]>::try_from(&b[at..at + 4]).ok()?))),
        libc::AF_INET6 => Some(IpAddr::V6(Ipv6Addr::from(<[u8; 16]>::try_from(&b[at..at + 16]).ok()?))),
        _ => None,
    };
    let port = |at: usize| u16::from_be_bytes([b[at], b[at + 1]]);
    Some(Link {
        inode: u32::from_ne_bytes(b[68..72].try_into().ok()?) as u64,
        uid: u32::from_ne_bytes(b[64..68].try_into().ok()?),
        pid: None,
        tcp: true,
        state: match b[1] {
            1 => State::Connected,
            2 => State::Connecting,
            10 => State::Waiting,
            _ => State::Closing,
        },
        own: plain(ip(8)?, port(4)),
        far: plain(ip(24)?, port(6)),
        bytes: info.into_iter().find(|(kind, _)| *kind == INET_DIAG_INFO).and_then(|(_, b)| net::parse_tcp_info(b)).map(|(s, r)| (r, s)),
    })
}

/// "0100007F:1F90" of /proc/net: the address in the computer's own byte order, four bytes at a time.
fn proc_address(s: &str) -> Option<SocketAddr> {
    let (ip, port) = s.split_once(':')?;
    let bytes: Vec<u8> = (0..ip.len() / 8)
        .map(|i| Some(u32::from_str_radix(ip.get(i * 8..i * 8 + 8)?, 16).ok()?.to_ne_bytes()))
        .collect::<Option<Vec<_>>>()?
        .concat();
    let ip = match bytes.len() {
        4 => IpAddr::V4(Ipv4Addr::from(<[u8; 4]>::try_from(bytes).ok()?)),
        16 => IpAddr::V6(Ipv6Addr::from(<[u8; 16]>::try_from(bytes).ok()?)),
        _ => return None,
    };
    Some(plain(ip, u16::from_str_radix(port, 16).ok()?))
}

/// /proc/net/udp or udp6.
fn parse_udp(text: &str) -> Vec<Link> {
    let line = |l: &str| {
        let f: Vec<&str> = l.split_whitespace().collect();
        let (own, far) = (proc_address(f.get(1)?)?, proc_address(f.get(2)?)?);
        Some(Link {
            inode: f.get(9)?.parse().ok()?,
            uid: f.get(7)?.parse().ok()?,
            pid: None,
            tcp: false,
            state: if far.port() == 0 { State::Waiting } else { State::Connected },
            own,
            far,
            bytes: None,
        })
    };
    text.lines().skip(1).filter_map(line).collect()
}

/// Every connection and open port now, with the processes that hold them; None when Linux does not give the list.
pub fn read(ns: &mut NetSampler, procs: &[Proc], me: u32) -> Option<Vec<Link>> {
    let mut all = net::dump_as(net::STATES | 1 << 10, from_diag).ok()?;
    for f in ["udp", "udp6"] {
        all.extend(parse_udp(&std::fs::read_to_string(format!("/proc/net/{f}")).unwrap_or_default()));
    }
    // (0: the kernel's own, or closed by its program already)
    all.retain(|l| l.inode != 0);
    let mine: Vec<u64> = all.iter().filter(|l| me == 0 || l.uid == me).map(|l| l.inode).collect();
    ns.find_owners(&mine, procs, me, Instant::now());
    for l in &mut all {
        l.pid = ns.owner_of(l.inode);
    }
    Some(tidy(all))
}

/// A port open for IPv4 and IPv6 is two sockets, and some programs open one several times: one line each.
fn tidy(mut all: Vec<Link>) -> Vec<Link> {
    all.sort_by_key(|l| l.inode);
    let mut seen = HashSet::new();
    all.retain(|l| l.state != State::Waiting || seen.insert(l.port_of()));
    all
}

/// Who can reach an open port (in the order in which Address sorts them).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum Reach {
    Anywhere,
    At(IpAddr),
    Here,
}

impl Link {
    /// What is one line. An open port stays the same one when one of its sockets closes.
    pub fn id(&self) -> u64 {
        if self.state != State::Waiting {
            return self.inode;
        }
        let mut h = DefaultHasher::new();
        self.port_of().hash(&mut h);
        h.finish() | 1 << 63
    }

    fn port_of(&self) -> (Option<u32>, u32, bool, u16, Reach) {
        (self.pid, self.uid, self.tcp, self.own.port(), reach(self.own.ip()))
    }
}

fn reach(own: IpAddr) -> Reach {
    if own.is_loopback() {
        Reach::Here
    } else if own.is_unspecified() {
        Reach::Anywhere
    } else {
        Reach::At(own)
    }
}

/// An address that means something only inside a network of one's own.
fn private(ip: IpAddr) -> bool {
    match ip {
        // (100.64.0.0/10: what a provider or a VPN such as Tailscale hands out)
        IpAddr::V4(v) => v.is_private() || v.is_link_local() || v.octets()[0] == 100 && v.octets()[1] & 0xc0 == 64,
        IpAddr::V6(v) => v.is_unique_local() || v.is_unicast_link_local(),
    }
}

/// What usually runs at a port.
fn usual(port: u16) -> &'static str {
    match port {
        20 | 21 => "FTP",
        22 => "SSH",
        25 | 465 | 587 => "mail",
        53 => "DNS",
        67 | 68 | 546 | 547 => "DHCP",
        80 => "HTTP",
        110 | 995 | 143 | 993 => "mail",
        123 => "time",
        139 | 445 => "file sharing",
        443 => "HTTPS",
        631 => "printing",
        853 => "DNS over TLS",
        1900 => "UPnP",
        3389 => "remote desktop",
        5353 => "mDNS",
        5355 => "LLMNR",
        _ => "",
    }
}

/// A connection as its line shows it.
struct Shown<'a> {
    link: &'a Link,
    name: String,
    group: Option<&'a Group>,
    place: String,
    /// What the connection is for: the other end's port, or this computer's when the other end called.
    port: u16,
    called: bool,
}

impl Shown<'_> {
    fn port(&self) -> String {
        match (usual(self.port), self.called) {
            ("", false) => self.port.to_string(),
            ("", true) => format!("{} (incoming)", self.port),
            (what, false) => format!("{} ({what})", self.port),
            (what, true) => format!("{} ({what}, incoming)", self.port),
        }
    }

    fn protocol(&self) -> &'static str {
        if self.link.tcp {
            "TCP"
        } else {
            "UDP"
        }
    }
}

/// The name of a program that Linux tells nothing about but its account, `me` being one's own. (Those below 1000 are no person's.)
fn whose(uid: u32, me: u32, user: &str) -> String {
    match uid {
        0 => "System app".into(),
        _ if uid == me => "One of your apps".into(),
        1..1000 => format!("System app ({user})"),
        _ => format!("App of another user ({user})"),
    }
}

/// `open`: the TCP ports at which some program waits.
fn shown<'a>(
    l: &'a Link,
    open: &HashSet<u16>,
    data: &'a Data,
    groups: &HashMap<u32, &'a Group>,
    user: &dyn Fn(u32) -> String,
) -> Shown<'a> {
    let group = l.pid.and_then(|p| groups.get(&p).copied());
    let name = match (group, l.pid.and_then(|pid| data.procs.iter().find(|p| p.pid == pid))) {
        (Some(g), _) => g.name.clone(),
        (_, Some(p)) => p.name.clone(),
        _ => whose(l.uid, unsafe { libc::getuid() }, &user(l.uid)),
    };
    let place = match (l.state, reach(l.own.ip())) {
        (State::Waiting, Reach::Here) => "Your computer only".to_string(),
        (State::Waiting, Reach::Anywhere) => "The network".to_string(),
        (State::Waiting, Reach::At(ip)) => format!("The network, at {ip}"),
        _ if l.far.ip().is_loopback() || l.far.ip() == l.own.ip() => "Your computer".to_string(),
        _ if private(l.far.ip()) => format!("{} (private network)", l.far.ip()),
        _ => l.far.ip().to_string(),
    };
    let called = l.tcp && l.state != State::Waiting && open.contains(&l.own.port());
    Shown { link: l, name, group, place, port: if called || l.state == State::Waiting { l.own.port() } else { l.far.port() }, called }
}

fn sort(v: &mut [Shown], by: (Col, bool)) {
    v.sort_by(|a, b| {
        let name = |s: &Shown| s.name.to_lowercase();
        // (an open port has no other end)
        let far = |s: &Shown| if s.link.state == State::Waiting { Ok(reach(s.link.own.ip())) } else { Err(s.link.far.ip()) };
        let o = match by.0 {
            Col::Pid => a.link.pid.cmp(&b.link.pid),
            Col::Far => far(a).cmp(&far(b)),
            Col::Port => a.port.cmp(&b.port),
            Col::Kind => a.protocol().cmp(b.protocol()),
            Col::Status => a.link.state.cmp(&b.link.state),
            Col::Read => a.link.bytes.map(|b| b.0).cmp(&b.link.bytes.map(|b| b.0)),
            Col::Written => a.link.bytes.map(|b| b.1).cmp(&b.link.bytes.map(|b| b.1)),
            _ => name(a).cmp(&name(b)),
        };
        // (lines that are the same in this column stay in one order, look after look)
        let o = if by.1 { o.reverse() } else { o };
        o.then_with(|| name(a).cmp(&name(b))).then(a.port.cmp(&b.port)).then(a.link.id().cmp(&b.link.id()))
    });
}

/// Words in their cell: what does not fit ends in "...", and shows whole under the pointer (half an address looks like another one).
fn fitted(ui: &egui::Ui, resp: &egui::Response, cell: Rect, words: &str, color: egui::Color32) {
    let mut job = LayoutJob::simple_singleline(words.into(), egui::FontId::proportional(13.0), color);
    job.wrap = TextWrapping::truncate_at_width((cell.width() - 12.0).max(0.0));
    let text = ui.painter().layout_job(job);
    if text.elided && ui.rect_contains_pointer(cell) {
        resp.clone().on_hover_text(words);
    }
    ui.painter().galley(pos2(cell.left() + 8.0, cell.center().y - text.size().y / 2.0), text, color);
}

enum Line<'a> {
    Section(&'static str, usize),
    One(Shown<'a>),
}

const PLACE_TIP: &str = "The address at the other end. For an open port, this is who can reach it, unless a firewall blocks them.";
const PORT_TIP: &str = "What the connection is for. \"incoming\" means the other end connected to this port on your computer.";
const BYTES_TIP: &str = "Since the connection opened. Linux doesn't count this for UDP.";

impl App {
    pub fn connections(&mut self, ui: &mut egui::Ui, pal: &Palette, data: &Data) {
        self.sel_shown = false;
        let Some(links) = data.links.as_ref() else {
            let why = if data.links_refused { "Linux doesn't list connections on this system." } else { "Loading..." };
            ui.label(RichText::new(why).color(pal.dim));
            return;
        };
        let wide = ui.available_width();
        let mut cols = vec![
            c(Col::Name, "Name", if wide > 850.0 { 210.0 } else { 180.0 }, false),
            c(Col::Pid, "PID", 70.0, true),
            c(Col::Far, "Address", 0.0, false).tip(PLACE_TIP),
            c(Col::Port, "Port", 150.0, false).tip(PORT_TIP),
            c(Col::Kind, "Protocol", 76.0, false),
            c(Col::Status, "Status", 94.0, false),
        ];
        if wide >= 1000.0 {
            cols.push(c(Col::Read, "Received", 90.0, true).tip(BYTES_TIP));
            cols.push(c(Col::Written, "Sent", 90.0, true).tip(BYTES_TIP));
        }
        header(ui, pal, &cols, Some(&mut self.link_sort));

        let groups: HashMap<u32, &Group> = data.groups.iter().flat_map(|g| g.pids.iter().map(move |p| (*p, g))).collect();
        let user = |uid: u32| data.procs.iter().find(|p| p.uid == uid).map_or(format!("account {uid}"), |p| p.user.clone());
        let open = links.iter().filter(|l| l.tcp && l.state == State::Waiting).map(|l| l.own.port()).collect();
        let mut lines: Vec<Line> = vec![];
        for (title, waiting) in [("Connections", false), ("Open ports", true)] {
            let mut v: Vec<Shown> =
                links.iter().filter(|l| (l.state == State::Waiting) == waiting).map(|l| shown(l, &open, data, &groups, &user)).collect();
            v.retain(|s| {
                let pid = s.link.pid.map_or(String::new(), |p| p.to_string());
                self.matches(&s.name) || self.matches(&pid) || self.matches(&s.place) || self.matches(&s.port())
            });
            if !v.is_empty() {
                sort(&mut v, self.link_sort);
                lines.push(Line::Section(title, v.len()));
                lines.extend(v.into_iter().map(Line::One));
            }
        }
        if lines.is_empty() {
            ui.add_space(12.0);
            let none =
                if self.search.is_empty() { "No apps are connected to anything." } else { "Nothing here matches that name or number." };
            ui.label(RichText::new(none).color(pal.dim));
            return;
        }
        let w = widths(&cols, ui.available_width());
        let which = |l: &Line| if let Line::One(s) = l { Some(s.link.id()) } else { None };
        let at = self.sel_link.and_then(|c| lines.iter().position(|l| which(l) == Some(c)));
        let pid_at = |i: usize| if let Line::One(s) = &lines[i] { s.link.pid } else { None };
        self.sel_shown = at.and_then(pid_at).is_some();
        let mut go = None;
        let to = table::lines(
            ui,
            "Connections",
            ROW_H,
            lines.len(),
            at,
            |i| which(&lines[i]),
            |ui, i, rect, resp| {
                let cells = cells(&w, rect);
                let s = match &lines[i] {
                    Line::Section(title, n) => return section(ui, pal, rect, resp, title, *n),
                    Line::One(s) => s,
                };
                let sel = at == Some(i);
                if sel || resp.hovered() {
                    ui.painter().rect_filled(rect, CornerRadius::same(4), if sel { pal.select } else { pal.hover });
                }
                let l = s.link;
                self.link_icon(ui, pal, s, data, pos2(cells[0].left() + 20.0, rect.center().y));
                let mut name = cells[0];
                name.min.x += 28.0;
                fitted(ui, resp, name, &s.name, if l.pid.is_none() { pal.dim } else { pal.text });
                let pid = l.pid.map(|p| p.to_string()).unwrap_or_default();
                cell_text(ui, pal, cells[1], &pid, true, None);
                let quiet = l.own.ip().is_loopback() || l.far.ip().is_loopback();
                fitted(ui, resp, cells[2], &s.place, if quiet { pal.dim } else { pal.text });
                fitted(ui, resp, cells[3], &s.port(), pal.text);
                cell_text(ui, pal, cells[4], s.protocol(), false, Some(pal.dim));
                let color = if l.state == State::Connected { pal.green } else { pal.dim };
                cell_text(ui, pal, cells[5], l.state.words(), false, Some(if sel { pal.text } else { color }));
                if let (Some((received, sent)), Some(a), Some(b)) =
                    (l.bytes.filter(|_| l.state != State::Waiting), cells.get(6), cells.get(7))
                {
                    cell_text(ui, pal, *a, &human_size(received), true, None);
                    cell_text(ui, pal, *b, &human_size(sent), true, None);
                }
                table::said(resp, &s.name, sel, None, || {
                    let to = if l.state == State::Waiting { "open to " } else { "" };
                    let bytes = l.bytes.filter(|_| l.state != State::Waiting);
                    let bytes = bytes.map_or(String::new(), |(r, s)| format!(", {} received, {} sent", human_size(r), human_size(s)));
                    format!("{}, {to}{}, port {}, {}{bytes}", l.state.words(), s.place, s.port(), s.protocol())
                });
                if resp.clicked() {
                    self.sel_link = Some(l.id());
                }
                if resp.double_clicked() {
                    go = l.pid;
                }
                table::menu(resp, |ui| {
                    self.sel_link = Some(l.id());
                    if ui.add_enabled(l.pid.is_some(), egui::Button::new("Go to details")).clicked() {
                        go = l.pid;
                        ui.close();
                    }
                    let address = if l.state == State::Waiting { l.own } else { l.far };
                    if ui.button("Copy address").clicked() {
                        ui.ctx().copy_text(address.to_string());
                        ui.close();
                    }
                    if ui.add_enabled(l.pid.is_some(), egui::Button::new("Properties")).clicked() {
                        self.props = l.pid;
                        ui.close();
                    }
                });
            },
        );
        if let Some(i) = to {
            self.sel_link = which(&lines[i]);
        }
        if let Some(pid) = go {
            self.show_in_details(ui.ctx(), pid);
        }
    }

    /// The chosen connection's process, on Details.
    pub fn show_in_details(&mut self, ctx: &egui::Context, pid: u32) {
        self.open(Tab::Details);
        // (an address was looked for: nothing on Details has it)
        self.search.clear();
        (self.sel_pid, self.sel_child) = (Some(pid), false);
        table::take(ctx, "Details", pid);
    }

    fn link_icon(&self, ui: &egui::Ui, pal: &Palette, s: &Shown, data: &Data, center: egui::Pos2) {
        let r = Rect::from_center_size(center, vec2(16.0, 16.0));
        let exe = |pid: u32| data.procs.iter().find(|p| p.pid == pid).map(|p| p.exe.as_str());
        let class = s.group.map_or("", |g| g.class.as_str());
        let info = self.apps.find_for(class, s.group.and_then(|g| exe(g.root)).unwrap_or(""));
        let app = s.group.is_some_and(|g| g.kind() == Kind::App);
        let names = [info.map(|i| i.icon.as_str()), Some(if app { sysicon::DEFAULT_APP_ICON } else { "application-x-executable" })];
        if !sysicon::paint_app(ui.painter(), r, &names.into_iter().flatten().collect::<Vec<_>>()) {
            ui.painter().rect_filled(r.shrink(2.0), CornerRadius::same(3), pal.dim);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn link(inode: u64, state: State, own: &str, far: &str) -> Link {
        Link { inode, uid: 1000, pid: Some(7), tcp: true, state, own: own.parse().unwrap(), far: far.parse().unwrap(), bytes: None }
    }

    #[test]
    fn the_kernels_messages_are_read() {
        let mut b = vec![0u8; 72];
        (b[0], b[1]) = (libc::AF_INET6 as u8, 1);
        b[4..6].copy_from_slice(&50_000u16.to_be_bytes());
        b[6..8].copy_from_slice(&443u16.to_be_bytes());
        // an IPv4 connection of a program that asked for both
        b[8..24].copy_from_slice(&"::ffff:192.0.2.7".parse::<Ipv6Addr>().unwrap().octets());
        b[24..40].copy_from_slice(&"::ffff:203.0.113.9".parse::<Ipv6Addr>().unwrap().octets());
        b[64..68].copy_from_slice(&1000u32.to_ne_bytes());
        b[68..72].copy_from_slice(&42u32.to_ne_bytes());
        let l = from_diag(&b).unwrap();
        assert_eq!((l.own.to_string(), l.far.to_string()), ("192.0.2.7:50000".into(), "203.0.113.9:443".into()));
        assert_eq!((l.inode, l.uid, l.state, l.bytes), (42, 1000, State::Connected, None));
        assert_eq!(from_diag(&b[..60]), None, "cut off");
        b[1] = 10;
        assert_eq!(from_diag(&b).unwrap().state, State::Waiting);
    }

    #[test]
    fn udp_is_read_from_proc() {
        let word = |ip: [u8; 4]| format!("{:08X}", u32::from_ne_bytes(ip));
        let text = format!(
            "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode ref pointer drops\n\
             \x20 11: 00000000:14E9 00000000:0000 07 00000000:00000000 00:00000000 00000000   970        0 901 2 0000000000000000 0\n\
             \x20 12: {}:C350 {}:01BB 01 00000000:00000000 00:00000000 00000000  1000        0 902 2 0000000000000000 0\n  bad line\n",
            word([192, 0, 2, 7]),
            word([203, 0, 113, 9])
        );
        let v = parse_udp(&text);
        assert_eq!(v.len(), 2);
        assert_eq!((v[0].state, v[0].own.to_string(), v[0].uid, v[0].inode), (State::Waiting, "0.0.0.0:5353".into(), 970, 901));
        assert_eq!((v[1].state, v[1].far.to_string(), v[1].tcp), (State::Connected, "203.0.113.9:443".into(), false));
        let six = format!("{}{}{}{}:0035", word([0; 4]), word([0; 4]), word([0; 4]), word([0, 0, 0, 1]));
        assert_eq!(proc_address(&six).unwrap().to_string(), "[::1]:53");
        for bad in ["", "0100007F", "0100007F:XY", "01:0035", "é100007F:0035"] {
            assert_eq!(proc_address(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_port_open_twice_is_one_line() {
        let four = link(1, State::Waiting, "0.0.0.0:8080", "0.0.0.0:0");
        let six = link(2, State::Waiting, "[::]:8080", "[::]:0");
        let here = link(3, State::Waiting, "127.0.0.1:8080", "0.0.0.0:0");
        let (a, b) =
            (link(4, State::Connected, "192.0.2.7:1", "203.0.113.9:443"), link(5, State::Connected, "192.0.2.7:2", "203.0.113.9:443"));
        let left: Vec<u64> = tidy(vec![b, six, here, a, four]).iter().map(|l| l.inode).collect();
        assert_eq!(left, [1, 3, 4, 5], "connections are never folded");
    }

    #[test]
    fn an_open_port_is_the_same_line_when_one_of_its_sockets_closes() {
        let (four, six) = (link(1, State::Waiting, "0.0.0.0:8080", "0.0.0.0:0"), link(2, State::Waiting, "[::]:8080", "[::]:0"));
        assert_eq!(tidy(vec![four, six])[0].id(), tidy(vec![six])[0].id());
        assert_ne!(six.id(), link(2, State::Waiting, "[::1]:8080", "[::]:0").id());
        assert_ne!(six.id(), Link { tcp: false, ..six }.id());
    }

    #[test]
    fn address_sorts_open_ports_by_who_reaches_them() {
        let data = Data::default();
        let all = [
            link(1, State::Waiting, "127.0.0.1:631", "0.0.0.0:0"),
            link(2, State::Waiting, "[::]:22000", "[::]:0"),
            link(3, State::Waiting, "192.0.2.7:80", "0.0.0.0:0"),
            link(4, State::Waiting, "[::1]:25", "[::]:0"),
            link(5, State::Waiting, "0.0.0.0:5353", "0.0.0.0:0"),
        ];
        let mut v: Vec<Shown> = all.iter().map(|l| shown(l, &HashSet::new(), &data, &HashMap::new(), &|_| "root".into())).collect();
        sort(&mut v, (Col::Far, false));
        let places: Vec<&str> = v.iter().map(|s| s.place.as_str()).collect();
        assert_eq!(places, ["The network", "The network", "The network, at 192.0.2.7", "Your computer only", "Your computer only"]);
    }

    #[test]
    fn a_line_says_who_and_where() {
        let data = Data::default();
        let of = |l: &Link, open: &[u16]| {
            let open = open.iter().copied().collect();
            let s = shown(l, &open, &data, &HashMap::new(), &|_| "root".into());
            (s.place.clone(), s.port())
        };
        let place = |l: &Link| of(l, &[]).0;
        assert_eq!(place(&link(1, State::Waiting, "127.0.0.1:631", "0.0.0.0:0")), "Your computer only");
        assert_eq!(place(&link(1, State::Waiting, "[::]:22", "[::]:0")), "The network");
        assert_eq!(place(&link(1, State::Waiting, "192.0.2.7:22", "0.0.0.0:0")), "The network, at 192.0.2.7");
        assert_eq!(place(&link(1, State::Connected, "[::1]:5000", "[::1]:22")), "Your computer");
        assert_eq!(place(&link(1, State::Connected, "192.0.2.7:5000", "192.0.2.7:22")), "Your computer", "by its own address");
        assert_eq!(place(&link(1, State::Connected, "10.0.0.2:5000", "10.0.0.9:22")), "10.0.0.9 (private network)");
        assert_eq!(place(&link(1, State::Connected, "192.0.2.7:5000", "203.0.113.9:443")), "203.0.113.9");
        let l = link(1, State::Connected, "192.0.2.7:5000", "203.0.113.9:443");
        assert_eq!(of(&l, &[22]), ("203.0.113.9".into(), "443 (HTTPS)".into()));
        // the other end called: its own port says nothing
        let l = link(1, State::Connected, "192.0.2.7:22", "203.0.113.9:51544");
        assert_eq!((of(&l, &[22]).1, of(&l, &[]).1), ("22 (SSH, incoming)".into(), "51544".into()));
        let l = link(1, State::Connected, "192.0.2.7:22000", "203.0.113.9:51544");
        assert_eq!(of(&l, &[22000]).1, "22000 (incoming)");
        let names = [(0, "root"), (1000, "me"), (1001, "sam"), (972, "avahi")].map(|(uid, user)| whose(uid, 1000, user));
        assert_eq!(names, ["System app", "One of your apps", "App of another user (sam)", "System app (avahi)"]);
        for (ip, own) in [("100.64.0.1", true), ("100.128.0.1", false), ("fe80::1", true), ("fd00::1", true), ("2001:db8::1", false)] {
            assert_eq!(private(ip.parse().unwrap()), own, "{ip}");
        }
    }

    /// The test's own sockets, as Linux really lists them.
    #[test]
    fn the_own_connections_are_found() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let at = listener.local_addr().unwrap();
        let client = std::net::TcpStream::connect(at).unwrap();
        let udp = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let pid = std::process::id();
        let me = unsafe { libc::getuid() };
        let own = Proc { pid, uid: me, ..Default::default() };
        let Some(all) = read(&mut NetSampler::default(), &[own], me) else {
            println!("skipped: a sandbox without netlink");
            return;
        };
        let has = |state, own: SocketAddr, tcp| all.iter().any(|l| (l.state, l.own, l.tcp, l.pid) == (state, own, tcp, Some(pid)));
        assert!(has(State::Waiting, at, true), "the open port");
        assert!(has(State::Connected, client.local_addr().unwrap(), true), "the connection");
        assert!(has(State::Waiting, udp.local_addr().unwrap(), false), "the UDP port");
    }
}

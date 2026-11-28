//! A Corsair Commander Pro's lighting (USB 1b1c:0c10): a built-in effect for one of its two LED channels, which the device then
//! plays by itself and keeps, also without power.
//!
//! Only the device's LED commands (0x30 to 0x3b) are ever built here, and one question that changes nothing (the firmware's
//! version, for a diagnosis); nothing addresses its fans, pump or sensors. Every command
//! is 64 bytes (the command byte, its values, zeros); hidraw takes it behind one zero byte, and the device answers 16 bytes whose
//! first is 0 (done) or 1 (refused).
//!
//! The kernel's fan driver (corsair-cpro) talks to the same device and cannot tell whose answer it reads: an answer to a
//! lighting command that arrives while it waits for its own is taken as a successful zero (a fan shown at 0 RPM for one
//! reading). So lighting is a handful of commands sent once per change, never a stream of frames, and each is sent exactly once:
//! an answer that never comes went to the fan driver and is no failure.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};

pub type Packet = [u8; 64];

/// The most LEDs one channel drives.
pub const MAX_LEDS: u8 = 204;

/// How long an answer is waited for (the fan driver's own patience).
const ANSWER_MS: i32 = 300;

/// The device's built-in effects (its temperature mode needs the fan side's probes and is not offered).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    RainbowWave,
    Shift,
    Pulse,
    Wave,
    Static,
    Visor,
    Marquee,
    Blink,
    Sequential,
    Rainbow,
}

const MODES: [(Mode, u8, &str, usize); 10] = [
    (Mode::RainbowWave, 0x00, "rainbow-wave", 0),
    (Mode::Shift, 0x01, "shift", 2),
    (Mode::Pulse, 0x02, "pulse", 2),
    (Mode::Wave, 0x03, "wave", 2),
    (Mode::Static, 0x04, "static", 1),
    (Mode::Visor, 0x06, "visor", 2),
    (Mode::Marquee, 0x07, "marquee", 1),
    (Mode::Blink, 0x08, "blink", 2),
    (Mode::Sequential, 0x09, "sequential", 1),
    (Mode::Rainbow, 0x0a, "rainbow", 0),
];

impl Mode {
    fn row(self) -> (Mode, u8, &'static str, usize) {
        MODES[MODES.iter().position(|m| m.0 == self).unwrap_or(0)]
    }
    /// The device's number for it.
    pub fn byte(self) -> u8 {
        self.row().1
    }
    pub fn name(self) -> &'static str {
        self.row().2
    }
    /// How many colours of one's own it shows at most (none: the device's rainbow).
    pub fn colours(self) -> usize {
        self.row().3
    }
    pub fn named(name: &str) -> Option<Mode> {
        MODES.iter().find(|m| m.2 == name).map(|m| m.0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Speed {
    Fast,
    Medium,
    Slow,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Effect {
    pub mode: Mode,
    pub speed: Speed,
    pub forward: bool,
    /// Red, green, blue each; none for an effect that shows colours means random ones.
    pub colours: Vec<[u8; 3]>,
}

impl Effect {
    /// Dark: static black.
    pub fn off() -> Effect {
        Effect { mode: Mode::Static, speed: Speed::Medium, forward: true, colours: vec![[0, 0, 0]] }
    }
}

fn packet(bytes: &[u8]) -> Packet {
    let mut p = [0u8; 64];
    p[..bytes.len()].copy_from_slice(bytes);
    p
}

/// The commands that put one effect on a channel (0 or 1) over its first `leds` LEDs, in the device's order: its effect groups
/// emptied, its direct colours cleared, played by the device itself, the one group, applied, the brightness in percent.
pub fn apply(channel: u8, leds: u8, e: &Effect, brightness: u8) -> Vec<Packet> {
    let random = e.mode.colours() > 0 && e.colours.is_empty();
    let speed = match e.speed {
        Speed::Fast => 0,
        Speed::Medium => 1,
        Speed::Slow => 2,
    };
    // 0xff: no temperature probe of the device is read for it
    let mut group = vec![0x35, channel, 0, leds, e.mode.byte(), speed, e.forward as u8, random as u8, 0xff];
    for c in e.colours.iter().take(3) {
        group.extend_from_slice(c);
    }
    vec![
        packet(&[0x37, channel]),
        packet(&[0x34, channel]),
        packet(&[0x38, channel, 1]),
        packet(&group),
        packet(&[0x33, 0xff]),
        packet(&[0x39, channel, brightness]),
    ]
}

/// One live frame: the channel set to play what it is sent, `colour` on its first `leds` LEDs (50 at most, one packet's
/// worth), applied. This is how iCUE lights a channel. It is one frame for a diagnosis, never a stream (the fan driver shares
/// the device): the device goes back to its own effect by itself after some seconds without another.
pub fn flash(channel: u8, leds: u8, colour: [u8; 3]) -> Vec<Packet> {
    let n = leds.min(50);
    let mut p = vec![packet(&[0x38, channel, 2])];
    for (which, value) in colour.into_iter().enumerate() {
        let mut bytes = vec![0x32, channel, 0, n, which as u8];
        bytes.extend(std::iter::repeat_n(value, n as usize));
        p.push(packet(&bytes));
    }
    p.push(packet(&[0x33, 0xff]));
    p
}

/// What is asked for a diagnosis, changing nothing: the firmware's version and each channel's LED groups.
pub fn read() -> Vec<Packet> {
    vec![packet(&[0x02]), packet(&[0x30, 0]), packet(&[0x30, 1])]
}

/// What hidraw is written: the command behind one zero byte (the device has no numbered reports).
pub fn frame(p: &Packet) -> [u8; 65] {
    let mut f = [0u8; 65];
    f[1..].copy_from_slice(p);
    f
}

/// The LED chips a channel drives (the device's port type): Corsair's strips and most fans, or the older SP fans' kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Ws2812b,
    Ucs1903,
}

/// What the helper is asked: a channel (0 or 1), how many of its LEDs, the effect and the brightness, and the kind of LED
/// when the device is to be told (iCUE tells it; a strip of the other kind than the device assumes stays dark).
#[derive(Debug, PartialEq)]
pub struct Request {
    pub channel: u8,
    pub leds: u8,
    pub effect: Effect,
    pub brightness: u8,
    pub kind: Option<Kind>,
}

/// Every command of a request, in order: the LED type first when it is told, then the effect.
pub fn commands(r: &Request) -> Vec<Packet> {
    let mut p = vec![];
    if let Some(k) = r.kind {
        p.push(packet(&[0x3b, r.channel, if k == Kind::Ws2812b { 1 } else { 2 }]));
    }
    p.extend(apply(r.channel, r.leds, &r.effect, r.brightness));
    p
}

pub const USAGE: &str = "usage: yggdrasil-lights-cpro [--dry-run] CHANNEL LEDS EFFECT [--colours RRGGBB[,RRGGBB]] [--speed fast|medium|slow] [--backward] [--brightness 0-100] [--leds ws2812b|ucs1903]
  CHANNEL  1 or 2 (the Commander Pro's LED ports)
  LEDS     how many LEDs are on it, 1 to 204
  EFFECT   off, static, pulse, shift, wave, visor, marquee, blink, sequential, rainbow, rainbow-wave
for a diagnosis: yggdrasil-lights-cpro read (what the device answers about itself; changes nothing)
                 yggdrasil-lights-cpro flash CHANNEL LEDS RRGGBB (one live frame; the device returns to its own effect by itself)";

fn colour(text: &str) -> Option<[u8; 3]> {
    let h = text.strip_prefix('#').unwrap_or(text);
    if h.len() != 6 || !h.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let n = u32::from_str_radix(h, 16).ok()?;
    Some([(n >> 16) as u8, (n >> 8) as u8, n as u8])
}

/// The arguments after `--dry-run`, checked: nothing but the above is taken.
pub fn request(args: &[String]) -> Result<Request, String> {
    let [channel, leds, name, options @ ..] = args else { return Err(USAGE.into()) };
    let channel = match channel.as_str() {
        "1" => 0,
        "2" => 1,
        _ => return Err("the channel is 1 or 2".into()),
    };
    let leds = leds.parse::<u8>().ok().filter(|n| (1..=MAX_LEDS).contains(n)).ok_or("the number of LEDs is 1 to 204")?;
    let off = name == "off";
    let mut effect = if off {
        Effect::off()
    } else {
        let mode = Mode::named(name).ok_or_else(|| format!("no such effect: {name}"))?;
        Effect { mode, speed: Speed::Medium, forward: true, colours: vec![] }
    };
    let mut brightness = 100;
    let mut kind = None;
    let mut it = options.iter();
    while let Some(o) = it.next() {
        let mut value = || it.next().ok_or_else(|| format!("{o} needs a value"));
        match o.as_str() {
            "--backward" => effect.forward = false,
            "--speed" => {
                effect.speed = match value()?.as_str() {
                    "fast" => Speed::Fast,
                    "medium" => Speed::Medium,
                    "slow" => Speed::Slow,
                    s => return Err(format!("the speed is fast, medium or slow, not {s}")),
                }
            }
            "--brightness" => {
                brightness = value()?.parse::<u8>().ok().filter(|n| *n <= 100).ok_or("the brightness is 0 to 100")?;
            }
            "--leds" => {
                kind = Some(match value()?.as_str() {
                    "ws2812b" => Kind::Ws2812b,
                    "ucs1903" => Kind::Ucs1903,
                    k => return Err(format!("the kind of LED is ws2812b or ucs1903, not {k}")),
                })
            }
            "--colours" => {
                let list = value()?;
                let c: Option<Vec<[u8; 3]>> = list.split(',').map(colour).collect();
                let c = c.ok_or_else(|| format!("colours are RRGGBB, with commas between: {list}"))?;
                if off || c.len() > effect.mode.colours() {
                    return Err(format!("{name} takes {} colour(s) at most", if off { 0 } else { effect.mode.colours() }));
                }
                effect.colours = c;
            }
            _ => return Err(format!("not understood: {o}")),
        }
    }
    Ok(Request { channel, leds, effect, brightness, kind })
}

/// What the helper is asked to do.
#[derive(Debug, PartialEq)]
pub enum Ask {
    /// A built-in effect on a channel.
    Effect(Request),
    /// `read`: what the device answers about itself.
    Read,
    /// `flash CHANNEL LEDS RRGGBB`: one live frame on a channel (0 or 1), its LEDs, the colour.
    Flash(u8, u8, [u8; 3]),
}

/// The helper's arguments (after `--dry-run`), checked.
pub fn ask(args: &[String]) -> Result<Ask, String> {
    match args.first().map(String::as_str) {
        Some("read") if args.len() == 1 => Ok(Ask::Read),
        Some("read") => Err("read takes nothing after it".into()),
        Some("flash") => {
            let [_, channel, leds, hex] = args else { return Err("usage: yggdrasil-lights-cpro flash CHANNEL LEDS RRGGBB".into()) };
            let channel = match channel.as_str() {
                "1" => 0,
                "2" => 1,
                _ => return Err("the channel is 1 or 2".into()),
            };
            let leds = leds.parse::<u8>().ok().filter(|n| (1..=MAX_LEDS).contains(n)).ok_or("the number of LEDs is 1 to 204")?;
            Ok(Ask::Flash(channel, leds, colour(hex).ok_or_else(|| format!("the colour is RRGGBB: {hex}"))?))
        }
        _ => request(args).map(Ask::Effect),
    }
}

/// The Commander Pro's device nodes, from the USB ids /sys gives for each hidraw node (`sys` is /sys).
pub fn find(sys: &Path) -> Vec<PathBuf> {
    let Ok(rd) = std::fs::read_dir(sys.join("class/hidraw")) else { return vec![] };
    let mut found: Vec<PathBuf> = rd
        .flatten()
        .filter(|e| {
            std::fs::read_to_string(e.path().join("device/uevent"))
                .is_ok_and(|t| t.lines().any(|l| l.eq_ignore_ascii_case("HID_ID=0003:00001B1C:00000C10")))
        })
        .map(|e| Path::new("/dev").join(e.file_name()))
        .collect();
    found.sort();
    found
}

/// The device as the exchange needs it (a stand-in in the tests).
pub trait Port {
    /// Throws away what the device sent before (answers to the fan driver's commands land here too); how many.
    fn drain(&mut self) -> std::io::Result<usize>;
    fn send(&mut self, frame: &[u8; 65]) -> std::io::Result<()>;
    /// The next answer, or None when none comes in time.
    fn answer(&mut self) -> std::io::Result<Option<[u8; 16]>>;
}

/// How an exchange went.
#[derive(Debug, PartialEq)]
pub struct Report {
    pub sent: usize,
    pub accepted: usize,
    /// The command bytes the device refused.
    pub refused: Vec<u8>,
    /// Commands whose answer did not come, or was not one to a lighting command: the fan driver took it.
    pub unanswered: usize,
    pub stale: usize,
}

impl Report {
    /// Nothing was refused (an answer the fan driver took is no failure: the device did get the command).
    pub fn done(&self) -> bool {
        self.refused.is_empty()
    }
}

/// Sends each command once and reads its answer.
pub fn exchange(port: &mut dyn Port, packets: &[Packet]) -> std::io::Result<Report> {
    let mut r = Report { sent: 0, accepted: 0, refused: vec![], unanswered: 0, stale: port.drain()? };
    for p in packets {
        port.send(&frame(p))?;
        r.sent += 1;
        match port.answer()? {
            Some(a) if a[0] == 0 => r.accepted += 1,
            Some(a) if a[0] == 1 => r.refused.push(p[0]),
            _ => r.unanswered += 1,
        }
    }
    Ok(r)
}

/// Sends each command once and gives back its raw answer (None: none came in time), for a diagnosis. An answer may be one
/// to the fan driver's own command, which arrives here too.
pub fn answers(port: &mut dyn Port, packets: &[Packet]) -> std::io::Result<Vec<Option<[u8; 16]>>> {
    port.drain()?;
    let mut got = vec![];
    for p in packets {
        port.send(&frame(p))?;
        got.push(port.answer()?);
    }
    Ok(got)
}

/// The real device: its hidraw node, opened for reading and writing (root).
pub struct Device(std::fs::File);

impl Device {
    pub fn open(node: &Path) -> std::io::Result<Device> {
        std::fs::OpenOptions::new().read(true).write(true).open(node).map(Device)
    }

    /// Whether something can be read within `ms`.
    fn readable(&self, ms: i32) -> std::io::Result<bool> {
        use std::os::fd::AsRawFd;
        let mut fd = libc::pollfd { fd: self.0.as_raw_fd(), events: libc::POLLIN, revents: 0 };
        // SAFETY: fd points to one valid pollfd for the length of the call
        match unsafe { libc::poll(&mut fd, 1, ms) } {
            -1 => Err(std::io::Error::last_os_error()),
            n => Ok(n > 0 && fd.revents & libc::POLLIN != 0),
        }
    }
}

impl Port for Device {
    fn drain(&mut self) -> std::io::Result<usize> {
        let mut n = 0;
        let mut buf = [0u8; 64];
        // one report a read, whatever its length; an end of file ends it
        while n < 64 && self.readable(0)? && self.0.read(&mut buf)? > 0 {
            n += 1;
        }
        Ok(n)
    }

    fn send(&mut self, frame: &[u8; 65]) -> std::io::Result<()> {
        self.0.write_all(frame)
    }

    fn answer(&mut self) -> std::io::Result<Option<[u8; 16]>> {
        if !self.readable(ANSWER_MS)? {
            return Ok(None);
        }
        let mut buf = [0u8; 64];
        let n = self.0.read(&mut buf)?;
        Ok((n >= 16).then(|| {
            let mut a = [0u8; 16];
            a.copy_from_slice(&buf[..16]);
            a
        }))
    }
}

#[cfg(test)]
mod tests;

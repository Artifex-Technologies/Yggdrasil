//! Razer keyboards, mice and the rest through OpenRazer's daemon on the session bus (`org.razer`, the user's own
//! openrazer-daemon): each device's lighting zones (brightness, effect, colour), and a mouse's DPI, polling rate and battery.
//!
//! What a device offers is read from its introspection (OpenRazer gives each device only the interfaces and methods it has),
//! so a zone or an effect shows only where the device has it: the whole device (`razer.device.lighting.brightness` and
//! `.chroma`), the logo, the scroll wheel, the backlight and the left and right strips (`.logo`, `.scroll`, `.backlight`,
//! `.left`, `.right`, their methods named with the zone: getLogoBrightness, setScrollStatic ...). The ripple is the daemon's
//! own drawing and sits on `razer.device.lighting.custom` (setRipple, setRippleRandomColour); breathing and stars have their
//! two-colour and random forms beside the one-colour one (setBreathDual, setBreathRandom, setStarlightDual,
//! setStarlightRandom), each offered only where the device lists it.
//!
//! A device that takes a whole frame of colours (OpenRazer's custom matrix: `getMatrixDimensions`, `setKeyRow`, `setCustom`)
//! says its rows and columns (`Device::matrix`), and `draw_on` shows one frame on it (the drawn effects, draw.rs). OpenRazer's
//! own "sync effects" would repeat each call on every other device (a frame's setCustom too, which throws a keyboard out of
//! its own effect); the lighting service turns it off (`unsync`), as Settings' "All devices together" does the syncing.
//!
//! Every call has a time limit (the connection's method timeout), and all of it runs on a background thread (peripherals.rs):
//! a daemon that hangs holds up nothing. The daemon is never started from here: when it is not running, nothing is asked.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use serde::Deserialize;
use yggdrasil_conf::lighting::{Colours, Speed};
use zbus::blocking::{proxy, Connection, Proxy};
use zbus::proxy::CacheProperties;

pub const BUS: &str = "org.razer";
const ROOT: &str = "/org/razer";
/// The longest any one call may take.
pub const TIMEOUT: Duration = Duration::from_secs(2);
/// The polling rates offered when the device does not list its own.
const POLL_RATES: [u32; 3] = [125, 500, 1000];

/// A lighting zone.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ZoneKind {
    Main,
    Logo,
    Scroll,
    Backlight,
    Left,
    Right,
}

impl ZoneKind {
    pub const ALL: [ZoneKind; 6] = [ZoneKind::Main, ZoneKind::Logo, ZoneKind::Scroll, ZoneKind::Backlight, ZoneKind::Left, ZoneKind::Right];

    /// The word in the zone's method names (setLogoStatic); none for the whole device (setStatic).
    fn word(self) -> &'static str {
        match self {
            ZoneKind::Main => "",
            ZoneKind::Logo => "Logo",
            ZoneKind::Scroll => "Scroll",
            ZoneKind::Backlight => "Backlight",
            ZoneKind::Left => "Left",
            ZoneKind::Right => "Right",
        }
    }

    /// The interface of its effects.
    fn effects_iface(self) -> &'static str {
        match self {
            ZoneKind::Main => "razer.device.lighting.chroma",
            ZoneKind::Logo => "razer.device.lighting.logo",
            ZoneKind::Scroll => "razer.device.lighting.scroll",
            ZoneKind::Backlight => "razer.device.lighting.backlight",
            ZoneKind::Left => "razer.device.lighting.left",
            ZoneKind::Right => "razer.device.lighting.right",
        }
    }

    /// The interface of its brightness.
    fn brightness_iface(self) -> &'static str {
        match self {
            ZoneKind::Main => "razer.device.lighting.brightness",
            z => z.effects_iface(),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ZoneKind::Main => "Lighting",
            ZoneKind::Logo => "Logo",
            ZoneKind::Scroll => "Scroll wheel",
            ZoneKind::Backlight => "Backlight",
            ZoneKind::Left => "Left side",
            ZoneKind::Right => "Right side",
        }
    }

    fn method(self, what: &str) -> String {
        // getBrightness / getLogoBrightness, setStatic / setLogoStatic, getEffect / getLogoEffect
        let (verb, rest) = what.split_at(3);
        format!("{verb}{}{rest}", self.word())
    }
}

/// The effects offered: those most devices have, as OpenRazer names them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Effect {
    Off,
    Static,
    Spectrum,
    Breathing,
    Wave,
    /// A key lights when it is pressed.
    Reactive,
    /// Lights come and go here and there.
    Starlight,
    /// A ring from the key pressed (drawn by OpenRazer's daemon).
    Ripple,
}

impl Effect {
    pub const ALL: [Effect; 8] = [
        Effect::Off,
        Effect::Static,
        Effect::Spectrum,
        Effect::Breathing,
        Effect::Wave,
        Effect::Reactive,
        Effect::Starlight,
        Effect::Ripple,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Effect::Off => "Off",
            Effect::Static => "One color",
            Effect::Spectrum => "Spectrum",
            Effect::Breathing => "Breathing",
            Effect::Wave => "Wave",
            Effect::Reactive => "Reactive",
            Effect::Starlight => "Stars",
            Effect::Ripple => "Ripple",
        }
    }

    /// The setter without the zone's word (`ZoneKind::method` adds it), for one colour.
    fn setter(self) -> &'static str {
        match self {
            Effect::Off => "setNone",
            Effect::Static => "setStatic",
            Effect::Spectrum => "setSpectrum",
            Effect::Breathing => "setBreathSingle",
            Effect::Wave => "setWave",
            Effect::Reactive => "setReactive",
            Effect::Starlight => "setStarlightSingle",
            Effect::Ripple => "setRipple",
        }
    }

    /// The setter for two colours or random ones, where OpenRazer has one.
    fn setter_for(self, colours: Colours) -> Option<&'static str> {
        match (self, colours) {
            (_, Colours::One) => Some(self.setter()),
            (Effect::Breathing, Colours::Two) => Some("setBreathDual"),
            (Effect::Breathing, Colours::Random) => Some("setBreathRandom"),
            (Effect::Starlight, Colours::Two) => Some("setStarlightDual"),
            (Effect::Starlight, Colours::Random) => Some("setStarlightRandom"),
            (Effect::Ripple, Colours::Random) => Some("setRippleRandomColour"),
            _ => None,
        }
    }

    /// The interface its setters are on, in a zone: the zone's own, but the daemon's ripple is on `.custom`.
    fn iface(self, zone: ZoneKind) -> &'static str {
        if self == Effect::Ripple && zone == ZoneKind::Main {
            "razer.device.lighting.custom"
        } else {
            zone.effects_iface()
        }
    }

    /// Takes a colour.
    pub fn coloured(self) -> bool {
        matches!(self, Effect::Static | Effect::Breathing | Effect::Reactive | Effect::Starlight | Effect::Ripple)
    }

    /// Takes a speed (OpenRazer's 1, the fastest, to 3).
    pub fn has_speed(self) -> bool {
        matches!(self, Effect::Reactive | Effect::Starlight)
    }

    /// OpenRazer's name for the effect running (getEffect), with its colours; None for one not offered here (custom, a
    /// wheel, three colours ...).
    fn from_name(name: &str) -> Option<(Effect, Colours)> {
        let (one, two, random) = (Colours::One, Colours::Two, Colours::Random);
        match name {
            "none" => Some((Effect::Off, one)),
            "static" => Some((Effect::Static, one)),
            "spectrum" => Some((Effect::Spectrum, one)),
            "breathSingle" => Some((Effect::Breathing, one)),
            "breathDual" => Some((Effect::Breathing, two)),
            "breathRandom" => Some((Effect::Breathing, random)),
            "wave" => Some((Effect::Wave, one)),
            "reactive" => Some((Effect::Reactive, one)),
            "starlightSingle" => Some((Effect::Starlight, one)),
            "starlightDual" => Some((Effect::Starlight, two)),
            "starlightRandom" => Some((Effect::Starlight, random)),
            "ripple" => Some((Effect::Ripple, one)),
            "rippleRandomColour" => Some((Effect::Ripple, random)),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Zone {
    pub kind: ZoneKind,
    /// 0 to 100; None when the zone has no brightness of its own.
    #[serde(default)]
    pub brightness: Option<f64>,
    /// What it can do, in the order offered.
    #[serde(default)]
    pub effects: Vec<Effect>,
    /// What it does now (None: something not offered here, or not known).
    #[serde(default)]
    pub effect: Option<Effect>,
    #[serde(default)]
    pub color: [u8; 3],
    /// The running effect's colours (one, two: `color2` the second, or random ones).
    #[serde(skip)]
    pub colours: Colours,
    #[serde(default)]
    pub color2: [u8; 3],
    /// The effects it also has with two colours, and with random ones (breathing, stars, a ripple's random colours).
    #[serde(default)]
    pub two: Vec<Effect>,
    #[serde(default)]
    pub random: Vec<Effect>,
    /// The running effect's speed as OpenRazer numbers it (1 the fastest), and the way a wave runs (1 to the right, 2 to the
    /// left); None when the device does not say.
    #[serde(default)]
    pub speed: Option<i32>,
    #[serde(default)]
    pub wave_dir: Option<i32>,
}

/// How an effect moves, for the effects that take it: the speed (reactive, stars) and which way a wave runs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Motion {
    pub speed: Speed,
    pub leftwards: bool,
}

impl Motion {
    /// OpenRazer's number for the speed: 1 the fastest, 3 the slowest offered here.
    pub fn speed_number(self) -> u8 {
        match self.speed {
            Speed::Fast => 1,
            Speed::Medium => 2,
            Speed::Slow => 3,
        }
    }

    /// OpenRazer's number for a wave's way: 1 left to right, 2 right to left.
    pub fn wave_number(self) -> i32 {
        if self.leftwards {
            2
        } else {
            1
        }
    }
}

/// The colours an effect is shown in: one, two (`first`, then `second`) or random ones (neither used).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Paint {
    pub colours: Colours,
    pub first: [u8; 3],
    pub second: [u8; 3],
}

impl Paint {
    pub fn one(c: [u8; 3]) -> Paint {
        Paint { colours: Colours::One, first: c, second: [0; 3] }
    }
}

impl Zone {
    /// Whether it has this effect in these colours.
    pub fn has(&self, effect: Effect, colours: Colours) -> bool {
        self.effects.contains(&effect)
            && match colours {
                Colours::One => true,
                Colours::Two => self.two.contains(&effect),
                Colours::Random => self.random.contains(&effect),
            }
    }

    /// Whether the zone already shows this: the effect, its colours where it has them, its speed or a wave's way where it
    /// has them. A speed or a way the device does not tell counts as not shown, so it is sent.
    pub fn shows(&self, effect: Effect, paint: Paint, motion: Motion) -> bool {
        let colours_shown = !effect.coloured()
            || (self.colours == paint.colours
                && match paint.colours {
                    Colours::One => self.color == paint.first,
                    Colours::Two => self.color == paint.first && self.color2 == paint.second,
                    Colours::Random => true,
                });
        self.effect == Some(effect)
            && colours_shown
            && (!effect.has_speed() || self.speed == Some(motion.speed_number() as i32))
            && (effect != Effect::Wave || self.wave_dir == Some(motion.wave_number()))
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Dpi {
    pub x: u32,
    pub y: u32,
    pub max: u32,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Device {
    /// The device's name on the bus (its serial number): used only to address it, never shown.
    pub id: String,
    pub name: String,
    /// keyboard, mouse, mousemat, keypad, headset, ...
    pub kind: String,
    #[serde(default)]
    pub zones: Vec<Zone>,
    #[serde(default)]
    pub dpi: Option<Dpi>,
    /// The polling rate now and the rates offered.
    #[serde(default)]
    pub poll: Option<(u32, Vec<u32>)>,
    /// Percent, and whether it is charging.
    #[serde(default)]
    pub battery: Option<(f64, bool)>,
    /// The rows and columns of lights it takes a whole frame of (OpenRazer's custom matrix); None when it takes none.
    #[serde(default)]
    pub matrix: Option<(u8, u8)>,
}

impl Device {
    /// A mouse, or what lies under one (a mouse mat): shown on the Mouse page; keyboards and keypads on the Keyboard page.
    pub fn is_mouse_side(&self) -> bool {
        matches!(self.kind.as_str(), "mouse" | "mousemat" | "mousedock")
    }

    pub fn is_keyboard_side(&self) -> bool {
        matches!(self.kind.as_str(), "keyboard" | "keypad")
    }
}

/// How often OpenRazer's daemon redraws a ripple, in seconds (its own usual value).
const RIPPLE_REFRESH: f64 = 0.05;

/// A change asked for.
#[derive(Clone, Debug, PartialEq)]
pub enum Change {
    Brightness(ZoneKind, f64),
    Effect(ZoneKind, Effect, Paint, Motion),
    Dpi(u32),
    Poll(u32),
}

/// A device's name on the bus: what may go into an object path.
fn id_ok(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn path(id: &str) -> String {
    format!("{ROOT}/device/{id}")
}

/// The session bus, every call on it bounded by `TIMEOUT`.
pub fn session() -> Result<Connection, String> {
    zbus::blocking::connection::Builder::session()
        .map(|b| b.method_timeout(TIMEOUT))
        .and_then(|b| b.build())
        .map_err(|e| format!("Couldn't connect to the session bus: {e}"))
}

/// Whether the daemon runs (asked of the bus, so a daemon that is not running is not started by the asking).
pub fn running(bus: &Connection) -> bool {
    let Ok(dbus) = zbus::blocking::fdo::DBusProxy::new(bus) else { return false };
    zbus::names::BusName::try_from(BUS).ok().and_then(|n| dbus.name_has_owner(n).ok()).unwrap_or(false)
}

fn object<'a>(bus: &'a Connection, path: &'a str, iface: &'a str) -> Result<Proxy<'a>, String> {
    proxy::Builder::new(bus)
        .destination(BUS)
        .and_then(|b| b.path(path))
        .and_then(|b| b.interface(iface))
        .map(|b| b.cache_properties(CacheProperties::No))
        .and_then(|b| b.build())
        .map_err(|e| e.to_string())
}

fn call<R>(bus: &Connection, id: &str, iface: &str, method: &str) -> Option<R>
where
    R: for<'d> zbus::zvariant::DynamicDeserialize<'d>,
{
    let p = path(id);
    let o = object(bus, &p, iface).ok()?;
    o.call(method, &()).ok()
}

/// The interfaces in an introspection, each with its methods. OpenRazer's introspection is python-dbus's plain XML: the names
/// are read from `<interface name="...">` and `<method name="...">`, nothing else.
pub fn interfaces(xml: &str) -> BTreeMap<String, BTreeSet<String>> {
    let mut out: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut current: Option<String> = None;
    let name = |tag: &str| tag.split("name=\"").nth(1).and_then(|r| r.split('"').next()).map(str::to_string);
    for tag in xml.split('<').skip(1) {
        if tag.starts_with("interface ") {
            current = name(tag);
            if let Some(i) = &current {
                out.entry(i.clone()).or_default();
            }
        } else if tag.starts_with("/interface") {
            current = None;
        } else if tag.starts_with("method ") {
            if let (Some(i), Some(m)) = (&current, name(tag)) {
                out.entry(i.clone()).or_default().insert(m);
            }
        }
    }
    out
}

/// Every device the daemon lists, with what each offers and its state now. A device that does not answer is left out.
pub fn list_on(bus: &Connection) -> Result<Vec<Device>, String> {
    let ids: Vec<String> = object(bus, ROOT, "razer.devices")?.call("getDevices", &()).map_err(|e| e.to_string())?;
    Ok(ids.iter().filter(|id| id_ok(id)).filter_map(|id| read_device(bus, id)).collect())
}

fn read_device(bus: &Connection, id: &str) -> Option<Device> {
    let xml: String = call(bus, id, "org.freedesktop.DBus.Introspectable", "Introspect")?;
    let ifaces = interfaces(&xml);
    let has = |iface: &str, method: &str| ifaces.get(iface).is_some_and(|m| m.contains(method));
    let misc = "razer.device.misc";
    let name: String = call(bus, id, misc, "getDeviceName").unwrap_or_else(|| "Razer device".into());
    let kind: String = call(bus, id, misc, "getDeviceType").unwrap_or_default();
    let mut zones = vec![];
    for z in ZoneKind::ALL {
        let (bi, ei) = (z.brightness_iface(), z.effects_iface());
        let brightness = if has(bi, &z.method("getBrightness")) { call::<f64>(bus, id, bi, &z.method("getBrightness")) } else { None };
        let offered = |c: Colours| -> Vec<Effect> {
            Effect::ALL.into_iter().filter(|e| e.setter_for(c).is_some_and(|s| has(e.iface(z), &z.method(s)))).collect()
        };
        let effects = offered(Colours::One);
        if brightness.is_none() && effects.is_empty() {
            continue;
        }
        // a second colour or random ones only for an effect the zone has with one
        let (two, random) = (offered(Colours::Two), offered(Colours::Random));
        let (two, random) =
            (two.into_iter().filter(|e| effects.contains(e)).collect(), random.into_iter().filter(|e| effects.contains(e)).collect());
        let running = if has(ei, &z.method("getEffect")) {
            call::<String>(bus, id, ei, &z.method("getEffect")).and_then(|n| Effect::from_name(&n))
        } else {
            None
        };
        let (effect, colours) = (running.map(|r| r.0), running.map(|r| r.1).unwrap_or_default());
        let colors: Vec<u8> = if has(ei, &z.method("getEffectColors")) {
            call(bus, id, ei, &z.method("getEffectColors")).unwrap_or_default()
        } else {
            vec![]
        };
        let color = match colors.as_slice() {
            [r, g, b, ..] => [*r, *g, *b],
            _ => [0, 255, 0],
        };
        let color2 = match colors.as_slice() {
            [_, _, _, r, g, b, ..] => [*r, *g, *b],
            _ => [0; 3],
        };
        let number = |method: &str| if has(ei, &z.method(method)) { call::<i32>(bus, id, ei, &z.method(method)) } else { None };
        let (speed, wave_dir) = (number("getEffectSpeed"), number("getWaveDir"));
        let brightness = brightness.map(|b| b.clamp(0.0, 100.0));
        zones.push(Zone { kind: z, brightness, effects, effect, color, colours, color2, two, random, speed, wave_dir });
    }
    let dpi = if has("razer.device.dpi", "getDPI") && has("razer.device.dpi", "setDPI") {
        let now: Vec<i32> = call(bus, id, "razer.device.dpi", "getDPI").unwrap_or_default();
        let max: i32 = if has("razer.device.dpi", "maxDPI") { call(bus, id, "razer.device.dpi", "maxDPI").unwrap_or(16000) } else { 16000 };
        match now.as_slice() {
            [x, y, ..] if *x > 0 => Some(Dpi { x: *x as u32, y: (*y).max(1) as u32, max: max.max(*x) as u32 }),
            [x] if *x > 0 => Some(Dpi { x: *x as u32, y: *x as u32, max: max.max(*x) as u32 }),
            _ => None,
        }
    } else {
        None
    };
    let poll = if has(misc, "getPollRate") && has(misc, "setPollRate") {
        let now: Option<i32> = call(bus, id, misc, "getPollRate");
        let mut rates: Vec<u32> = if has(misc, "getSupportedPollRates") {
            call::<Vec<u16>>(bus, id, misc, "getSupportedPollRates").unwrap_or_default().into_iter().map(u32::from).collect()
        } else {
            vec![]
        };
        if rates.is_empty() {
            rates = POLL_RATES.to_vec();
        }
        now.filter(|n| *n > 0).map(|n| {
            if !rates.contains(&(n as u32)) {
                rates.push(n as u32);
                rates.sort_unstable();
            }
            (n as u32, rates)
        })
    } else {
        None
    };
    let battery = if has("razer.device.power", "getBattery") {
        let pct: Option<f64> = call(bus, id, "razer.device.power", "getBattery");
        let charging: bool = if has("razer.device.power", "isCharging") {
            call(bus, id, "razer.device.power", "isCharging").unwrap_or(false)
        } else {
            false
        };
        // 0 is what a wired device without a battery reading says
        pct.filter(|p| *p > 0.0).map(|p| (p.clamp(0.0, 100.0), charging))
    } else {
        None
    };
    let chroma = "razer.device.lighting.chroma";
    let matrix = if has(misc, "getMatrixDimensions") && has(chroma, "setKeyRow") && has(chroma, "setCustom") {
        let dims: Vec<i32> = call(bus, id, misc, "getMatrixDimensions").unwrap_or_default();
        match dims.as_slice() {
            [rows, cols] if (1..=MAX_ROWS).contains(rows) && (1..=MAX_COLS).contains(cols) => Some((*rows as u8, *cols as u8)),
            _ => None,
        }
    } else {
        None
    };
    Some(Device { id: id.to_string(), name, kind, zones, dpi, poll, battery, matrix })
}

/// The largest frame taken (OpenRazer's largest keyboards are 9 x 25): anything beyond is not a device's.
const MAX_ROWS: i32 = 16;
const MAX_COLS: i32 = 64;

/// Shows one frame on a device that takes them (`Device::matrix`): `frame` is OpenRazer's `setKeyRow` bytes (draw.rs makes
/// them), then `setCustom` puts it on the lights, as OpenRazer's own ripple does for each of its frames.
pub fn draw_on(bus: &Connection, id: &str, frame: &[u8]) -> Result<(), String> {
    if !id_ok(id) {
        return Err("That isn't a valid Razer device name.".into());
    }
    let p = path(id);
    let o = object(bus, &p, "razer.device.lighting.chroma")?;
    o.call::<_, _, ()>("setKeyRow", &(frame,))
        .and_then(|()| o.call::<_, _, ()>("setCustom", &()))
        .map_err(|e| format!("The device didn't accept the frame: {e}"))
}

/// Turns OpenRazer's own syncing of effects across devices off, when it is on (only in the running daemon: its settings file
/// is left alone, and a daemon that starts again turns it on again). True when it was on.
pub fn unsync(bus: &Connection) -> Result<bool, String> {
    let o = object(bus, ROOT, "razer.devices")?;
    let on: bool = o.call("getSyncEffects", &()).map_err(|e| e.to_string())?;
    if on {
        o.call::<_, _, ()>("syncEffects", &(false,)).map_err(|e| e.to_string())?;
    }
    Ok(on)
}

/// Makes one change on one device.
pub fn apply_on(bus: &Connection, id: &str, change: &Change) -> Result<(), String> {
    if !id_ok(id) {
        return Err("That isn't a valid Razer device name.".into());
    }
    let p = path(id);
    let r = match change {
        Change::Brightness(z, b) => {
            let b = b.clamp(0.0, 100.0);
            object(bus, &p, z.brightness_iface())?.call::<_, _, ()>(z.method("setBrightness").as_str(), &(b,))
        }
        Change::Effect(z, e, paint, motion) => {
            let Some(setter) = e.setter_for(paint.colours) else {
                return Err(format!("{} doesn't support those colors.", e.label()));
            };
            let o = object(bus, &p, e.iface(*z))?;
            let m = z.method(setter);
            let ([r, g, b], [r2, g2, b2], speed) = (paint.first, paint.second, motion.speed_number());
            match (e, paint.colours) {
                (Effect::Wave, _) => o.call::<_, _, ()>(m.as_str(), &(motion.wave_number(),)),
                (Effect::Off | Effect::Spectrum, _) => o.call::<_, _, ()>(m.as_str(), &()),
                (Effect::Breathing, Colours::Two) => o.call::<_, _, ()>(m.as_str(), &(r, g, b, r2, g2, b2)),
                (Effect::Breathing, Colours::Random) => o.call::<_, _, ()>(m.as_str(), &()),
                (Effect::Static | Effect::Breathing, _) => o.call::<_, _, ()>(m.as_str(), &(r, g, b)),
                (Effect::Starlight, Colours::Two) => o.call::<_, _, ()>(m.as_str(), &(r, g, b, r2, g2, b2, speed)),
                (Effect::Starlight, Colours::Random) => o.call::<_, _, ()>(m.as_str(), &(speed,)),
                (Effect::Reactive | Effect::Starlight, _) => o.call::<_, _, ()>(m.as_str(), &(r, g, b, speed)),
                // the ring's refresh, in seconds: the daemon's own usual value
                (Effect::Ripple, Colours::Random) => o.call::<_, _, ()>(m.as_str(), &(RIPPLE_REFRESH,)),
                (Effect::Ripple, _) => o.call::<_, _, ()>(m.as_str(), &(r, g, b, RIPPLE_REFRESH)),
            }
        }
        Change::Dpi(d) => {
            let d = (*d).clamp(100, u16::MAX as u32) as u16;
            object(bus, &p, "razer.device.dpi")?.call::<_, _, ()>("setDPI", &(d, d))
        }
        Change::Poll(r) => {
            let r = (*r).clamp(1, u16::MAX as u32) as u16;
            object(bus, &p, "razer.device.misc")?.call::<_, _, ()>("setPollRate", &(r,))
        }
    };
    r.map_err(|e| format!("The device didn't accept the change: {e}"))
}

#[cfg(test)]
pub(crate) mod tests {
    //! A made-up OpenRazer daemon on a private peer-to-peer D-Bus connection (a socket pair in this process): no bus, no real
    //! daemon, no device is touched. A keyboard (the whole device: brightness, every effect, breathing and stars also in two
    //! colours and random ones, the ripple on its own interface with random colours) and a mouse (logo and scroll wheel zones
    //! without breathing, DPI, polling rate, battery), as the daemon offers them (read from OpenRazer 3.12's source).
    use super::*;
    use std::sync::{Arc, Mutex};

    pub(crate) type Log = Arc<Mutex<Vec<String>>>;

    /// The daemon itself: its devices, and its syncing of effects (on, as OpenRazer starts by default).
    struct Devices(Arc<Mutex<bool>>);

    #[zbus::interface(name = "razer.devices")]
    impl Devices {
        #[zbus(name = "getDevices")]
        fn get_devices(&self) -> Vec<String> {
            vec!["KBD0001".into(), "MSE0001".into(), "bad/../id".into()]
        }
        #[zbus(name = "getSyncEffects")]
        fn get_sync_effects(&self) -> bool {
            *self.0.lock().unwrap()
        }
        #[zbus(name = "syncEffects")]
        fn sync_effects(&self, on: bool) {
            *self.0.lock().unwrap() = on;
        }
    }

    struct Misc {
        name: &'static str,
        kind: &'static str,
        log: Log,
    }

    #[zbus::interface(name = "razer.device.misc")]
    impl Misc {
        #[zbus(name = "getDeviceName")]
        fn get_device_name(&self) -> String {
            self.name.into()
        }
        #[zbus(name = "getDeviceType")]
        fn get_device_type(&self) -> String {
            self.kind.into()
        }
        #[zbus(name = "getPollRate")]
        fn get_poll_rate(&self) -> i32 {
            500
        }
        #[zbus(name = "setPollRate")]
        fn set_poll_rate(&self, rate: u16) {
            self.log.lock().unwrap().push(format!("setPollRate {rate}"));
        }
        #[zbus(name = "getMatrixDimensions")]
        fn get_matrix_dimensions(&self) -> Vec<i32> {
            vec![1, 13]
        }
    }

    /// The mouse's whole-device lighting: frames only (its effects are on its logo and wheel here).
    struct Frames(Log);

    #[zbus::interface(name = "razer.device.lighting.chroma")]
    impl Frames {
        #[zbus(name = "setKeyRow")]
        fn set_key_row(&self, frame: Vec<u8>) {
            self.0.lock().unwrap().push(format!("setKeyRow {} {:?}", frame.len(), &frame[..frame.len().min(3)]));
        }
        #[zbus(name = "setCustom")]
        fn set_custom(&self) {
            self.0.lock().unwrap().push("setCustom".into());
        }
    }

    /// The keyboard's own misc: no polling rate.
    struct KbdMisc;

    #[zbus::interface(name = "razer.device.misc")]
    impl KbdMisc {
        #[zbus(name = "getDeviceName")]
        fn get_device_name(&self) -> String {
            "Example Keyboard".into()
        }
        #[zbus(name = "getDeviceType")]
        fn get_device_type(&self) -> String {
            "keyboard".into()
        }
        #[zbus(name = "getMatrixDimensions")]
        fn get_matrix_dimensions(&self) -> Vec<i32> {
            vec![6, 22]
        }
    }

    struct Brightness(Log);

    #[zbus::interface(name = "razer.device.lighting.brightness")]
    impl Brightness {
        #[zbus(name = "getBrightness")]
        fn get_brightness(&self) -> f64 {
            80.0
        }
        #[zbus(name = "setBrightness")]
        fn set_brightness(&self, b: f64) {
            self.0.lock().unwrap().push(format!("setBrightness {b}"));
        }
    }

    struct Chroma(Log);

    #[zbus::interface(name = "razer.device.lighting.chroma")]
    impl Chroma {
        #[zbus(name = "getEffect")]
        fn get_effect(&self) -> String {
            "breathSingle".into()
        }
        #[zbus(name = "getEffectColors")]
        fn get_effect_colors(&self) -> Vec<u8> {
            vec![255, 0, 128, 1, 2, 3, 0, 0, 0]
        }
        #[zbus(name = "setNone")]
        fn set_none(&self) {
            self.0.lock().unwrap().push("setNone".into());
        }
        #[zbus(name = "setStatic")]
        fn set_static(&self, r: u8, g: u8, b: u8) {
            self.0.lock().unwrap().push(format!("setStatic {r} {g} {b}"));
        }
        #[zbus(name = "setSpectrum")]
        fn set_spectrum(&self) {
            self.0.lock().unwrap().push("setSpectrum".into());
        }
        #[zbus(name = "setBreathSingle")]
        fn set_breath_single(&self, r: u8, g: u8, b: u8) {
            self.0.lock().unwrap().push(format!("setBreathSingle {r} {g} {b}"));
        }
        #[zbus(name = "setBreathDual")]
        fn set_breath_dual(&self, r: u8, g: u8, b: u8, r2: u8, g2: u8, b2: u8) {
            self.0.lock().unwrap().push(format!("setBreathDual {r} {g} {b} {r2} {g2} {b2}"));
        }
        #[zbus(name = "setBreathRandom")]
        fn set_breath_random(&self) {
            self.0.lock().unwrap().push("setBreathRandom".into());
        }
        #[zbus(name = "setWave")]
        fn set_wave(&self, d: i32) {
            self.0.lock().unwrap().push(format!("setWave {d}"));
        }
        #[zbus(name = "setReactive")]
        fn set_reactive(&self, r: u8, g: u8, b: u8, speed: u8) {
            self.0.lock().unwrap().push(format!("setReactive {r} {g} {b} {speed}"));
        }
        #[zbus(name = "setStarlightSingle")]
        fn set_starlight_single(&self, r: u8, g: u8, b: u8, speed: u8) {
            self.0.lock().unwrap().push(format!("setStarlightSingle {r} {g} {b} {speed}"));
        }
        // OpenRazer's own signature: two colours and the speed, one byte each
        #[allow(clippy::too_many_arguments)]
        #[zbus(name = "setStarlightDual")]
        fn set_starlight_dual(&self, r: u8, g: u8, b: u8, r2: u8, g2: u8, b2: u8, speed: u8) {
            self.0.lock().unwrap().push(format!("setStarlightDual {r} {g} {b} {r2} {g2} {b2} {speed}"));
        }
        #[zbus(name = "setStarlightRandom")]
        fn set_starlight_random(&self, speed: u8) {
            self.0.lock().unwrap().push(format!("setStarlightRandom {speed}"));
        }
        #[zbus(name = "getEffectSpeed")]
        fn get_effect_speed(&self) -> i32 {
            2
        }
        #[zbus(name = "getWaveDir")]
        fn get_wave_dir(&self) -> i32 {
            1
        }
        #[zbus(name = "setKeyRow")]
        fn set_key_row(&self, frame: Vec<u8>) {
            self.0.lock().unwrap().push(format!("setKeyRow {} {:?}", frame.len(), &frame[..frame.len().min(3)]));
        }
        #[zbus(name = "setCustom")]
        fn set_custom(&self) {
            self.0.lock().unwrap().push("setCustom".into());
        }
    }

    /// The daemon's own drawings (OpenRazer puts the ripple here, not on `.chroma`).
    struct Custom(Log);

    #[zbus::interface(name = "razer.device.lighting.custom")]
    impl Custom {
        #[zbus(name = "setRipple")]
        fn set_ripple(&self, r: u8, g: u8, b: u8, refresh: f64) {
            self.0.lock().unwrap().push(format!("setRipple {r} {g} {b} {refresh}"));
        }
        #[zbus(name = "setRippleRandomColour")]
        fn set_ripple_random(&self, refresh: f64) {
            self.0.lock().unwrap().push(format!("setRippleRandomColour {refresh}"));
        }
    }

    struct Logo(Log);

    #[zbus::interface(name = "razer.device.lighting.logo")]
    impl Logo {
        #[zbus(name = "getLogoBrightness")]
        fn get_logo_brightness(&self) -> f64 {
            40.0
        }
        #[zbus(name = "setLogoBrightness")]
        fn set_logo_brightness(&self, b: f64) {
            self.0.lock().unwrap().push(format!("setLogoBrightness {b}"));
        }
        #[zbus(name = "getLogoEffect")]
        fn get_logo_effect(&self) -> String {
            "static".into()
        }
        #[zbus(name = "getLogoEffectColors")]
        fn get_logo_effect_colors(&self) -> Vec<u8> {
            vec![0, 200, 255]
        }
        #[zbus(name = "setLogoStatic")]
        fn set_logo_static(&self, r: u8, g: u8, b: u8) {
            self.0.lock().unwrap().push(format!("setLogoStatic {r} {g} {b}"));
        }
        #[zbus(name = "setLogoNone")]
        fn set_logo_none(&self) {
            self.0.lock().unwrap().push("setLogoNone".into());
        }
        #[zbus(name = "setLogoSpectrum")]
        fn set_logo_spectrum(&self) {}
    }

    struct Scroll;

    #[zbus::interface(name = "razer.device.lighting.scroll")]
    impl Scroll {
        #[zbus(name = "getScrollBrightness")]
        fn get_scroll_brightness(&self) -> f64 {
            0.0
        }
        #[zbus(name = "setScrollBrightness")]
        fn set_scroll_brightness(&self, _b: f64) {}
        #[zbus(name = "getScrollEffect")]
        fn get_scroll_effect(&self) -> String {
            "wheel".into()
        }
        #[zbus(name = "setScrollWave")]
        fn set_scroll_wave(&self, _d: i32) {}
    }

    struct DpiIface(Log);

    #[zbus::interface(name = "razer.device.dpi")]
    impl DpiIface {
        #[zbus(name = "getDPI")]
        fn get_dpi(&self) -> Vec<i32> {
            vec![1600, 1600]
        }
        #[zbus(name = "setDPI")]
        fn set_dpi(&self, x: u16, y: u16) {
            self.0.lock().unwrap().push(format!("setDPI {x} {y}"));
        }
        #[zbus(name = "maxDPI")]
        fn max_dpi(&self) -> i32 {
            30000
        }
    }

    struct Power;

    #[zbus::interface(name = "razer.device.power")]
    impl Power {
        #[zbus(name = "getBattery")]
        fn get_battery(&self) -> f64 {
            73.0
        }
        #[zbus(name = "isCharging")]
        fn is_charging(&self) -> bool {
            true
        }
    }

    /// A daemon that never answers in time: its getDevices sleeps longer than the time limit.
    struct Slow;

    #[zbus::interface(name = "razer.devices")]
    impl Slow {
        #[zbus(name = "getDevices")]
        async fn get_devices(&self) -> Vec<String> {
            std::thread::sleep(Duration::from_millis(600));
            vec![]
        }
    }

    pub(crate) struct World {
        pub bus: Connection,
        _server: Connection,
        pub log: Log,
        /// The daemon's syncing of effects.
        pub sync: Arc<Mutex<bool>>,
    }

    // unix_stream: deprecated only because a build with zbus's tokio feature would lack it, and this one has no tokio
    #[allow(deprecated)]
    pub(crate) fn world() -> World {
        let (a, b) = std::os::unix::net::UnixStream::pair().unwrap();
        let log: Log = Arc::default();
        let sync = Arc::new(Mutex::new(true));
        let (l, on) = (log.clone(), sync.clone());
        let server = std::thread::spawn(move || {
            let kbd = "/org/razer/device/KBD0001";
            let mse = "/org/razer/device/MSE0001";
            zbus::blocking::connection::Builder::unix_stream(a)
                .server(zbus::Guid::generate())
                .unwrap()
                .p2p()
                .serve_at(ROOT, Devices(on))
                .unwrap()
                .serve_at(kbd, KbdMisc)
                .unwrap()
                .serve_at(kbd, Brightness(l.clone()))
                .unwrap()
                .serve_at(kbd, Chroma(l.clone()))
                .unwrap()
                .serve_at(kbd, Custom(l.clone()))
                .unwrap()
                .serve_at(mse, Misc { name: "Example Mouse", kind: "mouse", log: l.clone() })
                .unwrap()
                .serve_at(mse, Logo(l.clone()))
                .unwrap()
                .serve_at(mse, Scroll)
                .unwrap()
                .serve_at(mse, DpiIface(l.clone()))
                .unwrap()
                .serve_at(mse, Power)
                .unwrap()
                .serve_at(mse, Frames(l.clone()))
                .unwrap()
                .build()
                .unwrap()
        });
        let bus = zbus::blocking::connection::Builder::unix_stream(b).p2p().method_timeout(TIMEOUT).build().unwrap();
        World { bus, _server: server.join().unwrap(), log, sync }
    }

    #[test]
    fn devices_and_what_each_offers_are_read() {
        let w = world();
        let list = list_on(&w.bus).unwrap();
        assert_eq!(list.len(), 2, "a name that may not go into a path is never asked");
        let kbd = &list[0];
        assert_eq!(
            (kbd.name.as_str(), kbd.kind.as_str(), kbd.dpi.as_ref(), kbd.poll.as_ref()),
            ("Example Keyboard", "keyboard", None, None)
        );
        assert!(kbd.is_keyboard_side());
        assert_eq!(kbd.zones.len(), 1);
        let z = &kbd.zones[0];
        assert_eq!((z.kind, z.brightness, z.effect, z.color), (ZoneKind::Main, Some(80.0), Some(Effect::Breathing), [255, 0, 128]));
        assert_eq!(z.effects, Effect::ALL, "every effect the device has, in order (the ripple from its own interface)");
        assert_eq!(z.two, [Effect::Breathing, Effect::Starlight], "with two colours");
        assert_eq!(z.random, [Effect::Breathing, Effect::Starlight, Effect::Ripple], "with random ones");
        assert_eq!((z.colours, z.color2), (Colours::One, [1, 2, 3]), "breathSingle; the second of the colours it keeps");
        assert_eq!((z.speed, z.wave_dir), (Some(2), Some(1)), "the running effect's speed and a wave's way, as the device numbers them");

        let mouse = &list[1];
        assert!(mouse.is_mouse_side());
        assert_eq!(mouse.dpi, Some(Dpi { x: 1600, y: 1600, max: 30000 }));
        assert_eq!(mouse.poll, Some((500, vec![125, 500, 1000])), "the usual rates when the device lists none");
        assert_eq!(mouse.battery, Some((73.0, true)));
        let kinds: Vec<ZoneKind> = mouse.zones.iter().map(|z| z.kind).collect();
        assert_eq!(kinds, [ZoneKind::Logo, ZoneKind::Scroll]);
        let logo = &mouse.zones[0];
        assert_eq!(logo.effects, [Effect::Off, Effect::Static, Effect::Spectrum], "no breathing where the device has none");
        assert_eq!((logo.effect, logo.color, logo.brightness), (Some(Effect::Static), [0, 200, 255], Some(40.0)));
        assert_eq!((logo.speed, logo.wave_dir), (None, None), "a zone that tells neither");
        assert!(logo.two.is_empty() && logo.random.is_empty());
        assert_eq!((kbd.matrix, mouse.matrix), (Some((6, 22)), Some((1, 13))), "the frames each takes: rows and columns");
        let scroll = &mouse.zones[1];
        assert_eq!((scroll.effects.as_slice(), scroll.effect, scroll.brightness), ([Effect::Wave].as_slice(), None, Some(0.0)));
    }

    #[test]
    fn a_zone_shows_an_effect_only_with_its_colour_speed_and_way() {
        let z = |effect, color, speed, wave_dir| Zone {
            kind: ZoneKind::Main,
            brightness: None,
            effects: vec![],
            effect: Some(effect),
            color,
            colours: Colours::One,
            color2: [0; 3],
            two: vec![],
            random: vec![],
            speed,
            wave_dir,
        };
        let one = Paint::one;
        let (m, fast, left) =
            (Motion::default(), Motion { speed: Speed::Fast, leftwards: false }, Motion { speed: Speed::Medium, leftwards: true });
        assert!(z(Effect::Static, [1, 2, 3], None, None).shows(Effect::Static, one([1, 2, 3]), fast), "one colour has no speed");
        assert!(!z(Effect::Static, [1, 2, 3], None, None).shows(Effect::Static, one([3, 2, 1]), m));
        assert!(z(Effect::Spectrum, [0; 3], None, None).shows(Effect::Spectrum, one([9; 3]), m), "no colour of its own");
        assert!(z(Effect::Reactive, [1; 3], Some(2), None).shows(Effect::Reactive, one([1; 3]), m));
        assert!(!z(Effect::Reactive, [1; 3], Some(2), None).shows(Effect::Reactive, one([1; 3]), fast), "another speed");
        assert!(!z(Effect::Starlight, [1; 3], None, None).shows(Effect::Starlight, one([1; 3]), m), "a speed it does not tell is sent");
        assert!(z(Effect::Wave, [0; 3], None, Some(1)).shows(Effect::Wave, one([5; 3]), m));
        assert!(!z(Effect::Wave, [0; 3], None, Some(1)).shows(Effect::Wave, one([5; 3]), left), "the other way");
        assert!(z(Effect::Ripple, [1; 3], None, None).shows(Effect::Ripple, one([1; 3]), fast), "a ripple has no speed here");
        assert_eq!((fast.speed_number(), m.speed_number(), Motion { speed: Speed::Slow, leftwards: false }.speed_number()), (1, 2, 3));
        assert_eq!((m.wave_number(), left.wave_number()), (1, 2));
        // two colours: both must match, and the zone must run them as two; random ones need no colour
        let two = Paint { colours: Colours::Two, first: [1; 3], second: [2; 3] };
        let mut dual = z(Effect::Breathing, [1; 3], None, None);
        assert!(!dual.shows(Effect::Breathing, two, m), "it breathes in one colour");
        dual.colours = Colours::Two;
        assert!(!dual.shows(Effect::Breathing, two, m), "the second colour differs");
        dual.color2 = [2; 3];
        assert!(dual.shows(Effect::Breathing, two, m));
        assert!(!dual.shows(Effect::Breathing, one([1; 3]), m), "one colour asked, two shown");
        let random = Paint { colours: Colours::Random, first: [9; 3], second: [8; 3] };
        dual.colours = Colours::Random;
        assert!(dual.shows(Effect::Breathing, random, m), "random ones: the colours kept do not matter");
    }

    #[test]
    fn changes_reach_the_right_zone() {
        let w = world();
        apply_on(&w.bus, "KBD0001", &Change::Brightness(ZoneKind::Main, 55.0)).unwrap();
        apply_on(&w.bus, "KBD0001", &Change::Effect(ZoneKind::Main, Effect::Static, Paint::one([1, 2, 3]), Motion::default())).unwrap();
        apply_on(&w.bus, "KBD0001", &Change::Effect(ZoneKind::Main, Effect::Breathing, Paint::one([4, 5, 6]), Motion::default())).unwrap();
        apply_on(&w.bus, "KBD0001", &Change::Effect(ZoneKind::Main, Effect::Wave, Paint::one([0, 0, 0]), Motion::default())).unwrap();
        apply_on(&w.bus, "KBD0001", &Change::Effect(ZoneKind::Main, Effect::Off, Paint::one([0, 0, 0]), Motion::default())).unwrap();
        // a wave the other way, and the effects with a speed: OpenRazer's 1 is the fastest
        let (fast, slow, left) = (
            Motion { speed: Speed::Fast, leftwards: false },
            Motion { speed: Speed::Slow, leftwards: false },
            Motion { speed: Speed::Medium, leftwards: true },
        );
        apply_on(&w.bus, "KBD0001", &Change::Effect(ZoneKind::Main, Effect::Wave, Paint::one([0, 0, 0]), left)).unwrap();
        apply_on(&w.bus, "KBD0001", &Change::Effect(ZoneKind::Main, Effect::Reactive, Paint::one([1, 2, 3]), fast)).unwrap();
        apply_on(&w.bus, "KBD0001", &Change::Effect(ZoneKind::Main, Effect::Starlight, Paint::one([4, 5, 6]), slow)).unwrap();
        apply_on(&w.bus, "KBD0001", &Change::Effect(ZoneKind::Main, Effect::Starlight, Paint::one([4, 5, 6]), Motion::default())).unwrap();
        apply_on(&w.bus, "KBD0001", &Change::Effect(ZoneKind::Main, Effect::Ripple, Paint::one([7, 8, 9]), Motion::default())).unwrap();
        // two colours and random ones
        let two = Paint { colours: Colours::Two, first: [1, 2, 3], second: [4, 5, 6] };
        let random = Paint { colours: Colours::Random, ..two };
        apply_on(&w.bus, "KBD0001", &Change::Effect(ZoneKind::Main, Effect::Breathing, two, Motion::default())).unwrap();
        apply_on(&w.bus, "KBD0001", &Change::Effect(ZoneKind::Main, Effect::Breathing, random, Motion::default())).unwrap();
        apply_on(&w.bus, "KBD0001", &Change::Effect(ZoneKind::Main, Effect::Starlight, two, fast)).unwrap();
        apply_on(&w.bus, "KBD0001", &Change::Effect(ZoneKind::Main, Effect::Starlight, random, slow)).unwrap();
        apply_on(&w.bus, "KBD0001", &Change::Effect(ZoneKind::Main, Effect::Ripple, random, Motion::default())).unwrap();
        apply_on(&w.bus, "MSE0001", &Change::Brightness(ZoneKind::Logo, 250.0)).unwrap();
        apply_on(&w.bus, "MSE0001", &Change::Effect(ZoneKind::Logo, Effect::Static, Paint::one([9, 8, 7]), Motion::default())).unwrap();
        apply_on(&w.bus, "MSE0001", &Change::Dpi(3200)).unwrap();
        apply_on(&w.bus, "MSE0001", &Change::Poll(1000)).unwrap();
        assert_eq!(
            *w.log.lock().unwrap(),
            [
                "setBrightness 55",
                "setStatic 1 2 3",
                "setBreathSingle 4 5 6",
                "setWave 1",
                "setNone",
                "setWave 2",
                "setReactive 1 2 3 1",
                "setStarlightSingle 4 5 6 3",
                "setStarlightSingle 4 5 6 2",
                "setRipple 7 8 9 0.05",
                "setBreathDual 1 2 3 4 5 6",
                "setBreathRandom",
                "setStarlightDual 1 2 3 4 5 6 1",
                "setStarlightRandom 3",
                "setRippleRandomColour 0.05",
                "setLogoBrightness 100",
                "setLogoStatic 9 8 7",
                "setDPI 3200 3200",
                "setPollRate 1000",
            ]
        );
        assert!(
            apply_on(&w.bus, "MSE0001", &Change::Effect(ZoneKind::Logo, Effect::Breathing, Paint::one([1, 1, 1]), Motion::default()))
                .is_err(),
            "not offered"
        );
        assert!(apply_on(&w.bus, "../x", &Change::Dpi(800)).is_err());
        assert!(
            apply_on(&w.bus, "KBD0001", &Change::Effect(ZoneKind::Main, Effect::Reactive, two, Motion::default())).is_err(),
            "reactive has one colour only"
        );
    }

    #[test]
    fn a_frame_goes_to_the_device_then_is_shown() {
        let w = world();
        draw_on(&w.bus, "MSE0001", &[0, 0, 12, 1, 2, 3]).unwrap();
        draw_on(&w.bus, "KBD0001", &[5, 0, 21, 9, 9, 9]).unwrap();
        assert_eq!(*w.log.lock().unwrap(), ["setKeyRow 6 [0, 0, 12]", "setCustom", "setKeyRow 6 [5, 0, 21]", "setCustom"]);
        assert!(draw_on(&w.bus, "../x", &[0, 0, 0]).is_err());
        assert!(draw_on(&w.bus, "NONE0001", &[0, 0, 0]).is_err(), "a device that is gone");
    }

    #[test]
    fn openrazers_own_syncing_is_turned_off() {
        let w = world();
        assert_eq!(unsync(&w.bus), Ok(true), "it was on, as the daemon starts");
        assert!(!*w.sync.lock().unwrap());
        assert_eq!(unsync(&w.bus), Ok(false), "off already: nothing sent");
    }

    #[test]
    #[allow(deprecated)]
    fn a_daemon_that_hangs_holds_nothing_up() {
        let (a, b) = std::os::unix::net::UnixStream::pair().unwrap();
        let server = std::thread::spawn(move || {
            zbus::blocking::connection::Builder::unix_stream(a)
                .server(zbus::Guid::generate())
                .unwrap()
                .p2p()
                .serve_at(ROOT, Slow)
                .unwrap()
                .build()
                .unwrap()
        });
        let bus = zbus::blocking::connection::Builder::unix_stream(b).p2p().method_timeout(Duration::from_millis(150)).build().unwrap();
        let _server = server.join().unwrap();
        let start = std::time::Instant::now();
        assert!(list_on(&bus).is_err());
        assert!(start.elapsed() < Duration::from_millis(550), "the call gave up at its time limit");
    }

    #[test]
    fn introspection_is_read_for_names_only() {
        let xml = r#"<!DOCTYPE node PUBLIC "-//freedesktop//DTD D-BUS Object Introspection 1.0//EN" "x">
<node name="/org/razer/device/X"><interface name="razer.device.lighting.logo"><method name="setLogoStatic"><arg direction="in" type="y" name="red" /></method>
<method name="getLogoBrightness"><arg direction="out" type="d" /></method></interface>
<interface name="razer.device.misc"><method name="getDeviceName"><arg direction="out" type="s" /></method></interface></node>"#;
        let i = interfaces(xml);
        assert_eq!(i["razer.device.lighting.logo"].iter().collect::<Vec<_>>(), ["getLogoBrightness", "setLogoStatic"]);
        assert!(i["razer.device.misc"].contains("getDeviceName"));
        assert_eq!(ZoneKind::Scroll.method("setStatic"), "setScrollStatic");
        assert_eq!(ZoneKind::Main.method("getBrightness"), "getBrightness");
        assert_eq!(ZoneKind::Logo.method("getEffectColors"), "getLogoEffectColors");
    }
}

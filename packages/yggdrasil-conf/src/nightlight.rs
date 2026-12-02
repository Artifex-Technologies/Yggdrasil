//! Night Light: the screen's warm tint, in Yggdrasil's own code (YGG-219: hyprsunset, of the Hyprland project, did it until
//! 2026-12-01). The notch's Controls tile turns it on and off and drops down its settings; Settings > Displays has the same
//! ones. Both run the same code from here.
//!
//! What it shows at any moment is worked out from the settings and the clock (`shown`): without a schedule the light is on or
//! off as it was left; with one it is on from the turn-on time to the turn-off time, easing in and out over `minutes` when
//! the fade is on (evenly in mireds, so every minute is the same perceived shift; the idea from omarchy-nightlight, MIT,
//! (c) 2026 Jeremy Langer). Switched by hand during a schedule, it stays as it was switched until the schedule would next
//! change it ("On until 07:00", "Off until 20:00"), kept in the state folder so it outlasts the program that switched it.
//!
//! The tint is a colour matrix the compositor puts into each screen's gamma table (packages/compositor/src/ctm.rs): its
//! control socket's `ctm set`, sent through yggdrasil-wm by the caller of `spawn`. One thread does it (`spawn`): it sends the
//! matrix when it changes and writes the settings a moment after the last change. Between those it sleeps until the clock
//! next changes the light (`next_change`: a turn-on or turn-off, each minute of a fade, the end of a hand switch; at most an
//! hour, for a time zone's summer time), on a wall-clock timer that also fires after a suspend, or until the other program
//! (the notch or Settings) writes the files (inotify) or the time zone changes. Without a schedule it only waits; nothing is
//! started and nothing else runs (YGG-217: it looked every minute until 2026-12-01).
//!
//! The settings are kept in `~/.config/yggdrasil/nightlight.conf` (`key = value` lines); the old hyprsunset.conf's are read
//! once when that file is not there yet.

use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Sender, TryRecvError};
use std::sync::Arc;
use std::time::Duration;

/// Daylight: no tint.
pub const NEUTRAL: u32 = 6500;
/// Counts as on below this.
pub const ON_BELOW: u32 = 6000;
/// The warmth's range.
pub const MIN_TEMP: u32 = 1500;
pub const MAX_TEMP: u32 = 5500;
pub const MIN_FADE: u32 = 5;
pub const MAX_FADE: u32 = 240;

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub temp: u32,
    pub schedule: bool,
    /// Turn-on and turn-off times, in minutes into the day.
    pub on: u32,
    pub off: u32,
    /// The screen eases in and out over `minutes` instead of switching at once.
    pub fade: bool,
    pub minutes: u32,
    /// Without a schedule: the light is on.
    pub light: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { temp: 4000, schedule: false, on: 20 * 60, off: 7 * 60, fade: false, minutes: 60, light: false }
    }
}

// ---------------------------------------------------------------- the file

pub fn fmt_time(m: u32) -> String {
    let m = m % 1440;
    format!("{:02}:{:02}", m / 60, m % 60)
}

pub fn parse_time(s: &str) -> Option<u32> {
    let (h, m) = s.split_once(':')?;
    let (h, m): (u32, u32) = (h.trim().parse().ok()?, m.trim().parse().ok()?);
    (h < 24 && m < 60).then_some(h * 60 + m)
}

/// One setting from its word and value (a value that is not understood leaves the setting as it was).
fn set(s: &mut Settings, k: &str, v: &str) {
    match k {
        "temperature" => s.temp = v.parse::<u32>().map(|t| t.clamp(MIN_TEMP, MAX_TEMP)).unwrap_or(s.temp),
        "schedule" => s.schedule = v == "on",
        "on" => s.on = parse_time(v).unwrap_or(s.on),
        "off" => s.off = parse_time(v).unwrap_or(s.off),
        "fade" => s.fade = v == "on",
        "minutes" => s.minutes = v.parse::<u32>().map(|f| f.clamp(MIN_FADE, MAX_FADE)).unwrap_or(s.minutes),
        "light" => s.light = v == "on",
        _ => {}
    }
}

/// The settings from nightlight.conf's `key = value` lines.
pub fn parse(text: &str) -> Settings {
    let mut s = Settings::default();
    for line in text.lines() {
        if let Some((k, v)) = line.split_once('=').filter(|_| !line.trim_start().starts_with('#')) {
            set(&mut s, k.trim(), v.trim());
        }
    }
    s
}

/// The settings from the first line hyprsunset.conf had while Yggdrasil wrote it; None when it is not one of those.
pub fn parse_old(text: &str) -> Option<Settings> {
    let line = text.lines().find_map(|l| l.strip_prefix("# yggdrasil:"))?;
    let mut s = Settings::default();
    for kv in line.split_whitespace() {
        if let Some((k, v)) = kv.split_once('=') {
            set(&mut s, k, v);
        }
    }
    Some(s)
}

/// The whole file.
pub fn build(s: &Settings) -> String {
    let onoff = |b: bool| if b { "on" } else { "off" };
    format!(
        "# Night Light, written by Yggdrasil (the notch's Controls, or Settings > Displays). Change it there.\n\
         temperature = {}\nschedule = {}\non = {}\noff = {}\nfade = {}\nminutes = {}\nlight = {}\n",
        s.temp,
        onoff(s.schedule),
        fmt_time(s.on),
        fmt_time(s.off),
        onoff(s.fade),
        s.minutes,
        onoff(s.light)
    )
}

fn conf_path() -> PathBuf {
    crate::dirs::config().join("nightlight.conf")
}

fn old_conf_path() -> PathBuf {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(".config"));
    base.join("hypr/hyprsunset.conf")
}

/// Switched by hand during a schedule: `on` or `off`, and until when (seconds since 1970).
fn override_path() -> PathBuf {
    crate::dirs::state().join("nightlight-override")
}

/// The settings in nightlight.conf; the first time, the old hyprsunset.conf's (written to nightlight.conf at once); else the
/// defaults.
pub fn load() -> Settings {
    load_from(&conf_path(), &old_conf_path())
}

pub fn load_from(conf: &Path, old: &Path) -> Settings {
    if let Ok(t) = std::fs::read_to_string(conf) {
        return parse(&t);
    }
    match std::fs::read_to_string(old).ok().and_then(|t| parse_old(&t)) {
        Some(s) => {
            save_to(conf, &s);
            s
        }
        None => Settings::default(),
    }
}

fn save_to(path: &Path, s: &Settings) {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let tmp = path.with_extension("conf.new");
    if std::fs::write(&tmp, build(s)).is_ok() {
        let _ = std::fs::rename(&tmp, path);
    }
}

/// A hand switch during a schedule: on or off until `until` (seconds since 1970).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Override {
    pub on: bool,
    pub until: i64,
}

pub fn parse_override(text: &str) -> Option<Override> {
    let mut w = text.split_whitespace();
    let on = match w.next()? {
        "on" => true,
        "off" => false,
        _ => return None,
    };
    Some(Override { on, until: w.next()?.parse().ok()? })
}

fn load_override() -> Option<Override> {
    parse_override(&std::fs::read_to_string(override_path()).ok()?)
}

fn save_override(o: Option<Override>) {
    let p = override_path();
    match o {
        Some(o) => {
            if let Some(d) = p.parent() {
                let _ = std::fs::create_dir_all(d);
            }
            let _ = std::fs::write(&p, format!("{} {}\n", if o.on { "on" } else { "off" }, o.until));
        }
        None => {
            let _ = std::fs::remove_file(&p);
        }
    }
}

// ---------------------------------------------------------------- the schedule

/// Minutes from `from` to `to` going forward round the clock (a whole day when they are the same).
fn span(from: u32, to: u32) -> u32 {
    match (to + 1440 - from) % 1440 {
        0 => 1440,
        w => w,
    }
}

/// The fade in, shortened so it ends before the turn-off time; and the fade out, before the next turn-on.
fn fade_in_len(s: &Settings) -> u32 {
    if s.fade {
        s.minutes.min(span(s.on, s.off) - 1)
    } else {
        0
    }
}

fn fade_out_len(s: &Settings) -> u32 {
    if s.fade {
        s.minutes.min(span(s.off, s.on) - 1)
    } else {
        0
    }
}

/// The two fades as the screen will go through them: (starts, ends, from K, to K), in minutes into the day; the fade in first.
/// None without a schedule or a fade.
pub fn ramps(s: &Settings) -> Option<[(u32, u32, u32, u32); 2]> {
    (s.schedule && s.fade).then(|| [(s.on, s.on + fade_in_len(s), NEUTRAL, s.temp), (s.off, s.off + fade_out_len(s), s.temp, NEUTRAL)])
}

/// The colour of light at `k` kelvin (Tanner Helland's fit).
pub fn kelvin_rgb(k: u32) -> (u8, u8, u8) {
    let t = k as f32 / 100.0;
    let r = if t <= 66.0 { 255.0 } else { 329.7 * (t - 60.0).powf(-0.1332) };
    let g = if t <= 66.0 { 99.47 * t.ln() - 161.12 } else { 288.12 * (t - 60.0).powf(-0.0755) };
    let b = if t >= 66.0 {
        255.0
    } else if t <= 19.0 {
        0.0
    } else {
        138.52 * (t - 10.0).ln() - 305.04
    };
    let c = |v: f32| v.clamp(0.0, 255.0) as u8;
    (c(r), c(g), c(b))
}

/// The temperature a fraction `f` of the way from `from` K to `to` K, evenly in mireds (1e6/K).
pub fn kelvin_between(from: u32, to: u32, f: f32) -> u32 {
    let (a, b) = (1e6 / from as f32, 1e6 / to as f32);
    (1e6 / (a + (b - a) * f.clamp(0.0, 1.0))).round() as u32
}

/// The tint for `k` kelvin, as the compositor takes it (a colour matrix, row by row: each colour scaled by its share of the
/// light's colour); None for daylight, no tint.
pub fn matrix(k: u32) -> Option<[f64; 9]> {
    if k >= NEUTRAL {
        return None;
    }
    let (r, g, b) = kelvin_rgb(k);
    let f = |v: u8| v as f64 / 255.0;
    Some([f(r), 0.0, 0.0, 0.0, f(g), 0.0, 0.0, 0.0, f(b)])
}

/// The temperature the schedule gives at `secs_of_day` (daylight while it is off): on from the turn-on time, easing in over
/// the fade in, on to the turn-off time, then easing out; a fade moves once a minute.
pub fn scheduled(s: &Settings, secs_of_day: u32) -> u32 {
    let minute = secs_of_day / 60 % 1440;
    let since_on = (minute + 1440 - s.on % 1440) % 1440;
    let (lit, fin, fout) = (span(s.on, s.off), fade_in_len(s), fade_out_len(s));
    if since_on < lit {
        if since_on < fin {
            return kelvin_between(NEUTRAL, s.temp, (since_on + 1) as f32 / fin as f32);
        }
        return s.temp;
    }
    let since_off = since_on - lit;
    if since_off < fout {
        return kelvin_between(s.temp, NEUTRAL, (since_off + 1) as f32 / fout as f32);
    }
    NEUTRAL
}

/// Whether the settings have the light on at `secs_of_day` (with a schedule: from the turn-on time to the end of the fade out).
pub fn lit_at(s: &Settings, secs_of_day: u32) -> bool {
    if !s.schedule {
        return s.light;
    }
    (secs_of_day / 60 + 1440 - s.on) % 1440 < span(s.on, s.off) + fade_out_len(s)
}

/// Seconds from `secs_of_day` until the clock next shows `minute` (minutes into the day; a whole day when it shows it now).
fn until(secs_of_day: u32, minute: u32) -> u32 {
    match ((minute % 1440) * 60 + 86400 - secs_of_day) % 86400 {
        0 => 86400,
        d => d,
    }
}

/// A hand switch to `on` at `now` (seconds since 1970, `secs_of_day` of the local clock): kept until the schedule would next
/// change the light (on: the end of its next fade out; off: its next turn-on). None without a schedule.
pub fn switched(s: &Settings, on: bool, now: i64, secs_of_day: u32) -> Option<Override> {
    if !s.schedule {
        return None;
    }
    let wait = if on { until(secs_of_day, s.off + fade_out_len(s)) } else { until(secs_of_day, s.on) };
    Some(Override { on, until: now + wait as i64 })
}

/// What the screen shows: the settings, a hand switch still in force, at `now` (`secs_of_day` of the local clock).
pub fn shown(s: &Settings, o: Option<Override>, now: i64, secs_of_day: u32) -> u32 {
    if !s.schedule {
        return if s.light { s.temp } else { NEUTRAL };
    }
    match o.filter(|o| now < o.until) {
        Some(o) if o.on => s.temp,
        Some(_) => NEUTRAL,
        None => scheduled(s, secs_of_day),
    }
}

/// In how many seconds from `now` the clock next changes what `shown` gives (a turn-on or turn-off, the next minute of a
/// fade, the end of a hand switch), looked for a day ahead; None when only a person can change it (no schedule).
pub fn next_change(s: &Settings, o: Option<Override>, now: i64, secs_of_day: u32) -> Option<u64> {
    let k = shown(s, o, now, secs_of_day);
    let at = |w: u64| shown(s, o, now + w as i64, ((secs_of_day as u64 + w) % 86400) as u32);
    // a hand switch ends at its own second
    let ends = o.filter(|o| o.until > now).map(|o| (o.until - now) as u64).filter(|&w| at(w) != k);
    // the schedule changes on whole minutes: a second into each, for a day
    let first = 60 - (secs_of_day % 60) as u64 + 1;
    let ticks = (0..=1440u64).map(|m| first + m * 60).take_while(|&w| ends.is_none_or(|e| w < e));
    ticks.clone().find(|&w| at(w) != k).or(ends)
}

// ---------------------------------------------------------------- the clock

fn now() -> (i64, u32) {
    unsafe {
        let t = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        // tzset: glibc keeps the zone it first read; this notices a new /etc/localtime (the time zone changed)
        unsafe extern "C" {
            fn tzset();
        }
        tzset();
        libc::localtime_r(&t, &mut tm);
        (t, (tm.tm_hour * 3600 + tm.tm_min * 60 + tm.tm_sec) as u32)
    }
}

/// Whether the light is on now, from the settings, a hand switch and the clock.
pub fn is_on() -> bool {
    let (t, sod) = now();
    shown(&load(), load_override(), t, sod) < ON_BELOW
}

// ---------------------------------------------------------------- the worker

pub enum Cmd {
    /// On or off now.
    Toggle(bool),
    /// The settings changed.
    Set(Settings),
}

/// How the tint reaches the screens: a colour matrix (None: no tint); false when it did not (no compositor answered).
pub type Apply = Box<dyn Fn(Option<[f64; 9]>) -> bool + Send>;

/// The thread that keeps the screens' tint as the settings and the clock say, with `apply` sending it (yggdrasil-wm's
/// `set_tint`). The panel and Settings each run one; they work out the same tint from the same files.
pub fn spawn(apply: Apply) -> Sender<Cmd> {
    let (tx, rx) = channel::<Cmd>();
    let (inner_tx, inner) = channel::<Cmd>();
    let w = Waits::new();
    // the senders' channel cannot be waited on beside the files and the clock: a second thread passes each command on and
    // rings the worker's bell (it sleeps in recv between commands)
    let bell = w.bell.clone();
    std::thread::spawn(move || {
        while let Ok(c) = rx.recv() {
            if inner_tx.send(c).is_err() {
                return;
            }
            ring(bell.as_ref());
        }
        drop(inner_tx);
        ring(bell.as_ref());
    });
    std::thread::spawn(move || {
        let mut cur = load();
        // the moment the settings are written: a moment after the last change
        let mut save_at: Option<Duration> = None;
        let mut sent: Option<u32> = None;
        loop {
            let (t, sod) = now();
            let o = load_override();
            let k = shown(&cur, o, t, sod);
            if sent != Some(k) && apply(matrix(k)) {
                sent = Some(k);
            }
            // the clock's next change, counted from the second `now` gave
            let clock = next_change(&cur, o, t, sod).map(|w| Duration::from_secs(t.max(0) as u64 + w.min(3600)));
            w.wait(save_at.or(clock));
            let mut gone = false;
            loop {
                match inner.try_recv() {
                    Ok(Cmd::Toggle(on)) => {
                        let (t, sod) = now();
                        if cur.schedule {
                            save_override(switched(&cur, on, t, sod));
                        } else {
                            cur.light = on;
                            save_override(None);
                            save_at = Some(since_epoch() + SAVE_AFTER);
                        }
                    }
                    Ok(Cmd::Set(s)) => {
                        // a new schedule is followed from now: a hand switch made for the old one ends
                        if (s.schedule, s.on, s.off, s.fade, s.minutes) != (cur.schedule, cur.on, cur.off, cur.fade, cur.minutes) {
                            save_override(None);
                        }
                        cur = s;
                        save_at = Some(since_epoch() + SAVE_AFTER);
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        gone = true;
                        break;
                    }
                }
            }
            if save_at.is_some_and(|at| since_epoch() >= at) || (gone && save_at.is_some()) {
                save_to(&conf_path(), &cur);
                save_at = None;
            } else if save_at.is_none() {
                // the other program (the notch or Settings) may have changed them; what this one sent last is kept, so an
                // older file read here never puts an old tint back over the other's new one
                cur = load();
            }
            if gone {
                return;
            }
        }
    });
    tx
}

/// How long after the last change the settings are written.
const SAVE_AFTER: Duration = Duration::from_millis(400);

/// The wall clock, since 1970.
fn since_epoch() -> Duration {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default()
}

fn ring(bell: Option<&Arc<OwnedFd>>) {
    if let Some(b) = bell {
        // SAFETY: an eventfd's counter takes an 8-byte add; the fd lives as long as the Arc
        unsafe { libc::write(b.as_raw_fd(), 1u64.to_ne_bytes().as_ptr().cast(), 8) };
    }
}

fn fd(raw: i32) -> Option<OwnedFd> {
    // SAFETY: a new descriptor just returned by the kernel, owned from here on
    (raw >= 0).then(|| unsafe { OwnedFd::from_raw_fd(raw) })
}

/// What the worker waits on: the bell (a command came), the files (inotify on the config and state folders and on /etc's
/// localtime), and a wall-clock timer (CLOCK_REALTIME, so a suspend does not hold it back, and a set clock wakes it too).
/// Should one of them not be made, the worker looks every minute instead of waiting for it.
struct Waits {
    bell: Option<Arc<OwnedFd>>,
    files: Option<OwnedFd>,
    timer: Option<OwnedFd>,
}

/// The names whose changes the worker hears: its two files, and the time zone.
const WATCHED: [&str; 3] = ["nightlight.conf", "nightlight-override", "localtime"];

impl Waits {
    fn new() -> Waits {
        // SAFETY: plain system calls; each result is checked and owned at once
        let bell = fd(unsafe { libc::eventfd(0, libc::EFD_CLOEXEC | libc::EFD_NONBLOCK) }).map(Arc::new);
        let timer = fd(unsafe { libc::timerfd_create(libc::CLOCK_REALTIME, libc::TFD_CLOEXEC | libc::TFD_NONBLOCK) });
        let files = fd(unsafe { libc::inotify_init1(libc::IN_CLOEXEC | libc::IN_NONBLOCK) });
        if let Some(f) = &files {
            let (conf, state) = (conf_path(), override_path());
            let mask = libc::IN_CLOSE_WRITE | libc::IN_MOVED_TO | libc::IN_CREATE | libc::IN_DELETE;
            for dir in [conf.parent(), state.parent(), Some(Path::new("/etc"))].into_iter().flatten() {
                if dir != Path::new("/etc") {
                    let _ = std::fs::create_dir_all(dir);
                }
                if let Ok(c) = std::ffi::CString::new(dir.as_os_str().as_encoded_bytes()) {
                    // SAFETY: a NUL-terminated path for the call's length
                    unsafe { libc::inotify_add_watch(f.as_raw_fd(), c.as_ptr(), mask) };
                }
            }
        }
        Waits { bell, files, timer }
    }

    /// Waits for a command, a change of one of the WATCHED files, or `until` (a time since 1970; None: no time).
    fn wait(&self, until: Option<Duration>) {
        loop {
            let mut timeout = -1;
            match (&self.timer, until) {
                (Some(t), at) => {
                    let at = at.unwrap_or_default();
                    let spec = libc::itimerspec {
                        it_interval: libc::timespec { tv_sec: 0, tv_nsec: 0 },
                        // zero disarms it: no time to wake at
                        it_value: libc::timespec { tv_sec: at.as_secs() as libc::time_t, tv_nsec: at.subsec_nanos() as libc::c_long },
                    };
                    let flags = libc::TFD_TIMER_ABSTIME | libc::TFD_TIMER_CANCEL_ON_SET;
                    // SAFETY: a valid timerfd and spec
                    unsafe { libc::timerfd_settime(t.as_raw_fd(), flags, &spec, std::ptr::null_mut()) };
                }
                (None, Some(at)) => timeout = at.saturating_sub(since_epoch()).as_millis().min(60_000) as i32,
                (None, None) => timeout = 60_000,
            }
            if self.files.is_none() || self.bell.is_none() {
                timeout = if timeout < 0 { 60_000 } else { timeout.min(60_000) };
            }
            let raw = |f: Option<&OwnedFd>| f.map_or(-1, |f| f.as_raw_fd());
            let mut fds = [self.bell.as_deref(), self.files.as_ref(), self.timer.as_ref()].map(|f| libc::pollfd {
                fd: raw(f),
                events: libc::POLLIN,
                revents: 0,
            });
            // SAFETY: three pollfds (a negative fd is skipped by poll)
            let n = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, timeout) };
            // the time was up (no timer of its own), or poll failed: the worker looks again
            let mut heard = n <= 0;
            let mut word = [0u8; 8];
            for (f, p) in [self.bell.as_deref(), self.timer.as_ref()].into_iter().zip([fds[0], fds[2]]) {
                if let (Some(f), true) = (f, p.revents != 0) {
                    // SAFETY: reading 8 bytes into 8; ECANCELED (the clock was set) needs nothing more
                    unsafe { libc::read(f.as_raw_fd(), word.as_mut_ptr().cast(), 8) };
                    heard = true;
                }
            }
            if let (Some(f), true) = (&self.files, fds[1].revents != 0) {
                heard |= drain_events(f);
            }
            if heard {
                return;
            }
        }
    }
}

/// Reads every waiting inotify event; whether one was about a WATCHED name (or events were lost).
fn drain_events(f: &OwnedFd) -> bool {
    let mut buf = [0u8; 4096];
    let mut hit = false;
    loop {
        // SAFETY: reading into a buffer of its length
        let n = unsafe { libc::read(f.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) };
        if n <= 0 {
            return hit;
        }
        hit |= events_name_watched(&buf[..n as usize]);
    }
}

/// Whether inotify's events in `buf` (each a 16-byte header, then its name padded with NULs) name a WATCHED file, or say
/// that events were lost.
fn events_name_watched(buf: &[u8]) -> bool {
    let mut i = 0;
    let mut hit = false;
    while i + 16 <= buf.len() {
        let word = |at: usize| u32::from_ne_bytes([buf[at], buf[at + 1], buf[at + 2], buf[at + 3]]);
        let (mask, len) = (word(i + 4), word(i + 12) as usize);
        let name = buf.get(i + 16..i + 16 + len).unwrap_or_default();
        let name = name.split(|&b| b == 0).next().unwrap_or_default();
        hit |= mask & libc::IN_Q_OVERFLOW != 0 || WATCHED.iter().any(|w| w.as_bytes() == name);
        i += 16 + len;
    }
    hit
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sched(fade: bool, minutes: u32) -> Settings {
        Settings { schedule: true, fade, minutes, ..Default::default() }
    }

    /// The keeper sleeps until the clock next changes the light, and without a schedule it only waits (YGG-217).
    #[test]
    fn the_next_change_is_the_next_turn_fade_step_or_end_of_a_hand_switch() {
        let noon = 12 * 3600;
        let t = 1_000_000_000i64 - 1_000_000_000 % 86400 + noon as i64;
        let plain = Settings { light: true, ..Default::default() };
        assert_eq!(next_change(&plain, None, t, noon), None, "no schedule: only a person changes it");
        // on 21:00 to 06:00 at once: nine hours (and the second into the minute)
        let s = Settings { on: 21 * 60, off: 6 * 60, ..sched(false, 30) };
        assert_eq!(next_change(&s, None, t, noon), Some(9 * 3600 + 1));
        // within a fade: the next minute
        let f = Settings { on: 12 * 60, off: 6 * 60, ..sched(true, 30) };
        assert_eq!(next_change(&f, None, t, noon + 10), Some(51));
        // a hand switch on (no schedule change for nine hours) that ends in 90 s: its own second
        let o = Override { on: true, until: t + 90 };
        assert_eq!(next_change(&s, Some(o), t, noon), Some(90));
        // an ended one changes nothing
        let ended = Override { on: true, until: t - 5 };
        assert_eq!(next_change(&s, Some(ended), t, noon), Some(9 * 3600 + 1));
    }

    #[test]
    fn only_its_own_files_and_the_time_zone_wake_the_keeper() {
        let event = |mask: u32, name: &str| {
            let mut padded = name.as_bytes().to_vec();
            padded.resize(name.len().div_ceil(16) * 16 + 16, 0);
            let mut b = vec![];
            for w in [1u32, mask, 0, padded.len() as u32] {
                b.extend_from_slice(&w.to_ne_bytes());
            }
            b.extend(padded);
            b
        };
        let other = [event(libc::IN_CLOSE_WRITE, "resolv.conf"), event(libc::IN_MOVED_TO, "dock")].concat();
        assert!(!events_name_watched(&other));
        assert!(events_name_watched(&[other.clone(), event(libc::IN_MOVED_TO, "nightlight.conf")].concat()));
        assert!(events_name_watched(&event(libc::IN_CREATE, "localtime")));
        assert!(events_name_watched(&event(libc::IN_Q_OVERFLOW, "")), "lost events: look again");
    }

    #[test]
    fn the_file_round_trip_and_bad_values() {
        let s = Settings { temp: 3200, schedule: true, on: 21 * 60 + 30, off: 6 * 60, fade: true, minutes: 45, light: true };
        assert_eq!(parse(&build(&s)), s);
        let p = parse("temperature = 900\non = 25:00\nminutes = 999\n# light = on\nnonsense\n");
        assert_eq!((p.temp, p.on, p.minutes, p.light), (MIN_TEMP, 20 * 60, MAX_FADE, false));
    }

    #[test]
    fn the_old_hyprsunset_file_is_read_once_into_the_new_one() {
        let d = std::env::temp_dir().join(format!("nightlight-import-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let (conf, old) = (d.join("yggdrasil/nightlight.conf"), d.join("hyprsunset.conf"));
        std::fs::write(&old, "# yggdrasil: temperature=3500 schedule=on on=21:00 off=06:30 fade=on minutes=30 light=off\nprofile {\n}\n")
            .unwrap();
        let s = load_from(&conf, &old);
        assert_eq!((s.temp, s.schedule, s.on, s.off, s.fade, s.minutes), (3500, true, 21 * 60, 6 * 60 + 30, true, 30));
        assert_eq!(parse(&std::fs::read_to_string(&conf).unwrap()), s, "written to the new file");
        // from then on the new file counts, whatever the old one says
        std::fs::write(&old, "# yggdrasil: temperature=2000\n").unwrap();
        assert_eq!(load_from(&conf, &old).temp, 3500);
        // a file of the user's own is no settings, and nothing is written
        let (c2, o2) = (d.join("other/nightlight.conf"), d.join("own.conf"));
        std::fs::write(&o2, "profile {\n    time = 20:00\n}\n").unwrap();
        assert_eq!(load_from(&c2, &o2), Settings::default());
        assert!(!c2.exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_temperature_is_a_diagonal_matrix_and_daylight_none() {
        assert_eq!(matrix(NEUTRAL), None);
        assert_eq!(matrix(7000), None);
        // 4000 K by hand: red full; green 99.47 ln 40 - 161.12 = 205.8; blue 138.52 ln 30 - 305.04 = 166.1 (of 255)
        assert_eq!(kelvin_rgb(4000), (255, 205, 166));
        let m = matrix(4000).unwrap();
        assert_eq!(m, [1.0, 0.0, 0.0, 0.0, 205.0 / 255.0, 0.0, 0.0, 0.0, 166.0 / 255.0]);
        // warmer is less blue
        assert!(matrix(2000).unwrap()[8] < m[8]);
    }

    #[test]
    fn the_schedule_with_and_without_a_fade() {
        let plain = sched(false, 60);
        assert_eq!(scheduled(&plain, 20 * 3600), 4000);
        assert_eq!(scheduled(&plain, 3 * 3600), 4000);
        assert_eq!(scheduled(&plain, 7 * 3600), NEUTRAL);
        assert_eq!(scheduled(&plain, 19 * 3600 + 3599), NEUTRAL);
        let f = sched(true, 60);
        // the first minute of the fade in has already moved a step; its last minute is the target
        let first = scheduled(&f, 20 * 3600);
        assert!(first < NEUTRAL && first > 6300, "{first}");
        assert_eq!(scheduled(&f, 20 * 3600 + 59 * 60), 4000);
        assert_eq!(scheduled(&f, 23 * 3600), 4000);
        // the fade out ends on daylight a minute before 08:00, and every minute is warmer to cooler in turn
        let out: Vec<u32> = (0..60).map(|m| scheduled(&f, 7 * 3600 + m * 60)).collect();
        assert!(out.windows(2).all(|w| w[1] >= w[0]) && out[0] > 4000 && out[59] == NEUTRAL, "{out:?}");
        assert_eq!(scheduled(&f, 8 * 3600), NEUTRAL);
    }

    #[test]
    fn a_hand_switch_holds_until_the_schedule_would_change_the_light() {
        let s = sched(true, 60);
        let now = 1_000_000;
        // 23:00, switched off: off until 20:00 the next day (21 hours), then the schedule again
        let o = switched(&s, false, now, 23 * 3600).unwrap();
        assert_eq!(o, Override { on: false, until: now + 21 * 3600 });
        assert_eq!(shown(&s, Some(o), now, 23 * 3600), NEUTRAL);
        assert_eq!(shown(&s, Some(o), o.until, 20 * 3600), scheduled(&s, 20 * 3600), "the schedule after it");
        // noon, switched on: on until the end of the next fade out at 08:00 (20 hours)
        let o = switched(&s, true, now, 12 * 3600).unwrap();
        assert_eq!(o.until, now + 20 * 3600);
        assert_eq!(shown(&s, Some(o), now, 12 * 3600), 4000);
        // without a schedule there is no hand switch, only `light`
        assert_eq!(switched(&Settings::default(), true, now, 0), None);
        assert_eq!(shown(&Settings { light: true, ..Default::default() }, None, now, 0), 4000);
        assert_eq!(shown(&Settings::default(), Some(o), now, 0), NEUTRAL);
        assert_eq!(parse_override("off 123\n"), Some(Override { on: false, until: 123 }));
        assert_eq!(parse_override("maybe 1"), None);
    }

    #[test]
    fn fades_are_cut_to_fit() {
        // on at 20:00, off at 20:30: the fade in has 29 minutes, the fade out the whole rest of the day
        let s = Settings { on: 20 * 60, off: 20 * 60 + 30, ..sched(true, 240) };
        assert_eq!((fade_in_len(&s), fade_out_len(&s)), (29, 240));
        assert_eq!(ramps(&s).unwrap()[0], (20 * 60, 20 * 60 + 29, NEUTRAL, 4000));
        assert_eq!(ramps(&sched(false, 60)), None);
    }

    #[test]
    fn lit_stretch() {
        let s = sched(true, 60);
        assert!(lit_at(&s, 20 * 3600) && lit_at(&s, 3 * 3600) && lit_at(&s, 7 * 3600 + 3540));
        assert!(!lit_at(&s, 8 * 3600) && !lit_at(&s, 19 * 3600 + 3540));
        assert!(lit_at(&Settings { light: true, ..Default::default() }, 12 * 3600));
    }

    #[test]
    fn colours_warm_to_white() {
        assert_eq!(kelvin_rgb(6600), (255, 255, 255));
        let (r, g, b) = kelvin_rgb(2000);
        assert!(r == 255 && g < 160 && b < 40);
        assert_eq!(kelvin_between(NEUTRAL, 4000, 1.0), 4000);
    }
}

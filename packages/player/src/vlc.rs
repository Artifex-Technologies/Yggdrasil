//! The little of libVLC 3 the player needs (libvlc.so from VLC 3, the stable series), behind a safe wrapper.
//!
//! VLC decodes (hardware decoding where it can), mixes the subtitles into the picture and plays the sound; each finished picture
//! lands in memory here (libVLC's "video callbacks"), and the window shows it as a texture. So the player draws everything around
//! the picture itself, in Yggdrasil's look, on any compositor. All VLC-specific code is in this file: libVLC 4 changes some of
//! these calls, and only this file would follow.

use std::ffi::{c_char, c_int, c_uint, c_void, CStr, CString};
use std::sync::Mutex;

#[allow(non_camel_case_types)]
type libvlc_instance_t = c_void;
#[allow(non_camel_case_types)]
type libvlc_media_t = c_void;
#[allow(non_camel_case_types)]
type libvlc_media_player_t = c_void;
#[allow(non_camel_case_types)]
type libvlc_event_manager_t = c_void;

#[repr(C)]
struct TrackDescription {
    id: c_int,
    name: *mut c_char,
    next: *mut TrackDescription,
}

/// What a file's track is (libvlc_media_track_t up to its language), as far as a picture's size needs it.
#[repr(C)]
struct MediaTrack {
    codec: u32,
    original_fourcc: u32,
    id: c_int,
    kind: c_int,
    profile: c_int,
    level: c_int,
    /// For a video track (kind 1); another kind has another struct here.
    video: *const VideoTrack,
}

/// The start of libvlc_video_track_t.
#[repr(C)]
#[derive(Clone, Copy)]
struct VideoTrack {
    height: c_uint,
    width: c_uint,
    sar_num: c_uint,
    sar_den: c_uint,
    frame_rate_num: c_uint,
    frame_rate_den: c_uint,
    orientation: c_int,
}

type LockCb = unsafe extern "C" fn(*mut c_void, *mut *mut c_void) -> *mut c_void;
type UnlockCb = unsafe extern "C" fn(*mut c_void, *mut c_void, *const *mut c_void);
type DisplayCb = unsafe extern "C" fn(*mut c_void, *mut c_void);
type FormatCb = unsafe extern "C" fn(*mut *mut c_void, *mut c_char, *mut c_uint, *mut c_uint, *mut c_uint, *mut c_uint) -> c_uint;
type CleanupCb = unsafe extern "C" fn(*mut c_void);
type EventCb = unsafe extern "C" fn(*const c_void, *mut c_void);

#[link(name = "vlc")]
extern "C" {
    fn libvlc_new(argc: c_int, argv: *const *const c_char) -> *mut libvlc_instance_t;
    fn libvlc_release(i: *mut libvlc_instance_t);
    fn libvlc_media_new_path(i: *mut libvlc_instance_t, path: *const c_char) -> *mut libvlc_media_t;
    fn libvlc_media_new_location(i: *mut libvlc_instance_t, mrl: *const c_char) -> *mut libvlc_media_t;
    /// libVLC 3: a second input played with the first (type 1: audio)
    fn libvlc_media_slaves_add(m: *mut libvlc_media_t, kind: c_int, priority: c_uint, uri: *const c_char) -> c_int;
    fn libvlc_media_add_option(m: *mut libvlc_media_t, option: *const c_char);
    fn libvlc_media_release(m: *mut libvlc_media_t);
    /// a tag of the file, or null; the caller frees it
    fn libvlc_media_get_meta(m: *mut libvlc_media_t, tag: c_int) -> *mut c_char;
    fn libvlc_free(p: *mut c_void);
    fn libvlc_media_tracks_get(m: *mut libvlc_media_t, tracks: *mut *mut *mut MediaTrack) -> c_uint;
    fn libvlc_media_tracks_release(tracks: *mut *mut MediaTrack, n: c_uint);
    fn libvlc_media_player_event_manager(mp: *mut libvlc_media_player_t) -> *mut libvlc_event_manager_t;
    fn libvlc_event_attach(events: *mut libvlc_event_manager_t, kind: c_int, call: EventCb, opaque: *mut c_void) -> c_int;
    fn libvlc_media_player_new_from_media(m: *mut libvlc_media_t) -> *mut libvlc_media_player_t;
    fn libvlc_media_player_release(p: *mut libvlc_media_player_t);
    fn libvlc_media_player_play(p: *mut libvlc_media_player_t) -> c_int;
    fn libvlc_media_player_set_pause(p: *mut libvlc_media_player_t, pause: c_int);
    fn libvlc_media_player_stop(p: *mut libvlc_media_player_t);
    fn libvlc_media_player_get_state(p: *mut libvlc_media_player_t) -> c_int;
    fn libvlc_media_player_get_time(p: *mut libvlc_media_player_t) -> i64;
    fn libvlc_media_player_set_time(p: *mut libvlc_media_player_t, t: i64);
    fn libvlc_media_player_get_length(p: *mut libvlc_media_player_t) -> i64;
    fn libvlc_audio_set_volume(p: *mut libvlc_media_player_t, v: c_int) -> c_int;
    fn libvlc_audio_get_track_description(p: *mut libvlc_media_player_t) -> *mut TrackDescription;
    fn libvlc_audio_get_track(p: *mut libvlc_media_player_t) -> c_int;
    fn libvlc_audio_set_track(p: *mut libvlc_media_player_t, id: c_int) -> c_int;
    fn libvlc_video_get_spu_description(p: *mut libvlc_media_player_t) -> *mut TrackDescription;
    fn libvlc_video_get_spu(p: *mut libvlc_media_player_t) -> c_int;
    fn libvlc_video_set_spu(p: *mut libvlc_media_player_t, id: c_int) -> c_int;
    fn libvlc_track_description_list_release(t: *mut TrackDescription);
    fn libvlc_video_set_callbacks(
        p: *mut libvlc_media_player_t,
        lock: LockCb,
        unlock: Option<UnlockCb>,
        display: Option<DisplayCb>,
        opaque: *mut c_void,
    );
    fn libvlc_video_set_format_callbacks(p: *mut libvlc_media_player_t, setup: FormatCb, cleanup: Option<CleanupCb>);
}

/// Where VLC is: playing, paused, at the end...
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum State {
    Opening,
    Playing,
    Paused,
    Stopped,
    Ended,
    Error,
}

/// What a sound file says about itself. Without a title of its own VLC gives the file's name for it.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Song {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
}

/// The latest picture: RGBA, ready for the screen.
pub struct Frame {
    pub w: usize,
    pub h: usize,
    /// The shape to show it in, width and height: the film's own, which can differ from the picture's w and h.
    pub shape: (u32, u32),
    pub rgba: Vec<u8>,
    /// A picture the window has not shown yet.
    pub fresh: bool,
}

type Over = Box<dyn Fn() + Send + Sync>;

unsafe extern "C" fn over_cb(_event: *const c_void, opaque: *mut c_void) {
    (*(opaque as *const Over))();
}

/// Shared between VLC's decoding thread and the window.
struct Pictures {
    /// What VLC is writing into (only its thread touches it between lock and display).
    back: Vec<u8>,
    w: usize,
    h: usize,
    /// The file (held for as long as this is), asked for the film's size.
    media: *mut libvlc_media_t,
    shape: (u32, u32),
    /// The size of VLC's own buffer while the film's size is not known yet (a transport stream says it only once it plays).
    ask: Option<(u32, u32)>,
    shown: Mutex<Frame>,
    wake: Box<dyn Fn() + Send + Sync>,
}

/// The shape a video track is shown in: its size in square pixels (a DVD's are wider or narrower), turned as a phone's film
/// says. None while VLC does not know its size.
fn track_shape(t: &VideoTrack) -> Option<(u32, u32)> {
    if t.width == 0 || t.height == 0 {
        return None;
    }
    let wide =
        if t.sar_num > 0 && t.sar_den > 0 { (t.width as u64 * t.sar_num as u64 + t.sar_den as u64 / 2) / t.sar_den as u64 } else { 0 };
    // a pixel shape that makes no sense (a damaged file) counts as square
    let w = if ((t.width as u64 / 8).max(1)..=t.width as u64 * 8).contains(&wide) { wide as u32 } else { t.width };
    // libVLC's orientations from left_top (4) on have the lines as columns
    Some(if t.orientation >= 4 { (t.height, w) } else { (w, t.height) })
}

/// The film's shape by its TRACKS. BUFFER is the size VLC passes for its pictures: the decoder's own, a few lines and columns
/// larger than the film (1280x738 for 1280x720), so of several video tracks it is the largest that fits into it. One much
/// smaller is another film: a stream that went over to a better picture, whose size VLC does not say yet.
fn film_shape(tracks: &[VideoTrack], buffer: (u32, u32)) -> Option<(u32, u32)> {
    let turned = |t: &VideoTrack| if t.orientation >= 4 { (t.height, t.width) } else { (t.width, t.height) };
    let near = |film: u32, buffer: u32| film <= buffer && buffer - film < 128;
    let fits = |t: &&VideoTrack| near(turned(t).0, buffer.0) && near(turned(t).1, buffer.1);
    let t = tracks.iter().filter(fits).max_by_key(|t| t.width as u64 * t.height as u64)?;
    track_shape(t)
}

/// The kinds of MEDIA's tracks (0 sound, 1 video, 2 text) and what its video tracks say. Nothing while VLC does not know them.
/// It only reads what the file's entry holds, so VLC's own threads may call it.
unsafe fn ask_tracks(media: *mut libvlc_media_t) -> (Vec<c_int>, Vec<VideoTrack>) {
    let mut list = std::ptr::null_mut();
    let n = libvlc_media_tracks_get(media, &mut list);
    if n == 0 || list.is_null() {
        return (vec![], vec![]);
    }
    let all = std::slice::from_raw_parts(list, n as usize);
    let kinds = all.iter().map(|t| (**t).kind).collect();
    let videos = all.iter().map(|t| &**t).filter(|t| t.kind == 1 && !t.video.is_null()).map(|t| *t.video).collect();
    libvlc_media_tracks_release(list, n);
    (kinds, videos)
}

/// The film's shape, asked of VLC.
unsafe fn ask_film_shape(media: *mut libvlc_media_t, buffer: (u32, u32)) -> Option<(u32, u32)> {
    film_shape(&ask_tracks(media).1, buffer)
}

/// The size VLC is asked for: the video's own, but never wider than 3840 pixels (a picture that size already fills any screen,
/// and every pixel more is copied on every frame).
pub fn picture_size(w: u32, h: u32) -> (u32, u32) {
    if w <= 3840 || w == 0 {
        return (w.max(2) & !1, h.max(2) & !1);
    }
    let nh = (h as u64 * 3840 / w as u64) as u32;
    (3840, nh.max(2) & !1)
}

unsafe extern "C" fn format_cb(
    opaque: *mut *mut c_void,
    chroma: *mut c_char,
    w: *mut c_uint,
    h: *mut c_uint,
    pitches: *mut c_uint,
    lines: *mut c_uint,
) -> c_uint {
    let p = &mut *(*opaque as *mut Pictures);
    // the film's own size: VLC scales the film, without the decoder's extra lines, to the size asked for here
    let buffer = (*w, *h);
    let film = ask_film_shape(p.media, buffer);
    p.shape = film.unwrap_or(buffer);
    p.ask = if film.is_none() { Some(buffer) } else { None };
    let (nw, nh) = picture_size(p.shape.0, p.shape.1);
    // "RV32": four bytes a pixel, blue green red and an unused byte (converted to RGBA when shown)
    std::ptr::copy_nonoverlapping(b"RV32".as_ptr() as *const c_char, chroma, 4);
    *w = nw;
    *h = nh;
    *pitches = nw * 4;
    *lines = nh;
    p.w = nw as usize;
    p.h = nh as usize;
    p.back = vec![0; p.w * p.h * 4];
    1
}

unsafe extern "C" fn lock_cb(opaque: *mut c_void, planes: *mut *mut c_void) -> *mut c_void {
    let p = &mut *(opaque as *mut Pictures);
    *planes = p.back.as_mut_ptr() as *mut c_void;
    std::ptr::null_mut()
}

unsafe extern "C" fn display_cb(opaque: *mut c_void, _picture: *mut c_void) {
    let p = &mut *(opaque as *mut Pictures);
    if let Some(film) = p.ask.and_then(|buffer| ask_film_shape(p.media, buffer)) {
        p.shape = film;
        p.ask = None;
    }
    if let Ok(mut f) = p.shown.lock() {
        let n = p.w * p.h;
        f.rgba.resize(n * 4, 0);
        for (d, s) in f.rgba.as_chunks_mut::<4>().0.iter_mut().zip(p.back.as_chunks::<4>().0) {
            d[0] = s[2];
            d[1] = s[1];
            d[2] = s[0];
            d[3] = 255;
        }
        f.w = p.w;
        f.h = p.h;
        f.shape = p.shape;
        f.fresh = true;
    }
    (p.wake)();
}

/// One file being played.
pub struct Player {
    inst: *mut libvlc_instance_t,
    mp: *mut libvlc_media_player_t,
    pics: *mut Pictures,
    /// What `when_over` is to call.
    over: Vec<*mut Over>,
    /// The relay's streams this player plays from (forgotten when it stops: their downloads end, their files go).
    relayed: Vec<String>,
}

// libVLC's player functions may be called from any thread
unsafe impl Send for Player {}

impl Player {
    /// Opens `path` (not playing yet). `wake` is called from VLC's thread after each new picture.
    pub fn open(path: &std::path::Path, wake: Box<dyn Fn() + Send + Sync>) -> Result<Player, String> {
        let cpath = CString::new(path.as_os_str().as_encoded_bytes()).map_err(|_| "the file name has a zero byte".to_string())?;
        Self::with_media(wake, |inst| unsafe { libvlc_media_new_path(inst, cpath.as_ptr()) }, None, None)
    }

    /// Opens a stream (an https:// address), with its sound as a separate stream when the site sends them apart (YouTube above
    /// 720p), from `start` seconds. Used by Apollo.
    pub fn open_stream(url: &str, audio: Option<&str>, start: Option<f64>, wake: Box<dyn Fn() + Send + Sync>) -> Result<Player, String> {
        Self::open_stream_with(url, audio, start, None, None, wake)
    }

    /// The same, asking with the User-Agent and Referer the site issued the streams for (yt-dlp reports them).
    pub fn open_stream_with(
        url: &str,
        audio: Option<&str>,
        start: Option<f64>,
        user_agent: Option<&str>,
        referer: Option<&str>,
        wake: Box<dyn Fn() + Send + Sync>,
    ) -> Result<Player, String> {
        // YouTube's streams go through the relay (yt-dlp fetches `ytdlp:` sources; see relay.rs)
        let mut relayed = vec![];
        let mut through = |u: &str| match crate::relay::local_token(u) {
            Some((t, a)) => {
                relayed.push(t);
                a
            }
            None => u.to_string(),
        };
        let url = through(url);
        let audio = audio.map(&mut through);
        let audio = audio.as_deref();
        let forget = |r: &[String]| r.iter().for_each(|t| crate::relay::forget(t));
        let curl = CString::new(url).map_err(|_| "the address has a zero byte".to_string())?;
        let mut opts = vec![];
        for (k, v) in [("http-user-agent", user_agent), ("http-referrer", referer)] {
            if let Some(v) = v.filter(|v| !v.contains(['\n', '\r', '\0'])) {
                opts.push(CString::new(format!(":{k}={v}")).map_err(|_| "a header has a zero byte".to_string())?);
            }
        }
        let made = Self::with_media(
            wake,
            |inst| unsafe {
                let m = libvlc_media_new_location(inst, curl.as_ptr());
                if !m.is_null() {
                    for o in &opts {
                        libvlc_media_add_option(m, o.as_ptr());
                    }
                }
                m
            },
            audio,
            start,
        );
        match made {
            Ok(mut p) => {
                p.relayed = relayed;
                Ok(p)
            }
            Err(e) => {
                forget(&relayed);
                Err(e)
            }
        }
    }

    fn with_media(
        wake: Box<dyn Fn() + Send + Sync>,
        media: impl FnOnce(*mut libvlc_instance_t) -> *mut libvlc_media_t,
        audio: Option<&str>,
        start: Option<f64>,
    ) -> Result<Player, String> {
        // YGGDRASIL_PLAYER_DEBUG=1: VLC says what it does (on standard error)
        let mut args: Vec<CString> =
            vlc_args(std::env::var_os("YGGDRASIL_PLAYER_DEBUG").is_some()).iter().map(|a| CString::new(*a).unwrap()).collect();
        if cfg!(test) {
            // a test is never heard
            args.push(c"--aout=dummy".into());
        }
        let argv: Vec<*const c_char> = args.iter().map(|a| a.as_ptr()).collect();
        let caudio = match audio {
            Some(a) => Some(CString::new(a).map_err(|_| "the address has a zero byte".to_string())?),
            None => None,
        };
        unsafe {
            let inst = libvlc_new(argv.len() as c_int, argv.as_ptr());
            if inst.is_null() {
                return Err("VLC could not start (is libvlc installed?)".into());
            }
            let m = media(inst);
            if m.is_null() {
                libvlc_release(inst);
                return Err("VLC could not open it".into());
            }
            if let Some(a) = &caudio {
                libvlc_media_slaves_add(m, 1, 4, a.as_ptr());
            }
            if let Some(t) = start.filter(|t| t.is_finite() && *t > 0.0) {
                if let Ok(o) = CString::new(format!(":start-time={t:.1}")) {
                    libvlc_media_add_option(m, o.as_ptr());
                }
            }
            let mp = libvlc_media_player_new_from_media(m);
            if mp.is_null() {
                libvlc_media_release(m);
                libvlc_release(inst);
                return Err("VLC could not make a player".into());
            }
            let pics = Box::into_raw(Box::new(Pictures {
                back: vec![],
                w: 0,
                h: 0,
                media: m,
                shape: (0, 0),
                ask: None,
                shown: Mutex::new(Frame { w: 0, h: 0, shape: (0, 0), rgba: vec![], fresh: false }),
                wake,
            }));
            libvlc_video_set_format_callbacks(mp, format_cb, None);
            libvlc_video_set_callbacks(mp, lock_cb, None, Some(display_cb), pics as *mut c_void);
            Ok(Player { inst, mp, pics, over: vec![], relayed: vec![] })
        }
    }

    /// `f` is called from VLC's thread whenever what plays has come to its end or cannot go on, also while nothing draws the
    /// window. It may not use this player.
    pub fn when_over(&mut self, f: Over) {
        // libvlc_MediaPlayerEndReached and libvlc_MediaPlayerEncounteredError
        const KINDS: [c_int; 2] = [0x109, 0x10a];
        let f = Box::into_raw(Box::new(f));
        self.over.push(f);
        // SAFETY: `f` is freed after the player, and its events end with it
        unsafe {
            let events = libvlc_media_player_event_manager(self.mp);
            for kind in KINDS {
                libvlc_event_attach(events, kind, over_cb, f as *mut c_void);
            }
        }
    }

    pub fn play(&self) {
        unsafe {
            libvlc_media_player_play(self.mp);
        }
    }
    pub fn set_pause(&self, pause: bool) {
        unsafe { libvlc_media_player_set_pause(self.mp, pause as c_int) }
    }
    pub fn state(&self) -> State {
        match unsafe { libvlc_media_player_get_state(self.mp) } {
            0..=2 => State::Opening,
            3 => State::Playing,
            4 => State::Paused,
            5 => State::Stopped,
            6 => State::Ended,
            _ => State::Error,
        }
    }
    /// Where it is, in milliseconds (-1 before it knows).
    pub fn time(&self) -> i64 {
        unsafe { libvlc_media_player_get_time(self.mp) }
    }
    pub fn set_time(&self, ms: i64) {
        unsafe { libvlc_media_player_set_time(self.mp, ms.max(0)) }
    }
    /// How long it is, in milliseconds (0 or -1 before it knows).
    pub fn length(&self) -> i64 {
        unsafe { libvlc_media_player_get_length(self.mp) }
    }
    /// 0 to 125 (VLC's 100 is the file's own loudness).
    pub fn set_volume(&self, v: i32) {
        unsafe {
            libvlc_audio_set_volume(self.mp, v.clamp(0, 125));
        }
    }
    pub fn audio_tracks(&self) -> Vec<(i32, String)> {
        unsafe { tracks(libvlc_audio_get_track_description(self.mp)) }
    }
    pub fn audio_track(&self) -> i32 {
        unsafe { libvlc_audio_get_track(self.mp) }
    }
    pub fn set_audio_track(&self, id: i32) {
        unsafe {
            libvlc_audio_set_track(self.mp, id);
        }
    }
    /// The subtitle tracks (id -1 is "off").
    pub fn subtitles(&self) -> Vec<(i32, String)> {
        unsafe { tracks(libvlc_video_get_spu_description(self.mp)) }
    }
    pub fn subtitle(&self) -> i32 {
        unsafe { libvlc_video_get_spu(self.mp) }
    }
    pub fn set_subtitle(&self, id: i32) {
        unsafe {
            libvlc_video_set_spu(self.mp, id);
        }
    }
    /// What is played when it is sound without a picture; None for a film, and while VLC does not know the file's tracks yet.
    pub fn song(&self) -> Option<Song> {
        // SAFETY: the pictures and the file live as long as this player, and the file's address never changes
        unsafe {
            let media = std::ptr::addr_of!((*self.pics).media).read();
            let kinds = ask_tracks(media).0;
            if !kinds.contains(&0) || kinds.contains(&1) {
                return None;
            }
            let tag = |n: c_int| {
                let said = libvlc_media_get_meta(media, n);
                if said.is_null() {
                    return None;
                }
                let text = CStr::from_ptr(said).to_string_lossy().trim().to_string();
                libvlc_free(said as *mut c_void);
                (!text.is_empty()).then_some(text)
            };
            // libvlc_meta_t: Title, Artist and Album
            Some(Song { title: tag(0), artist: tag(1), album: tag(4) })
        }
    }
    /// Runs `f` on the latest picture (the window takes it from here).
    pub fn with_frame<R>(&self, f: impl FnOnce(&mut Frame) -> R) -> Option<R> {
        let pics = unsafe { &*self.pics };
        pics.shown.lock().ok().map(|mut g| f(&mut g))
    }
}

unsafe fn tracks(list: *mut TrackDescription) -> Vec<(i32, String)> {
    let mut out = vec![];
    let mut t = list;
    while !t.is_null() {
        let name = if (*t).name.is_null() { String::new() } else { CStr::from_ptr((*t).name).to_string_lossy().into_owned() };
        out.push(((*t).id, name));
        t = (*t).next;
    }
    if !list.is_null() {
        libvlc_track_description_list_release(list);
    }
    out
}

impl Drop for Player {
    fn drop(&mut self) {
        unsafe {
            // stop first: it waits for VLC's threads, so nothing calls back into the pictures after they are freed
            libvlc_media_player_stop(self.mp);
            libvlc_media_player_release(self.mp);
            self.over.iter().for_each(|f| drop(Box::from_raw(*f)));
            let pics = Box::from_raw(self.pics);
            libvlc_media_release(pics.media);
            libvlc_release(self.inst);
        }
        for t in &self.relayed {
            crate::relay::forget(t);
        }
    }
}

/// libVLC's options. Off the network by default: VLC never looks up a file's tags or its cover art online
/// (`--no-metadata-network-access`: in VLC 3 the online tag and cover-art finders both check it; the old `--album-art` policy
/// is gone, VLC 3.0.24 only warns about it), so playing a file tells nobody what is being played. A stream still plays from
/// its own address.
fn vlc_args(debug: bool) -> [&'static str; 6] {
    let talk = if debug { "--verbose=2" } else { "--quiet" };
    ["--no-video-title-show", "--no-osd", "--no-snapshot-preview", talk, "--no-stats", "--no-metadata-network-access"]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// libvlc_new refuses an option it does not know (NULL): these are VLC 3's. Where libVLC cannot start at all (a build
    /// machine with the library but not its plugins), there is nothing to ask and the test says so.
    #[test]
    fn libvlc_takes_the_options() {
        let start = |list: &[&str]| {
            let args: Vec<CString> = list.iter().map(|a| CString::new(*a).unwrap()).collect();
            let argv: Vec<*const c_char> = args.iter().map(|a| a.as_ptr()).collect();
            // SAFETY: the arguments live until the call returns; the instance is released at once
            unsafe {
                let inst = libvlc_new(argv.len() as c_int, argv.as_ptr());
                let ok = !inst.is_null();
                if ok {
                    libvlc_release(inst);
                }
                ok
            }
        };
        if !start(&["--quiet"]) {
            eprintln!("libVLC does not start here (no plugins?): the options cannot be checked");
            return;
        }
        assert!(start(&vlc_args(false)), "libvlc refused an option");
    }

    #[test]
    fn vlc_looks_nothing_up_online() {
        for debug in [false, true] {
            let a = vlc_args(debug);
            assert!(a.contains(&"--no-metadata-network-access"));
            assert!(!a.iter().any(|x| x.starts_with("--album-art")), "VLC 3 no longer has it (it only warns)");
            assert!(!a.iter().any(|x| x.contains("metadata-network-access") && !x.starts_with("--no-")), "nothing turns it back on");
        }
    }

    fn track(width: u32, height: u32, sar: (u32, u32), orientation: i32) -> VideoTrack {
        VideoTrack { height, width, sar_num: sar.0, sar_den: sar.1, frame_rate_num: 25, frame_rate_den: 1, orientation }
    }

    /// The buffers are what VLC 3.0.24 passes for films of these sizes, decoded in software.
    #[test]
    fn the_film_s_own_size_counts_not_the_decoder_s() {
        for (film, buffer) in [((1280, 720), (1280, 738)), ((1920, 1080), (1920, 1090)), ((854, 480), (864, 482)), ((640, 360), (640, 386))]
        {
            assert_eq!(film_shape(&[track(film.0, film.1, (1, 1), 0)], buffer), Some(film));
        }
        assert_eq!(film_shape(&[track(720, 576, (16, 11), 0)], (720, 578)), Some((1047, 576)), "a DVD's wide pixels");
        assert_eq!(film_shape(&[track(1280, 720, (1, 1), 5)], (738, 1280)), Some((720, 1280)), "a phone's film on its side");
        assert_eq!(film_shape(&[track(720, 480, (8, 9), 6)], (496, 720)), Some((480, 640)), "both");
        // not known yet, and pixel shapes that make no sense
        assert_eq!(film_shape(&[], (864, 482)), None);
        assert_eq!(film_shape(&[track(0, 0, (0, 0), 0)], (864, 482)), None);
        for sar in [(0, 0), (1, 0), (0, 1), (u32::MAX, 1), (1, u32::MAX)] {
            assert_eq!(film_shape(&[track(640, 360, sar, 0)], (640, 386)), Some((640, 360)), "{sar:?}");
        }
        assert_eq!(film_shape(&[track(4, 4, (0, 0), 0)], (16, 16)), Some((4, 4)), "never a width of nothing");
        // several video tracks: the one these pictures can be of
        let two = [track(1920, 1080, (1, 1), 0), track(640, 360, (1, 1), 0)];
        assert_eq!(film_shape(&two, (640, 386)), Some((640, 360)));
        assert_eq!(film_shape(&two, (1920, 1090)), Some((1920, 1080)));
        // a stream that went from 480 lines to 1080, or back, while the list still has the size before
        assert_eq!(film_shape(&[track(854, 480, (1, 1), 0)], (1920, 1090)), None);
        assert_eq!(film_shape(&[track(1920, 1080, (1, 1), 0)], (864, 482)), None);
    }

    /// Films of one white picture played by the real libVLC: the size and the shape of what arrives, white to every corner. Where
    /// libVLC or its H.264 decoder is missing (a build machine with the library alone) nothing arrives, and the test says so.
    #[test]
    fn real_films_arrive_in_their_own_size() {
        // the transport stream says its size only once it plays: its picture keeps the buffer's size, its shape is right
        for (name, size, shape) in [
            ("720p.mp4", Some((1280, 720)), (1280, 720)),
            ("1080p.mp4", Some((1920, 1080)), (1920, 1080)),
            ("dvd.mp4", Some((1046, 576)), (1047, 576)),
            ("phone.mp4", Some((360, 640)), (360, 640)),
            ("broadcast.ts", None, (854, 480)),
        ] {
            let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/films").join(name);
            let Ok(p) = Player::open(&path, Box::new(|| {})) else {
                eprintln!("libVLC does not start here (no plugins?): no film can be played");
                return;
            };
            p.play();
            let mut got = None;
            for _ in 0..200 {
                std::thread::sleep(std::time::Duration::from_millis(25));
                got = p.with_frame(|f| (f.w > 0).then(|| ((f.w, f.h), f.shape, f.rgba.clone()))).flatten();
                if got.as_ref().is_some_and(|g| g.1 == shape) {
                    break;
                }
            }
            let Some(((w, h), seen, rgba)) = got else {
                eprintln!("no picture of {name} arrived (no decoder?): films cannot be checked here");
                return;
            };
            assert_eq!(seen, shape, "{name}");
            if let Some(size) = size {
                assert_eq!((w, h), size, "{name}");
            }
            for (x, y) in [(0, 0), (w - 1, 0), (0, h - 1), (w - 1, h - 1)] {
                assert!(rgba[(y * w + x) * 4 + 1] > 200, "{name}: the corner {x}, {y} is not white");
            }
        }
    }

    /// Real sound files: what they say about themselves, and no picture. A film is no song.
    #[test]
    fn a_sound_file_says_what_it_is() {
        let some = |s: &str| Some(s.to_string());
        let tagged = Song { title: some("Test tone"), artist: some("Nobody Known"), album: some("Made for a test") };
        let plain = Song { title: some("plain.wav"), artist: None, album: None };
        for (name, says) in [("sounds/tagged.mp3", Some(tagged)), ("sounds/plain.wav", Some(plain)), ("films/720p.mp4", None)] {
            let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests").join(name);
            let Ok(mut p) = Player::open(&path, Box::new(|| {})) else {
                eprintln!("libVLC does not start here (no plugins?): nothing can be played");
                return;
            };
            assert_eq!(p.song(), None, "nothing is known before it plays");
            let (over, is_over) = std::sync::mpsc::channel();
            p.when_over(Box::new(move || over.send(()).unwrap()));
            p.play();
            let known = || unsafe { !ask_tracks((*p.pics).media).0.is_empty() };
            for _ in 0..200 {
                std::thread::sleep(std::time::Duration::from_millis(25));
                if known() {
                    break;
                }
            }
            if !known() {
                eprintln!("no track of {name} is known (no decoder?): it cannot be checked here");
                return;
            }
            // the tags can come a moment after the tracks
            for _ in 0..40 {
                if p.song() == says {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(25));
            }
            assert_eq!(p.song(), says, "{name}");
            if says.is_some() {
                // a second long
                assert_eq!(is_over.recv_timeout(std::time::Duration::from_secs(20)), Ok(()), "{name}");
                assert_eq!(p.state(), State::Ended);
            }
        }
    }

    #[test]
    fn big_pictures_are_scaled_to_3840_wide_keeping_the_shape() {
        assert_eq!(picture_size(1920, 1080), (1920, 1080));
        assert_eq!(picture_size(7680, 4320), (3840, 2160));
        assert_eq!(picture_size(1279, 721), (1278, 720), "even sizes");
    }
}

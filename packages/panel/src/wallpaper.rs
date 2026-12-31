//! The wallpaper: the chosen picture, made to fill each screen on a thread of its own. The panel's main thread, which draws the
//! bar, the dock and the pop-ups and hears the pointer, only asks for it and shows it when it is there. Until then a screen keeps
//! what it shows; before the first picture that is nothing at all, so the compositor's own dark ground is seen.
//!
//! There is one thread for each picture file: it reads the file once, makes the picture for every screen that wants it, and ends.
//! A newer wish ends its work at the next row, or the next piece of the file. A finished picture is shared memory that the
//! compositor reads as it is, so the panel never copies one. It keeps those the screens show, until others take their place.
//!
//! A picture with a day file (`day = NAME.day` in its text file) is made from that in place of the picture file, in the light of the
//! moment or in the one chosen for it; when it is made again is in daywall.rs. The day file is read anew each time and kept no
//! longer than the picture takes, for a photo costs no more memory either.

use crate::daywall::{self, After, Lights, Lit, Pick};
use crate::unpack::Turn;
use crate::{fylgja, Kind, State, Surf};
use calloop::channel::Sender;
use resvg::tiny_skia::Pixmap;
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::os::fd::AsFd;
use std::path::Path;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use wayland_client::protocol::{wl_buffer::WlBuffer, wl_shm, wl_shm::WlShm};
use wayland_client::QueueHandle;
use yggdrasil_conf::scaler::{self, Picture};
use yggdrasil_conf::wallfacts::Facts;
use yggdrasil_conf::wallpapers::Light;
use yggdrasil_daylight::Day;

use crate::under::Edges;

/// A picture in its light, and the size it is made for in the screen's own points.
pub type Key = (Pick, u32, u32);

/// What a thread tells the panel.
pub enum News {
    /// A finished picture: rows of blue, green, red and alpha.
    Ready(Key, Filled, After),
    /// A file that cannot be shown, and why.
    Bad(Pick, String),
    /// The game that runs (its process), if one does.
    Game(Option<u32>),
}

/// A finished picture in shared memory, and how dark and how bright it is along its edges.
pub struct Filled {
    file: File,
    edges: Box<Edges>,
}

/// A picture file as it was read.
enum Source {
    /// With what its text file says of how it lies on a screen, and the turn that goes when the points do (none in a test).
    Points(Picture, Box<Facts>, After, Option<Turn>),
    /// A picture's day, and what there is to see of it.
    Day(Box<Lit>),
    /// The kinds that Settings does not offer and that a file named by hand can still be (SVG, GIF): resvg draws them, at each
    /// size anew.
    Drawn(String),
}

/// Reads a picture file, as long as it is not told to stop.
type ReadFile = dyn Fn(&Pick, &dyn Fn() -> bool) -> Result<Source, String> + Send + Sync;

/// A picture file that is being made for the screens.
struct Job {
    pick: Pick,
    now: Mutex<Now>,
    more: Condvar,
}

#[derive(Default)]
struct Now {
    /// The sizes still wanted; the thread takes the first. None at all: the thread gives up what it is at.
    todo: Vec<(u32, u32)>,
    /// The sizes whose answer is on its way to the main thread.
    sent: Vec<(u32, u32)>,
    /// The thread has ended, or is about to: it takes no more.
    over: bool,
}

/// How long a thread that has mixed the light of a moment waits for another screen that wants it too: they are told that they are
/// seen one after the other.
const OTHERS: Duration = Duration::from_millis(100);

impl Job {
    fn now(&self) -> MutexGuard<'_, Now> {
        self.now.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The size to make now; with none the job is over.
    fn next(&self) -> Option<(u32, u32)> {
        let mut now = self.now();
        now.over |= now.todo.is_empty();
        now.todo.first().copied().filter(|_| !now.over)
    }

    /// The thread's work: the file is read once, whatever it is made for.
    fn work(&self, read: &ReadFile, tell: &Sender<News>) {
        let made = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let source = read(&self.pick, &|| self.next().is_none())?;
            loop {
                if let Source::Day(_) = source {
                    let _others = self.more.wait_timeout_while(self.now(), OTHERS, |now| now.todo.is_empty());
                }
                let Some(size) = self.next() else { break };
                let Some(made) = make(&source, size, &|| !self.now().todo.contains(&size))? else { continue };
                let mut now = self.now();
                if let Some(i) = now.todo.iter().position(|s| *s == size) {
                    now.todo.remove(i);
                    now.sent.push(size);
                    if debug() {
                        eprintln!("yggdrasil-panel: wallpaper made: {} x {} of {}", size.0, size.1, self.pick.path);
                    }
                    let _ = tell.send(News::Ready((self.pick.clone(), size.0, size.1), made, source.after()));
                }
            }
            Ok(())
        }));
        let made = made.unwrap_or_else(|_| Err("reading it went wrong".into()));
        // (a day's tables are too small to go back by themselves, and there is one each minute)
        // SAFETY: it only gives freed memory back to the system
        unsafe { libc::malloc_trim(0) };
        let mut now = self.now();
        now.over = true;
        // (what is given up half read also ends with an error, but then nothing is wanted any more)
        if let (Err(why), false) = (made, now.todo.is_empty()) {
            let left = std::mem::take(&mut now.todo);
            now.sent.extend(left);
            let _ = tell.send(News::Bad(self.pick.clone(), why));
        }
    }
}

impl Source {
    fn after(&self) -> After {
        match self {
            Source::Points(_, _, after, _) => after.clone(),
            Source::Day(lit) => lit.after.clone(),
            Source::Drawn(_) => After::default(),
        }
    }
}

/// The picture in shared memory, `w` x `h` points; None when `stop` said so.
fn make(source: &Source, (w, h): (u32, u32), stop: &dyn Fn() -> bool) -> Result<Option<Filled>, String> {
    let memory = || -> std::io::Result<(File, memmap2::MmapMut)> {
        // (the name all the panel's pictures have: the leak watch goes by it)
        let file = File::from(rustix::fs::memfd_create(c"yggdrasil-panel", rustix::fs::MemfdFlags::CLOEXEC)?);
        file.set_len(w as u64 * h as u64 * 4)?;
        // SAFETY: nobody else has the file yet
        let map = unsafe { memmap2::MmapMut::map_mut(&file)? };
        Ok((file, map))
    };
    let (file, mut map) = memory().map_err(|e| e.to_string())?;
    let done = match source {
        Source::Day(lit) => {
            let (w, h) = (w as usize, h as usize);
            lit.day.cover(&lit.look, &lit.facts.place(lit.day.size(), (w, h)), &mut map, w, h, stop)
        }
        Source::Points(picture, facts, _, turn) => {
            let (w, h) = (w as usize, h as usize);
            let stop = || {
                turn.iter().for_each(Turn::heard);
                stop()
            };
            scaler::cover(picture, &facts.place((picture.w, picture.h), (w, h)), &mut map, w, h, stop)
        }
        Source::Drawn(path) => {
            let Some(_turn) = Turn::wait(stop) else { return Ok(None) };
            let drawn = fylgja::load_cover(path, w, h).ok_or("it is not a picture that can be shown")?;
            for (to, [r, g, b, a]) in map.as_chunks_mut::<4>().0.iter_mut().zip(drawn.data().as_chunks::<4>().0) {
                *to = [*b, *g, *r, *a];
            }
            true
        }
    };
    let edges = done.then(|| Box::new(Edges::of(&map, w, h)));
    Ok(edges.map(|edges| Filled { file, edges }))
}

/// A picture's small copy for the notch, with round corners: cut as it is on a screen. None for a picture that no screen can show.
pub fn small(path: &Path, (w, h): (u32, u32), radius: f32) -> Option<Pixmap> {
    let path = path.display().to_string();
    let (picture, facts, turn) = match read_file(&path, &|| false).ok()? {
        Source::Points(picture, facts, _, turn) => (picture, facts, turn),
        _ => {
            let _turn = Turn::wait(&|| false);
            return fylgja::load_image(&path, w, h, radius);
        }
    };
    let mut small = Pixmap::new(w, h)?;
    let (w, h) = (w as usize, h as usize);
    scaler::cover(&picture, &facts.place((picture.w, picture.h), (w, h)), small.data_mut(), w, h, || {
        turn.iter().for_each(Turn::heard);
        false
    });
    small.data_mut().as_chunks_mut::<4>().0.iter_mut().for_each(|p| p.swap(0, 2));
    fylgja::round_corners(&mut small, radius);
    Some(small)
}

// ---------------------------------------------------------------- the picture files

/// How much memory a picture may take while it is unpacked: the largest cameras' 200 million points, and some more.
const MOST_MEMORY: u64 = 1 << 30;
/// How long a file of the other kinds may be, which are read as a whole.
const MOST_BYTES: u64 = 64 << 20;

/// Whether the panel says in the log what it does.
fn debug() -> bool {
    std::env::var_os("YGGDRASIL_PANEL_DEBUG").is_some()
}

/// `each`: the bytes that one point takes, with what its decoder needs beside it.
fn not_too_large(w: u64, h: u64, each: u64) -> Result<(), String> {
    if w * h * each > MOST_MEMORY {
        return Err(format!("{w} x {h} points are too many"));
    }
    Ok(())
}

const NO_LONGER: &str = "no longer wanted";

/// A file that cannot be read any further once its picture is not wanted any more: whatever decodes it ends.
struct Wanted<'a> {
    file: File,
    stop: &'a dyn Fn() -> bool,
    turn: &'a Turn,
}

impl Read for Wanted<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if (self.stop)() {
            return Err(std::io::Error::other(NO_LONGER));
        }
        self.turn.reads(|| self.file.read(buf))
    }
}

impl Seek for Wanted<'_> {
    fn seek(&mut self, to: SeekFrom) -> std::io::Result<u64> {
        self.file.seek(to)
    }
}

/// The day of a picture that has one, else the picture itself.
fn read(pick: &Pick, stop: &dyn Fn() -> bool) -> Result<Source, String> {
    let facts = Facts::of(Path::new(&pick.path));
    if facts.day.is_empty() {
        return read_file(&pick.path, stop);
    }
    match Day::beside(Path::new(&pick.path), &facts.day) {
        Ok(day) => Ok(Source::Day(Box::new(Lit::new(day, pick, facts)))),
        Err(why) => {
            let mut still = read_file(&pick.path, stop)?;
            if let Source::Points(_, facts, after, _) = &mut still {
                *after = daywall::faulty(pick, &facts.day, &why);
            }
            Ok(still)
        }
    }
}

/// The kind of these three is told from what is in the file, not from its name (for the others resvg goes by the name too).
fn read_file(path: &str, stop: &dyn Fn() -> bool) -> Result<Source, String> {
    use std::os::unix::fs::OpenOptionsExt;
    // (opening a pipe would wait for somebody to write into it)
    let file = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK).open(path).map_err(|e| e.to_string())?;
    let about = file.metadata().map_err(|e| e.to_string())?;
    if !about.is_file() {
        return Err("it is not a file".into());
    }
    let turn = Turn::wait(stop).ok_or(NO_LONGER)?;
    let mut file = BufReader::with_capacity(64 << 10, Wanted { file, stop, turn: &turn });
    let head = file.fill_buf().map_err(|e| e.to_string())?;
    let picture = if head.starts_with(b"\x89PNG") {
        png(file)?
    } else if head.starts_with(b"\xff\xd8") {
        jpeg(file)?
    } else if head.starts_with(b"RIFF") && head.get(8..12) == Some(b"WEBP") {
        webp(file, stop)?
    } else if about.len() > MOST_BYTES {
        return Err(format!("{} bytes are too many", about.len()));
    } else {
        return Ok(Source::Drawn(path.into()));
    };
    Ok(Source::Points(picture, Box::new(Facts::of(Path::new(path))), After::default(), Some(turn)))
}

/// The picture in a file, for who wants its colours: the kinds that are drawn at each size anew are drawn small. None: it cannot be read.
/// The turn is to be kept as long as the picture.
pub fn decoded(path: &Path, stop: &dyn Fn() -> bool) -> Option<(Picture, Turn)> {
    match read_file(path.to_str()?, stop).ok()? {
        Source::Points(picture, _, _, turn) => Some((picture, turn?)),
        Source::Drawn(path) => {
            let turn = Turn::wait(stop)?;
            let drawn = fylgja::load_cover(&path, 256, 256)?;
            Some((Picture { w: 256, h: 256, alpha: true, data: drawn.take() }, turn))
        }
        Source::Day(_) => None,
    }
}

fn png(file: impl BufRead + Seek) -> Result<Picture, String> {
    let mut decoder = png::Decoder::new(file);
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().map_err(|e| e.to_string())?;
    let (w, h) = (reader.info().width, reader.info().height);
    not_too_large(w as u64, h as u64, 4)?;
    let (points, read) = (w as usize * h as usize, reader.output_buffer_size().ok_or("it is too large")?);
    let kind = reader.output_color_type().0;
    let alpha = matches!(kind, png::ColorType::Rgba | png::ColorType::GrayscaleAlpha);
    // (grey points become coloured ones where they lie, from the last to the first: a second copy would be as large again)
    let mut data = vec![0; read.max(points * if alpha { 4 } else { 3 })];
    reader.next_frame(&mut data[..read]).map_err(|e| e.to_string())?;
    match kind {
        png::ColorType::Grayscale => {
            for i in (0..points).rev() {
                let v = data[i];
                data[i * 3..][..3].fill(v);
            }
        }
        png::ColorType::GrayscaleAlpha => {
            for i in (0..points).rev() {
                let (v, a) = (data[i * 2], data[i * 2 + 1]);
                data[i * 4..][..4].copy_from_slice(&[v, v, v, a]);
            }
        }
        _ => {}
    }
    Ok(picture(w as usize, h as usize, alpha, data))
}

fn jpeg(file: impl BufRead + Seek) -> Result<Picture, String> {
    use zune_jpeg::zune_core::{colorspace::ColorSpace, options::DecoderOptions};
    let side = u16::MAX as usize;
    let options = DecoderOptions::default().jpeg_set_out_colorspace(ColorSpace::RGB).set_max_width(side).set_max_height(side);
    let mut decoder = zune_jpeg::JpegDecoder::new_with_options(file, options);
    decoder.decode_headers().map_err(|e| e.to_string())?;
    let info = decoder.info().ok_or("it has no size")?;
    // (one that gets sharper as it comes in is kept as a whole in another form too, two bytes for each colour of a point)
    not_too_large(info.width as u64, info.height as u64, if info.sof.is_sequential_dct() { 4 } else { 9 })?;
    // a file that ends in the middle is broken, not a picture that is grey from there on (what comes before the picture may be
    // odd: many cameras' and programs' files are)
    decoder.set_options(options.set_strict_mode(true));
    let data = decoder.decode().map_err(|e| e.to_string())?;
    Ok(picture(info.width as usize, info.height as usize, false, data))
}

fn webp(mut file: impl BufRead, stop: &dyn Fn() -> bool) -> Result<Picture, String> {
    let mut all = vec![];
    file.read_to_end(&mut all).map_err(|e| e.to_string())?;
    // (its decoder does not hear that it is to stop)
    if stop() {
        return Err(NO_LONGER.into());
    }
    let mut decoder = image_webp::WebPDecoder::new(std::io::Cursor::new(all)).map_err(|e| e.to_string())?;
    let (w, h) = decoder.dimensions();
    not_too_large(w as u64, h as u64, 6)?;
    let mut data = vec![0; decoder.output_buffer_size().ok_or("it is too large")?];
    decoder.read_image(&mut data).map_err(|e| e.to_string())?;
    Ok(picture(w as usize, h as usize, decoder.has_alpha(), data))
}

fn picture(w: usize, h: usize, alpha: bool, mut data: Vec<u8>) -> Picture {
    if alpha {
        for p in data.as_chunks_mut::<4>().0 {
            let a = p[3] as u32;
            for c in &mut p[..3] {
                let v = *c as u32 * a + 128;
                *c = ((v + (v >> 8)) >> 8) as u8;
            }
        }
    }
    Picture { w, h, alpha, data }
}

// ---------------------------------------------------------------- the panel's side

/// The finished pictures, and the one being made.
pub struct Walls {
    pub tell: Sender<News>,
    /// What is chosen, and its light.
    pub pick: Option<Pick>,
    pub lights: Lights,
    read: Arc<ReadFile>,
    job: Option<Arc<Job>>,
    /// The pictures the screens show, kept so that a surface made again (a game ends, a screen comes back) has its own at once.
    ready: Vec<(Key, Filled)>,
    /// A picture has come: what no screen shows any more can go.
    tidy: bool,
    /// The file that could not be shown, and whether to try it again all the same.
    bad: Option<(Pick, bool)>,
    /// What the log was told of a day file.
    fault: Option<String>,
}

impl Walls {
    pub fn new(tell: Sender<News>) -> Walls {
        let (pick, lights, read) = (None, Lights::new(), Arc::new(read));
        Walls { tell, pick, lights, read, job: None, ready: vec![], tidy: false, bad: None, fault: None }
    }

    /// Has the picture made for these sizes, and for no others any more. It does not wait: they come as `News`.
    fn ask(&mut self, pick: &Pick, mut sizes: Vec<(u32, u32)>) {
        let mut sent = vec![];
        if let Some(job) = &self.job {
            let mut now = job.now();
            if job.pick != *pick {
                now.todo.clear();
            } else {
                sizes.retain(|s| !now.sent.contains(s));
                if !now.over {
                    now.todo = sizes;
                    job.more.notify_all();
                    return;
                }
                sent = now.sent.clone();
            }
        }
        if sizes.is_empty() || self.bad.as_ref().is_some_and(|(p, again)| p == pick && !again) {
            return;
        }
        let now = Mutex::new(Now { todo: sizes, sent, over: false });
        let job = Arc::new(Job { pick: pick.clone(), now, more: Condvar::new() });
        self.job = Some(job.clone());
        let (read, tell) = (self.read.clone(), self.tell.clone());
        // (as much stack as the main thread has: resvg goes through an SVG's groups one inside the other)
        let thread = std::thread::Builder::new().name("wallpaper".into()).stack_size(8 << 20);
        if let Err(e) = thread.spawn(move || job.work(&*read, &tell)) {
            let _ = self.tell.send(News::Bad(pick.clone(), e.to_string()));
        }
    }

    /// Takes in what a thread says; what was on its way when another picture was chosen counts no more. A file that cannot be
    /// shown gives a line for the log, once.
    pub fn hear(&mut self, news: News) -> Option<String> {
        let of = |pick: &Pick| self.job.clone().filter(|j| j.pick == *pick);
        match news {
            News::Game(game) => {
                self.lights.played(game, &mut self.pick);
                None
            }
            News::Ready(key, made, after) => {
                of(&key.0)?.now().sent.retain(|s| *s != (key.1, key.2));
                self.bad = None;
                self.lights.made(&after, &key.0);
                self.ready.push((key, made));
                self.tidy = true;
                let new = after.fault.is_some() && after.fault != self.fault;
                self.fault = after.fault;
                self.fault.clone().filter(|_| new)
            }
            News::Bad(pick, why) => {
                of(&pick)?;
                self.job = None;
                // (one that goes through the day and was up may be back in a minute: a drive, a package being replaced)
                if self.ready.iter().any(|(k, _)| k.0.same(&pick) && k.0.moment != pick.moment) {
                    self.lights.gone(&pick);
                }
                let new = self.bad.as_ref().is_none_or(|(p, _)| p.path != pick.path);
                let line = format!("{} cannot be shown as the wallpaper: {why}", pick.path);
                self.bad = Some((pick, false));
                new.then_some(line)
            }
        }
    }

    /// A file that could not be shown is tried once more, for it may be there by now: a wallpaper was chosen, or the surfaces are
    /// made again. True when there is one.
    pub fn try_again(&mut self) -> bool {
        self.bad.as_mut().map(|(_, again)| *again = true).is_some()
    }

    /// The picture that is to be up, and the light chosen for it.
    fn choose(&mut self, path: &str, light: Light) {
        self.lights.choose(&mut self.pick, path, light);
    }

    /// No screen has a wallpaper any more.
    pub fn forget(&mut self) {
        if let Some(job) = self.job.take() {
            job.now().todo.clear();
        }
        self.ready.clear();
        self.pick = None;
        self.lights.forget();
    }

    /// Brings the wallpaper's surfaces up to date, each with its size in the screen's own points: a picture that is there is
    /// shown, one that is not is made, and what the screen shows stays until then.
    fn show(&mut self, mut screens: Vec<(&mut Surf, (u32, u32))>, shm: &WlShm, qh: &QueueHandle<State>) {
        let Some(pick) = self.pick.clone() else { return };
        let mut missing = vec![];
        for (surf, points) in screens.iter_mut().filter(|(s, _)| s.configured && s.w > 0 && s.h > 0) {
            // (a surface that is made again shows what was there before, while the chosen picture is made or if it cannot be)
            let there = self.ready.iter().filter(|(k, _)| (k.1, k.2) == *points).max_by_key(|(k, _)| k.0 == pick);
            // (one that nobody sees keeps an earlier light until somebody does)
            let waits = there.is_some_and(|(k, _)| self.lights.keeps(surf, &k.0, &pick));
            if there.is_none_or(|(k, _)| k.0 != pick) && !waits && !missing.contains(points) {
                missing.push(*points);
            }
            let Some((key, made)) = there else { continue };
            // (one whose news was on its way when another was chosen does not take the place of what is up)
            if key.0 != pick && surf.stamp.as_ref().is_some_and(|s| s.key.0 != key.0) {
                continue;
            }
            if surf.stamp.as_ref().is_none_or(|s| s.key != *key || s.size != (surf.w, surf.h)) {
                surf.show(shm, qh, key, made);
            }
        }
        if std::mem::take(&mut self.tidy) {
            // (a surface that shows nothing yet will want those of the chosen picture, or what was up at its size)
            let bare = screens.iter().any(|(s, _)| s.stamp.is_none());
            let shown: Vec<&Key> = screens.iter().filter_map(|(s, _)| s.stamp.as_ref().map(|s| &s.key)).collect();
            let size_shown = |k: &Key| shown.iter().any(|s| (s.1, s.2) == (k.1, k.2));
            self.ready.retain(|(k, _)| shown.contains(&k) || bare && (k.0 == pick || !size_shown(k)));
        }
        self.ask(&pick, missing);
        let up: Vec<(&Surf, Option<&Pick>)> = screens.iter().map(|(s, _)| (&**s, s.stamp.as_ref().map(|s| &s.key.0))).collect();
        self.lights.ask(&pick, &up, qh);
    }
}

/// What a wallpaper's surface shows.
pub struct Shown {
    key: Key,
    /// The surface's size then, in logical pixels.
    size: (u32, u32),
    buffer: WlBuffer,
    /// What the bar, the dock and the taskbar lie on.
    pub edges: Edges,
}

impl Drop for Shown {
    /// (By then another one has its place, or the surface is gone.)
    fn drop(&mut self) {
        self.buffer.destroy();
    }
}

impl Surf {
    /// Shows a finished picture that was made for this surface's size.
    fn show(&mut self, shm: &WlShm, qh: &QueueHandle<State>, key: &Key, made: &Filled) {
        let (w, h) = (key.1 as i32, key.2 as i32);
        let pool = shm.create_pool(made.file.as_fd(), w * h * 4, qh, ());
        let buffer = pool.create_buffer(0, w, h, w * 4, wl_shm::Format::Argb8888, qh, Arc::default());
        pool.destroy();
        match &self.frac {
            Some((_, view)) => view.set_destination(self.w as i32, self.h as i32),
            None => self.wl.set_buffer_scale((key.1 / self.w).max(1) as i32),
        }
        self.wl.attach(Some(&buffer), 0, 0);
        self.wl.damage_buffer(0, 0, w, h);
        self.wl.commit();
        // (the one before goes here, when this one has its place)
        self.stamp = Some(Shown { key: key.clone(), size: (self.w, self.h), buffer, edges: *made.edges });
    }
}

impl State {
    /// The wallpaper of all screens, as far as it is there.
    pub fn draw_wallpaper(&mut self) {
        let Some(path) = self.model.fylgja.wall_current.as_ref().map(|p| p.display().to_string()) else { return };
        self.walls.choose(&path, self.model.fylgja.wall_conf.light(Path::new(&path)));
        let points = |s: &Surf| {
            let scale = self.buffer_scale_of(s);
            ((s.w as f32 * scale).round() as u32, (s.h as f32 * scale).round() as u32)
        };
        let points: Vec<(u32, u32)> = self.surfs.iter().map(points).collect();
        let edges = |s: &[Surf]| s.iter().map(|s| s.stamp.as_ref().map(|s| s.edges)).collect::<Vec<_>>();
        let before = edges(&self.surfs);
        let screens = self.surfs.iter_mut().zip(points).filter(|(s, _)| s.kind == Kind::Wallpaper);
        self.walls.show(screens.collect(), &self.shm, &self.qh);
        // (what lies on it may need another text: each looks for itself)
        self.dirty |= edges(&self.surfs) != before;
    }

    /// A thread has finished a picture, or cannot. Only the wallpaper is drawn: nothing else on the screen has changed.
    pub fn wallpaper_news(&mut self, news: News) {
        if let Some(line) = self.walls.hear(news) {
            eprintln!("yggdrasil-panel: {line}");
        }
        self.draw_wallpaper();
        let _ = self.conn.flush();
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::cleanup_tests::{at, wire, Wire};
    use calloop::channel::Channel;
    use std::os::unix::fs::FileExt;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Instant;
    use wayland_client::protocol::wl_compositor::WlCompositor;
    use wayland_client::Proxy;
    use wayland_protocols::wp::fractional_scale::v1::client::wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1;
    use wayland_protocols::wp::viewporter::client::wp_viewporter::WpViewporter;

    /// Waits as long as it takes (the limit is only there so that a mistake ends).
    pub fn until(what: &str, mut so: impl FnMut() -> bool) {
        let start = Instant::now();
        while !so() {
            assert!(start.elapsed() < Duration::from_secs(60), "{what}");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// Picture files whose reading goes on when the test says so. Each is one colour, the first letter of its name.
    #[derive(Default)]
    struct Files {
        begun: Mutex<Vec<String>>,
        may_go_on: Mutex<Vec<String>>,
        given_up: Mutex<Vec<String>>,
    }

    impl Files {
        fn read(&self, path: &str, stop: &dyn Fn() -> bool) -> Result<Source, String> {
            self.begun.lock().unwrap().push(path.into());
            let mut stopped = false;
            until("the reading is not let go on: whoever asked waits for it", || {
                // (a disk that does not answer does not hear either)
                stopped = path != "stuck" && stop();
                stopped || self.may_go_on.lock().unwrap().iter().any(|p| p == path)
            });
            if stopped {
                self.given_up.lock().unwrap().push(path.into());
                return Err("no longer wanted".into());
            }
            match path {
                "broken" => Err("it is broken".into()),
                "panics" => panic!("a decoder's mistake"),
                _ => {
                    let picture = Picture { w: 1, h: 1, alpha: false, data: path.as_bytes()[..1].repeat(3) };
                    Ok(Source::Points(picture, Default::default(), After::default(), None))
                }
            }
        }

        fn go_on(&self, path: &str) {
            self.may_go_on.lock().unwrap().push(path.into());
        }

        fn begun(&self) -> Vec<String> {
            self.begun.lock().unwrap().clone()
        }
    }

    /// The panel's side of it, with nobody behind the Wayland connection.
    pub struct Desk {
        pub walls: Walls,
        news: Channel<News>,
        files: Arc<Files>,
        pub wire: Wire,
        shm: WlShm,
        /// The light chosen for the picture.
        pub light: Light,
    }

    impl Desk {
        pub fn new() -> Desk {
            let (wire, files) = (wire(), Arc::new(Files::default()));
            let (tell, news) = calloop::channel::channel();
            let reading = files.clone();
            let read = Arc::new(move |pick: &Pick, stop: &dyn Fn() -> bool| reading.read(&pick.path, stop));
            let shm = wire.registry.bind(1, 1, &wire.qh, ());
            Desk { walls: Walls { read, ..Walls::new(tell) }, news, files, wire, shm, light: Light::Follows }
        }

        /// A screen's wallpaper surface, `w` x `h` logical pixels, as the compositor has just configured it.
        pub fn surface(&self, w: u32, h: u32) -> Surf {
            let (registry, qh) = (&self.wire.registry, &self.wire.qh);
            let wl = registry.bind::<WlCompositor, _, _>(2, 4, qh, ()).create_surface(qh, ());
            let scale = registry.bind::<WpFractionalScaleManagerV1, _, _>(3, 1, qh, ()).get_fractional_scale(&wl, qh, 0);
            let view = registry.bind::<WpViewporter, _, _>(4, 1, qh, ()).get_viewport(&wl, qh, ());
            Surf {
                id: 0,
                kind: Kind::Wallpaper,
                output: 0,
                wl,
                layer: None,
                w,
                h,
                want: (0, 0),
                gap: 0,
                configured: true,
                bufs: vec![],
                hits: vec![],
                hover: None,
                frac: Some((scale, view)),
                fscale: 1.0,
                stamp: None,
                seen: Default::default(),
                drawn: Default::default(),
                hides: vec![],
            }
        }

        pub fn show<const N: usize>(&mut self, path: &str, screens: [(&mut Surf, (u32, u32)); N]) {
            self.walls.choose(path, self.light);
            self.walls.show(screens.into(), &self.shm, &self.wire.qh);
        }

        /// Takes in the next thing a thread says; what goes to the log.
        pub fn hear(&mut self) -> Option<String> {
            let mut news = None;
            until("the thread says something", || {
                news = self.news.try_recv().ok();
                news.is_some()
            });
            self.walls.hear(news.unwrap())
        }

        /// The files are read as they are; how often that was.
        pub fn real(&mut self) -> Arc<AtomicUsize> {
            let times = Arc::new(AtomicUsize::new(0));
            let counted = times.clone();
            self.walls.read = Arc::new(move |pick: &Pick, stop: &dyn Fn() -> bool| {
                counted.fetch_add(1, Ordering::SeqCst);
                read(pick, stop)
            });
            times
        }

        /// How many finished pictures are kept.
        pub fn kept(&self) -> usize {
            self.walls.ready.len()
        }

        /// The moment of the picture that is being made, or was last.
        pub fn made_for(&self) -> i64 {
            self.walls.job.as_ref().unwrap().pick.moment.time
        }

        /// The points of the picture that came last.
        pub fn pixels(&self) -> Vec<u8> {
            points(&self.walls.ready.last().unwrap().1.file).into_flattened()
        }

        /// Every thread there was has ended, and none has anything more to say.
        pub fn nothing_goes_on(&mut self) {
            let job = self.walls.job.take();
            until("the thread ends", || job.as_ref().is_none_or(|j| Arc::strong_count(j) == 1));
            assert!(self.news.try_recv().is_err(), "nothing more is said");
        }
    }

    /// The moment whose light a surface shows.
    pub fn moment(s: &Surf) -> i64 {
        s.stamp.as_ref().unwrap().key.0.moment.time
    }

    /// What a surface shows: the picture and its size.
    pub fn shown(s: &Surf) -> Option<(&str, (u32, u32))> {
        s.stamp.as_ref().map(|s| (s.key.0.path.as_str(), (s.key.1, s.key.2)))
    }

    fn points(file: &File) -> Vec<[u8; 4]> {
        let mut all = vec![0; file.metadata().unwrap().len() as usize];
        file.read_exact_at(&mut all, 0).unwrap();
        all.as_chunks::<4>().0.to_vec()
    }

    /// What Match wallpaper finds in the pictures themselves: an accent that can be used, and the same at another size.
    #[test]
    fn the_twelve_pictures_have_the_same_colours_at_two_sizes() {
        use yggdrasil_conf::{contrast, scheme::SCHEMES, wallcolours};
        let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../wallpapers");
        let pictures = yggdrasil_conf::wallpapers::pictures_in(&folder);
        assert_eq!(pictures.len(), 12);
        for path in pictures {
            let (whole, _turn) = decoded(&path, &|| false).unwrap();
            let found = wallcolours::of(&whole);
            let accent = found.accent.unwrap();
            for page in SCHEMES.iter().flat_map(|s| [true, false].map(|dark| s.colours(dark).page)) {
                assert!(contrast::ratio(accent, page) >= 3.0, "{}: {accent:?} on {page:?}", path.display());
            }
            assert!(contrast::ratio(contrast::text_on(accent), accent) >= 4.5, "{}: {accent:?}", path.display());
            for (w, h) in [(430, 180), (1720, 720)] {
                let mut out = vec![0; w * h * 4];
                scaler::cover(&whole, &Facts::default().place((whole.w, whole.h), (w, h)), &mut out, w, h, || false);
                let data = out.as_chunks::<4>().0.iter().flat_map(|[b, g, r, _]| [*r, *g, *b]).collect();
                let other = wallcolours::of(&Picture { w, h, alpha: false, data });
                let near = (0..3).all(|k| other.accent.unwrap()[k].abs_diff(accent[k]) <= 6);
                assert!(near && other.light == found.light, "{} at {w} x {h}: {other:?}, not {found:?}", path.display());
            }
            println!("{}: {found:?}", path.display());
        }
    }

    #[test]
    fn the_panel_does_not_wait_for_the_picture() {
        let mut d = Desk::new();
        let mut s = d.surface(4, 3);
        // back before the file is read: nothing is shown, not even a colour
        d.show("a", [(&mut s, (8, 6))]);
        assert!(shown(&s).is_none() && d.news.try_recv().is_err());
        assert!(!d.wire.sent().iter().any(|r| r.0 == s.wl.id().protocol_id()), "the surface is left alone");
        d.files.go_on("a");
        assert_eq!(d.hear(), None);
        d.show("a", [(&mut s, (8, 6))]);
        assert_eq!(shown(&s), Some(("a", (8, 6))));
        assert_eq!(points(&d.walls.ready[0].1.file), [[b'a', b'a', b'a', 255]; 48]);
        d.nothing_goes_on();
    }

    #[test]
    fn the_old_picture_stays_until_the_new_one_is_there() {
        let mut d = Desk::new();
        let mut s = d.surface(4, 3);
        for path in ["a", "b"] {
            d.files.go_on(path);
        }
        d.show("a", [(&mut s, (4, 3))]);
        d.hear();
        d.show("a", [(&mut s, (4, 3))]);
        d.wire.sent();
        let old = s.stamp.as_ref().unwrap().buffer.clone();

        d.show("b", [(&mut s, (4, 3))]);
        assert_eq!(shown(&s), Some(("a", (4, 3))));
        assert_eq!(d.wire.sent(), [], "nothing is sent while it is made");
        d.hear();
        d.show("b", [(&mut s, (4, 3))]);
        assert_eq!(shown(&s), Some(("b", (4, 3))));
        // in one step, and only then the old one goes, here and in the compositor
        let sent = d.wire.sent();
        assert!(at(&sent, &s.wl, "attach") < at(&sent, &s.wl, "commit"));
        assert!(at(&sent, &s.wl, "commit") < at(&sent, &old, "destroy"));
        assert_eq!(d.walls.ready.iter().map(|(k, _)| k.0.path.as_str()).collect::<Vec<_>>(), ["b"]);
        // and a redraw of the panel does nothing to it
        d.show("b", [(&mut s, (4, 3))]);
        assert_eq!(d.wire.sent(), []);
        d.nothing_goes_on();
    }

    #[test]
    fn a_newer_wish_overtakes_the_older_one() {
        for old in ["a", "stuck"] {
            let mut d = Desk::new();
            let mut s = d.surface(4, 3);
            d.show(old, [(&mut s, (4, 3))]);
            until("the reading begins", || d.files.begun() == [old]);
            // in the middle of its work
            let first = d.walls.job.clone().unwrap();
            d.show("b", [(&mut s, (4, 3))]);
            if old == "a" {
                until("the older one gives up", || *d.files.given_up.lock().unwrap() == ["a"]);
            }
            d.files.go_on("b");
            d.hear();
            d.show("b", [(&mut s, (4, 3))]);
            assert_eq!(shown(&s), Some(("b", (4, 3))), "after {old}");
            // the older one is not heard of again, however late it comes
            d.files.go_on(old);
            until("the older thread ends", || Arc::strong_count(&first) == 1);
            d.nothing_goes_on();
        }
    }

    #[test]
    fn what_was_on_its_way_when_another_was_chosen_is_dropped() {
        let mut d = Desk::new();
        let mut s = d.surface(4, 3);
        for path in ["a", "broken"] {
            d.files.go_on(path);
            d.show(path, [(&mut s, (4, 3))]);
            let job = d.walls.job.clone().unwrap();
            until("the thread has said it", || job.now().sent.len() == 1);
            d.show("b", [(&mut s, (4, 3))]);
            assert_eq!(d.hear(), None, "{path} is not told to the log any more");
            d.show("b", [(&mut s, (4, 3))]);
            assert_eq!((shown(&s), d.walls.ready.len()), (None, 0), "{path}");
        }
        d.files.go_on("b");
        d.hear();
        d.show("b", [(&mut s, (4, 3))]);
        assert_eq!(shown(&s), Some(("b", (4, 3))));
        // the same when no wallpaper is wanted at all any more
        d.show("a", [(&mut s, (8, 6))]);
        let job = d.walls.job.clone().unwrap();
        until("the thread has said it", || job.now().sent.len() == 1);
        d.walls.forget();
        d.hear();
        assert_eq!(d.walls.ready.len(), 0);
        drop(job);
        d.nothing_goes_on();
    }

    #[test]
    fn two_screens_read_the_file_once() {
        let mut d = Desk::new();
        let (mut one, mut two, mut three) = (d.surface(4, 3), d.surface(4, 3), d.surface(4, 3));
        // the surfaces come one after the other, as at the start: the second while the file is read for the first
        d.show("a", [(&mut one, (4, 3))]);
        until("the reading begins", || d.files.begun() == ["a"]);
        d.show("a", [(&mut one, (4, 3)), (&mut two, (8, 6)), (&mut three, (8, 6))]);
        d.files.go_on("a");
        // finished and not taken in yet: not made again either
        let job = d.walls.job.clone().unwrap();
        until("both are made", || job.now().sent.len() == 2);
        d.show("a", [(&mut one, (4, 3)), (&mut two, (8, 6)), (&mut three, (8, 6))]);
        assert!(Arc::ptr_eq(&job, d.walls.job.as_ref().unwrap()) && job.now().todo.is_empty());
        drop(job);
        for _ in 0..2 {
            d.hear();
            d.show("a", [(&mut one, (4, 3)), (&mut two, (8, 6)), (&mut three, (8, 6))]);
        }
        assert_eq!([shown(&one), shown(&two), shown(&three)], [(4, 3), (8, 6), (8, 6)].map(|size| Some(("a", size))));
        assert_eq!((d.files.begun(), d.walls.ready.len()), (vec!["a".to_string()], 2), "read once, and one picture for each size");
        d.nothing_goes_on();
    }

    #[test]
    fn a_size_that_no_screen_has_any_more_is_not_made() {
        let mut d = Desk::new();
        let mut s = d.surface(4, 3);
        d.show("a", [(&mut s, (4, 3))]);
        until("the reading begins", || d.files.begun() == ["a"]);
        d.show("a", [(&mut s, (8, 6))]);
        d.files.go_on("a");
        d.hear();
        d.show("a", [(&mut s, (8, 6))]);
        assert_eq!(shown(&s), Some(("a", (8, 6))));
        assert_eq!(d.files.begun(), ["a"]);
        d.nothing_goes_on();
    }

    #[test]
    fn a_file_that_cannot_be_shown_changes_nothing_and_is_said_once() {
        let mut d = Desk::new();
        let mut s = d.surface(4, 3);
        for path in ["a", "broken", "panics"] {
            d.files.go_on(path);
        }
        d.show("a", [(&mut s, (4, 3))]);
        d.hear();
        d.show("a", [(&mut s, (4, 3))]);
        d.wire.sent();
        for (path, why) in [("broken", "it is broken"), ("panics", "reading it went wrong")] {
            d.show(path, [(&mut s, (4, 3))]);
            assert_eq!(d.hear(), Some(format!("{path} cannot be shown as the wallpaper: {why}")));
            // the panel is drawn many times a minute: that does not read the file again
            d.show(path, [(&mut s, (4, 3))]);
            assert!(d.walls.job.is_none());
            // made again, or chosen again: once more, and the log knows it already
            assert!(d.walls.try_again());
            d.show(path, [(&mut s, (4, 3))]);
            assert_eq!(d.hear(), None);
            assert_eq!(d.files.begun().iter().filter(|p| *p == path).count(), 2);
        }
        assert_eq!(shown(&s), Some(("a", (4, 3))));
        assert_eq!(d.wire.sent(), []);
        d.nothing_goes_on();
    }

    #[test]
    fn a_surface_made_again_shows_what_was_there() {
        let mut d = Desk::new();
        let mut s = d.surface(400, 100);
        d.files.go_on("a");
        d.show("a", [(&mut s, (800, 200))]);
        d.hear();
        d.show("a", [(&mut s, (800, 200))]);
        // its own picture at once: nothing is read
        let mut s = d.surface(400, 100);
        d.show("a", [(&mut s, (800, 200))]);
        assert_eq!((shown(&s), d.files.begun().len()), (Some(("a", (800, 200))), 1));
        // another scale and the same points: the same picture on another size of surface
        d.wire.sent();
        (s.w, s.h) = (200, 50);
        d.show("a", [(&mut s, (800, 200))]);
        let sent = d.wire.sent();
        assert!(at(&sent, &s.frac.as_ref().unwrap().1, "set_destination") < at(&sent, &s.wl, "commit"));
        // a file that cannot be shown was chosen since: a new surface shows the picture before it, not the empty ground
        d.files.go_on("broken");
        d.show("broken", [(&mut s, (800, 200))]);
        d.hear();
        let mut s = d.surface(400, 100);
        d.show("broken", [(&mut s, (800, 200))]);
        assert_eq!(shown(&s), Some(("a", (800, 200))));
        // a screen of another size waits for its own: a picture that jumps would be worse
        let mut other = d.surface(100, 100);
        d.show("a", [(&mut s, (800, 200)), (&mut other, (100, 100))]);
        assert_eq!(shown(&other), None);
        d.hear();
        d.show("a", [(&mut s, (800, 200)), (&mut other, (100, 100))]);
        assert_eq!(shown(&other), Some(("a", (100, 100))));
        d.nothing_goes_on();
        // no wallpaper at all any more
        d.walls.forget();
        assert!(d.walls.ready.is_empty());
    }

    #[test]
    fn a_surface_that_has_no_size_yet_finds_its_picture_later() {
        let mut d = Desk::new();
        let (mut one, mut two) = (d.surface(4, 3), d.surface(8, 6));
        d.files.go_on("a");
        d.show("a", [(&mut one, (4, 3)), (&mut two, (8, 6))]);
        let job = d.walls.job.clone().unwrap();
        until("both are made", || job.now().sent.len() == 2);
        drop(job);
        // the surfaces are made again now, and the compositor has answered the first one only
        let (mut one, mut two) = (d.surface(4, 3), d.surface(8, 6));
        two.configured = false;
        for _ in 0..2 {
            d.hear();
            d.show("a", [(&mut one, (4, 3)), (&mut two, (8, 6))]);
        }
        assert_eq!((shown(&one), shown(&two)), (Some(("a", (4, 3))), None));
        two.configured = true;
        d.show("a", [(&mut one, (4, 3)), (&mut two, (8, 6))]);
        assert_eq!((shown(&two), d.files.begun().len()), (Some(("a", (8, 6))), 1));
        // and once more, while a file that cannot be shown is the chosen one
        let mut one = d.surface(4, 3);
        one.configured = false;
        d.show("broken", [(&mut one, (4, 3))]);
        one.configured = true;
        d.show("broken", [(&mut one, (4, 3))]);
        assert_eq!(shown(&one), Some(("a", (4, 3))));
        d.files.go_on("broken");
        d.hear();
        d.nothing_goes_on();
    }

    #[test]
    fn what_is_up_gives_way_to_the_chosen_one_alone() {
        let mut d = Desk::new();
        let mut s = d.surface(4, 3);
        for path in ["a", "b"] {
            d.files.go_on(path);
        }
        d.show("a", [(&mut s, (4, 3))]);
        d.hear();
        d.show("a", [(&mut s, (4, 3))]);
        d.show("b", [(&mut s, (4, 3))]);
        // "c" is chosen in the same pass of the loop in which the news of "b" is taken in, and nothing was drawn in between
        d.hear();
        d.show("c", [(&mut s, (4, 3))]);
        assert_eq!((shown(&s), d.walls.ready.len()), (Some(("a", (4, 3))), 1));
        d.files.go_on("c");
        d.hear();
        d.show("c", [(&mut s, (4, 3))]);
        assert_eq!((shown(&s), d.walls.ready.len()), (Some(("c", (4, 3))), 1));
    }

    #[test]
    fn a_surface_that_is_not_ready_yet_finds_what_was_up() {
        let mut d = Desk::new();
        let (mut one, mut two) = (d.surface(4, 3), d.surface(8, 6));
        d.files.go_on("a");
        d.show("a", [(&mut one, (4, 3)), (&mut two, (8, 6))]);
        for _ in 0..2 {
            d.hear();
            d.show("a", [(&mut one, (4, 3)), (&mut two, (8, 6))]);
        }
        // the surfaces are made again while "b" is made, and it is there for the first one before the second has its size
        let (mut one, mut two) = (d.surface(4, 3), d.surface(8, 6));
        two.configured = false;
        d.show("b", [(&mut one, (4, 3)), (&mut two, (8, 6))]);
        d.files.go_on("b");
        d.hear();
        d.show("b", [(&mut one, (4, 3)), (&mut two, (8, 6))]);
        two.configured = true;
        d.show("b", [(&mut one, (4, 3)), (&mut two, (8, 6))]);
        assert_eq!((shown(&one), shown(&two)), (Some(("b", (4, 3))), Some(("a", (8, 6)))), "what was up, until the new one is there");
        d.hear();
        d.show("b", [(&mut one, (4, 3)), (&mut two, (8, 6))]);
        assert_eq!((shown(&two), d.walls.ready.len()), (Some(("b", (8, 6))), 2));
    }

    /// A folder of its own that goes with the test.
    pub struct Dir(pub PathBuf);

    impl Dir {
        pub fn new(name: &str) -> Dir {
            let dir = std::env::temp_dir().join(format!("panel-wallpaper-{name}-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            Dir(dir)
        }

        pub fn file(&self, name: &str, data: &[u8]) -> PathBuf {
            std::fs::write(self.0.join(name), data).unwrap();
            self.0.join(name)
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn png_of(kind: png::ColorType, depth: png::BitDepth, w: u32, h: u32, data: &[u8]) -> Vec<u8> {
        let mut out = vec![];
        let mut encoder = png::Encoder::new(&mut out, w, h);
        encoder.set_color(kind);
        encoder.set_depth(depth);
        if kind == png::ColorType::Indexed {
            encoder.set_palette(vec![10, 20, 30, 200, 100, 50]);
            encoder.set_trns(vec![255, 0]);
        }
        encoder.write_header().unwrap().write_image_data(data).unwrap();
        out
    }

    fn bytes(hex: &str) -> Vec<u8> {
        let hex: Vec<u8> = hex.bytes().filter(|c| !c.is_ascii_whitespace()).map(|c| (c as char).to_digit(16).unwrap() as u8).collect();
        hex.as_chunks::<2>().0.iter().map(|[a, b]| a << 4 | b).collect()
    }

    /// 16 x 8 points of red 201, green 40 and blue 90; and 8 x 512 of grey 130.
    const JPEG: &str = "ffd8ffe000104a46494600010100000100010000ffdb0043000302020302020303030304030304050805050404050a070706080c0a0c0c0b0a
        0b0b0d0e12100d0e110e0b0b1016101113141515150c0f171816141812141514ffdb00430103040405040509050509140d0b0d14141414141414141414141414
        14141414141414141414141414141414141414141414141414141414141414141414141414ffc00011080008001003012200021101031101ffc4001500010100
        000000000000000000000000000007ffc40014100100000000000000000000000000000000ffc4001501010100000000000000000000000000000308ffc40014
        110100000000000000000000000000000000ffda000c03010002110311003f0092002596ffd9";
    const GREY_JPEG: &str =
        "ffd8ffe000104a46494600010100000100010000ffdb0043000302020302020303030304030304050805050404050a070706080c0a0c0c0b
        0a0b0b0d0e12100d0e110e0b0b1016101113141515150c0f171816141812141514ffc0000b080200000801011100ffc400150001010000000000000000000000
        0000000003ffc40014100100000000000000000000000000000000ffda0008010100003f00a80000000000000000000000000000000fffd9";

    #[test]
    fn every_kind_of_picture_is_read() {
        use png::{BitDepth::*, ColorType::*};
        let dir = Dir::new("kinds");
        let mut webp = vec![];
        image_webp::WebPEncoder::new(&mut webp).encode(&[200, 100, 50, 128].repeat(4), 2, 2, image_webp::ColorType::Rgba8).unwrap();
        let mut solid = vec![];
        image_webp::WebPEncoder::new(&mut solid).encode(&[200, 100, 50].repeat(4), 2, 2, image_webp::ColorType::Rgb8).unwrap();
        // the grey one, 20000 x 8 points large: the size is behind the mark ffc0, and a block like the one before it is two zeros
        let mut wide = bytes(GREY_JPEG);
        let size = wide.windows(2).position(|b| b == [0xff, 0xc0]).unwrap() + 5;
        wide[size..size + 4].copy_from_slice(&[0, 8, 0x4e, 0x20]);
        wide.truncate(wide.len() - 18);
        wide.extend([0; 2500 / 4].into_iter().chain([0x0f, 0xff, 0xd9]));
        let svg = b"<svg xmlns='http://www.w3.org/2000/svg' width='9' height='9'><rect width='9' height='9' fill='#102030'/></svg>";
        // each as blue, green, red and alpha, the colours times the alpha
        let files = [
            ("rgb.png", png_of(Rgb, Eight, 2, 2, &[10, 20, 30].repeat(4)), [30, 20, 10, 255]),
            ("rgba.png", png_of(Rgba, Eight, 2, 2, &[200, 100, 50, 128].repeat(4)), [25, 50, 100, 128]),
            ("grey.png", png_of(Grayscale, Eight, 2, 2, &[77; 4]), [77, 77, 77, 255]),
            ("grey-alpha.png", png_of(GrayscaleAlpha, Eight, 2, 2, &[200, 128].repeat(4)), [100, 100, 100, 128]),
            ("deep.png", png_of(Rgb, Sixteen, 1, 1, &[10, 0, 20, 0, 30, 0]), [30, 20, 10, 255]),
            ("palette.png", png_of(Indexed, Eight, 1, 1, &[0]), [30, 20, 10, 255]),
            ("see-through.png", png_of(Indexed, Eight, 1, 1, &[1]), [0, 0, 0, 0]),
            // (the name says nothing: what is in it does)
            ("jpeg.png", bytes(JPEG), [90, 40, 201, 255]),
            ("grey.jpg", bytes(GREY_JPEG), [130, 130, 130, 255]),
            ("webp.webp", webp, [25, 50, 100, 128]),
            ("solid.webp", solid, [50, 100, 200, 255]),
            // (wider than the decoder reads unless it is told to)
            ("wide.jpg", wide, [130, 130, 130, 255]),
            ("by-resvg.svg", svg.to_vec(), [48, 32, 16, 255]),
        ];
        for (name, data, colour) in files {
            let path = dir.file(name, &data);
            let source = read_file(path.to_str().unwrap(), &|| false).unwrap_or_else(|e| panic!("{name}: {e}"));
            let file = make(&source, (5, 4), &|| false).unwrap().unwrap().file;
            assert_eq!(points(&file), [colour; 20], "{name}");
        }
    }

    /// No two points alike: each must come out in its own place.
    #[test]
    fn grey_points_are_coloured_where_they_lie() {
        use png::{BitDepth::*, ColorType::*};
        let dir = Dir::new("grey");
        let read = |name: &str, data: Vec<u8>| match read_file(dir.file(name, &data).to_str().unwrap(), &|| false).unwrap() {
            Source::Points(picture, ..) => picture,
            _ => panic!("{name}"),
        };
        let grey: Vec<u8> = (0..12).map(|i| i * 20).collect();
        let picture = read("grey.png", png_of(Grayscale, Eight, 4, 3, &grey));
        assert_eq!((picture.alpha, picture.data), (false, grey.iter().flat_map(|v| [*v; 3]).collect()));
        let picture = read("grey-alpha.png", png_of(GrayscaleAlpha, Eight, 3, 2, &grey));
        // (a colour is kept times its alpha)
        let coloured = grey.as_chunks::<2>().0.iter().flat_map(|&[v, a]| {
            let v = ((v as u32 * a as u32 + 127) / 255) as u8;
            [v, v, v, a]
        });
        assert_eq!((picture.alpha, picture.data), (true, coloured.collect()));
        let picture = read("bits.png", png_of(Grayscale, One, 9, 1, &[0b1010_0110, 0b1000_0000]));
        assert_eq!(picture.data, [1, 0, 1, 0, 0, 1, 1, 0, 1].iter().flat_map(|v| [v * 255; 3]).collect::<Vec<u8>>());
    }

    /// How many points are too many goes by the memory that its kind takes. (No room is made before the size is looked at.)
    #[test]
    fn a_picture_that_takes_more_than_a_gigabyte_is_not_unpacked() {
        let dir = Dir::new("too-large");
        // a JPEG of 12000 x 12000 points that comes row by row, and one that gets sharper as it comes in: the mark says which
        let jpeg = |mark: u8| {
            let mut jpeg = bytes(GREY_JPEG);
            let at = jpeg.windows(2).position(|b| b == [0xff, 0xc0]).unwrap();
            jpeg[at + 1] = mark;
            jpeg[at + 5..at + 9].copy_from_slice(&[0x2e, 0xe0, 0x2e, 0xe0]);
            jpeg
        };
        // a WebP without losses, 16383 x 16383: 14 bits each for the width and the height, less one
        let mut webp = b"RIFF\x18\0\0\0WEBPVP8L\x0c\0\0\0\x2f".to_vec();
        webp.extend((16382u32 | 16382 << 14).to_le_bytes());
        webp.extend([0; 7]);
        for (name, data, too_many) in [("rows.jpg", jpeg(0xc0), false), ("sharper.jpg", jpeg(0xc2), true), ("large.webp", webp, true)] {
            let path = dir.file(name, &data);
            let why = read_file(path.to_str().unwrap(), &|| false).err().unwrap_or_else(|| panic!("{name} is read"));
            assert_eq!(why.ends_with("points are too many"), too_many, "{name}: {why}");
            assert!(small(&path, (18, 12), 0.0).is_none(), "{name}: no small picture either");
        }
    }

    /// 86 x 36 points, no two alike (red counts the columns, green the rows), as a picture file, and what lies beside it.
    fn painted(dir: &Dir, name: &str, text: &str) -> PathBuf {
        let data: Vec<u8> = (0..86 * 36).flat_map(|i| [(i % 86) as u8 * 2, (i / 86) as u8 * 7, 9]).collect();
        dir.file(&format!("{name}.txt"), text.as_bytes());
        dir.file(&format!("{name}.png"), &png_of(png::ColorType::Rgb, png::BitDepth::Eight, 86, 36, &data))
    }

    #[test]
    fn a_picture_of_points_is_shown_around_its_middle() {
        let dir = Dir::new("points");
        let path = painted(&dir, "points", "enlarge = whole\nmiddle = 45\nmiddle_down = 14\n");
        let source = read_file(path.to_str().unwrap(), &|| false).unwrap();
        // three times as large on a wide screen (64 of its columns, from 14 on), six times on an upright one (18, from 37 on)
        for ((w, h), k, left, top) in [((192, 108), 3, 14, 0), ((108, 192), 6, 37, 0)] {
            let shown = points(&make(&source, (w, h), &|| false).unwrap().unwrap().file);
            for (i, p) in shown.iter().enumerate() {
                let (x, y) = (i as u32 % w / k + left, i as u32 / w / k + top);
                assert_eq!(*p, [9, y as u8 * 7, x as u8 * 2, 255], "{w}x{h}: point {i}");
            }
        }
    }

    #[test]
    fn a_small_picture_is_cut_around_the_middle_too() {
        let dir = Dir::new("small");
        let (w, h) = (18, 12);
        // a third of its size: 54 of its columns, the 60th or the 43rd in the middle
        for (name, text, left) in
            [("told", "middle = 60\n", 33), ("points", "middle = 60\nenlarge = whole", 33), ("photo", "title = A walk", 16)]
        {
            let shown = small(&painted(&dir, name, text), (w, h), 0.0).unwrap();
            let of = |x: u32| shown.pixel(x, h / 2).unwrap().red() as i32 / 2;
            assert!((of(0) - (left + 1)).abs() <= 1 && (of(w - 1) - (left + 52)).abs() <= 1, "{name}: columns {} to {}", of(0), of(w - 1));
        }
        // and so it lies among the notch's
        let (path, mut thumbs) = (painted(&dir, "thumb", "middle = 60"), fylgja::Thumbs::default());
        thumbs.ask(std::slice::from_ref(&path), (w, h));
        let since = Instant::now();
        let shown = loop {
            if let Some(made) = thumbs.ready.lock().unwrap().remove(&path) {
                break made;
            }
            assert!(since.elapsed() < Duration::from_secs(60), "no small picture");
            std::thread::sleep(Duration::from_millis(5));
        };
        assert!(shown.pixel(0, h / 2).unwrap().red().abs_diff(34 * 2) <= 2, "{shown:?}");
        // its corners are round, and it is as solid as a photo's
        let shown = small(&painted(&dir, "round", "middle = 60"), (w, h), 6.0).unwrap();
        assert_eq!((shown.pixel(0, 0).unwrap().alpha(), shown.pixel(w / 2, h / 2).unwrap().alpha()), (0, 255));
        // what is told of a file that is no picture does not make it one; what resvg draws is drawn by it
        assert!(small(&dir.file("round.gif", b"no picture"), (w, h), 0.0).is_none());
        let svg = b"<svg xmlns='http://www.w3.org/2000/svg' width='9' height='9'><rect width='9' height='9' fill='#102030'/></svg>";
        assert!(small(&dir.file("round.svg", svg), (w, h), 0.0).is_some());
    }

    #[test]
    fn a_picture_that_resvg_draws_lies_where_the_others_do() {
        let dir = Dir::new("as-resvg");
        for (pw, ph, w, h) in [(60, 40, 120, 80), (60, 40, 200, 90), (40, 60, 130, 90), (61, 41, 100, 77)] {
            // (hard edges, and colours that change slowly)
            let point = |i: u32| if i % pw % 9 < 4 { [20; 3] } else { [(i % pw * 3) as u8, (i / pw * 5) as u8, 200] };
            let data: Vec<u8> = (0..pw * ph).flat_map(point).collect();
            let path = dir.file("p.png", &png_of(png::ColorType::Rgb, png::BitDepth::Eight, pw, ph, &data));
            let path = path.to_str().unwrap();
            let made = |source: Source| points(&make(&source, (w, h), &|| false).unwrap().unwrap().file);
            let (own, drawn) = (made(read_file(path, &|| false).unwrap()), made(Source::Drawn(path.into())));
            let apart = own.as_flattened().iter().zip(drawn.as_flattened()).map(|(a, b)| a.abs_diff(*b)).max();
            assert!(apart <= Some(2), "{pw}x{ph} on {w}x{h}: up to {apart:?} steps away");
        }
    }

    #[test]
    fn many_groups_one_inside_the_other_are_drawn() {
        // (a mistake here ends the whole test program: a thread's own stack is a quarter of the main thread's)
        let deep = if cfg!(debug_assertions) { 250 } else { 1000 };
        let svg = "<svg xmlns='http://www.w3.org/2000/svg' width='9' height='9'>".to_string()
            + &"<svg>".repeat(deep)
            + "<rect width='9' height='9' fill='#102030'/>"
            + &"</svg>".repeat(deep + 1);
        let dir = Dir::new("deep");
        let path = dir.file("deep.svg", svg.as_bytes());
        let path = path.to_str().unwrap();
        let mut d = Desk::new();
        d.real();
        let mut s = d.surface(4, 3);
        d.show(path, [(&mut s, (4, 3))]);
        assert_eq!(d.hear(), None);
        d.show(path, [(&mut s, (4, 3))]);
        assert_eq!(shown(&s), Some((path, (4, 3))));
        d.nothing_goes_on();
    }

    #[test]
    fn a_webp_that_is_no_longer_wanted_is_not_decoded() {
        let dir = Dir::new("webp-given-up");
        let mut webp = vec![];
        image_webp::WebPEncoder::new(&mut webp).encode(&[9; 12], 2, 2, image_webp::ColorType::Rgb8).unwrap();
        let path = dir.file("small.webp", &webp);
        // (it is asked for its turn, at each reading of the file, of which there are two, and then before the decoding)
        let asked = std::cell::Cell::new(0);
        let read = read_file(path.to_str().unwrap(), &|| asked.replace(asked.get() + 1) == 3);
        assert!(read.is_err_and(|e| e.contains("no longer wanted")) && asked.get() == 4, "asked {} times", asked.get());
    }

    #[test]
    fn a_file_that_is_no_longer_wanted_is_not_read_to_its_end() {
        let dir = Dir::new("given-up");
        // (real noise: anything with an order in it is only a few bytes long as a PNG)
        let mut seed = 1u32;
        let mut noise = vec![0; 512 * 512 * 3];
        for v in &mut noise {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            *v = seed as u8;
        }
        let path = dir.file("large.png", &png_of(png::ColorType::Rgb, png::BitDepth::Eight, 512, 512, &noise));
        let asked = std::cell::Cell::new(0);
        let read = read_file(path.to_str().unwrap(), &|| asked.replace(asked.get() + 1) == 2);
        assert!(read.is_err_and(|e| e.contains("no longer wanted")) && asked.get() == 3, "asked {} times", asked.get());
    }

    #[test]
    fn what_is_not_a_picture_is_refused() {
        let dir = Dir::new("refused");
        let noise: Vec<u8> = (0..64 * 64 * 3u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8).collect();
        let whole = png_of(png::ColorType::Rgb, png::BitDepth::Eight, 64, 64, &noise);
        // the size a PNG says it has is in its bytes 16 to 23, the checksum of that part in 29 to 32
        let mut huge = png_of(png::ColorType::Rgb, png::BitDepth::Eight, 1, 1, &[1, 2, 3]);
        huge[16..24].copy_from_slice(&[0, 0, 0xea, 0x60, 0, 0, 0xea, 0x60]);
        huge[29..33].copy_from_slice(&[0x0f, 0xb0, 0xe2, 0x15]);
        let long = dir.file("long.svg", b"<svg");
        File::options().write(true).open(&long).unwrap().set_len(MOST_BYTES + 1).unwrap();
        let pipe = dir.0.join("pipe.png");
        rustix::fs::mknodat(rustix::fs::CWD, &pipe, rustix::fs::FileType::Fifo, rustix::fs::Mode::RUSR | rustix::fs::Mode::WUSR, 0)
            .unwrap();
        let jpeg = bytes(GREY_JPEG);
        let refused: [(&Path, &str); 10] = [
            (&dir.0.join("nothing.png"), "No such file"),
            (&dir.0, "not a file"),
            (&pipe, "not a file"),
            (&dir.file("empty.png", b""), "not a picture"),
            (&dir.file("text.png", b"not a picture"), "not a picture"),
            (&dir.file("half.png", &whole[..whole.len() / 2]), ""),
            (&dir.file("half.jpg", &jpeg[..jpeg.len() - 10]), ""),
            (&dir.file("half.webp", b"RIFF\x40\0\0\0WEBPVP8L"), ""),
            (&dir.file("huge.png", &huge), "60000 x 60000 points are too many"),
            (&long, "bytes are too many"),
        ];
        let mut d = Desk::new();
        d.real();
        let mut s = d.surface(4, 3);
        for (path, why) in refused {
            let path = path.to_str().unwrap();
            d.show(path, [(&mut s, (4, 3))]);
            let said = d.hear().unwrap_or_else(|| panic!("{path} is shown"));
            assert!(said.starts_with(path) && said.contains(why), "{said}");
        }
        assert!(shown(&s).is_none());
        d.nothing_goes_on();
    }
}

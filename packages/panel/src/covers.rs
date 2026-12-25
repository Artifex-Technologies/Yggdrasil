//! The cover of what plays, for Fylgja and quick settings. A player says where it is, and any program can be a player, so what it
//! says is not trusted: a file is read only when it is a plain one, the web is asked only over https, both up to a size, and a
//! picture is unpacked only after a look at how large it says it is. That happens on a thread of its own and only while the notch
//! or quick settings is open; what stays is the small picture.

use std::fs::{self, File, OpenOptions};
use std::io::{Cursor, Read};
use std::os::unix::fs::OpenOptionsExt;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use calloop::channel::Sender;
use resvg::tiny_skia::{Pixmap, Transform};
use resvg::usvg::{self, ImageKind};

use crate::drawn::Counted;
use crate::fylgja::{average_down, round_corners};
use crate::notify::file_path;

/// How wide and high a cover is shown, and how round its corners are, in the card's units.
const SIDE: f32 = 58.0;
const CORNER: f32 = 8.0;

/// A file on this computer may have so many bytes, one from the web so many (somebody may pay for them).
const FILE: u64 = 32 << 20;
const WEB: u64 = 5 << 20;
/// So many pixels, at some ten bytes each while it is unpacked.
const PIXELS: u64 = 4096 * 4096;
/// So many covers from the web are kept.
const KEPT: usize = 16;

/// So many are read at a time: one that hangs does not hold up the next, and a crowd of them does not fill the memory.
const READERS: usize = 2;
/// So long the last song's cover stays while the next one is read. Without that its place is empty for a moment at each change.
const STAYS: Duration = Duration::from_secs(1);

/// Where a cover is, and how many pixels wide it is shown.
type Want = (String, u32);
type Reads = dyn Fn(&str, u32) -> Option<Pixmap> + Send + Sync;

/// A cover that was read, or could not be.
pub struct Cover {
    of: Want,
    picture: Option<Pixmap>,
}

/// Which cover the card needs and which ones are being read. The picture itself is in the model (`FyData::art`).
pub struct Covers {
    read: Arc<Reads>,
    done: Sender<Cover>,
    want: Option<Want>,
    /// `want` is not there yet, since then
    missing: Option<Instant>,
    reading: Vec<Want>,
}

impl Covers {
    pub fn new(done: Sender<Cover>) -> Covers {
        let folder = yggdrasil_conf::dirs::cache().join("fylgja");
        Covers { read: Arc::new(move |address, px| read(address, px, &folder)), done, want: None, missing: None, reading: vec![] }
    }

    /// The card is drawn, `scale` times as large as its units, with a song that has its cover there (None: it has none). What is
    /// neither there nor on its way is read.
    pub fn wants(&mut self, art: &mut Counted<Option<Pixmap>>, address: Option<&str>, scale: f32) {
        let want = address.map(|a| (a.to_string(), (SIDE * scale).round().max(1.0) as u32));
        if want != self.want {
            if !art.as_ref().is_some_and(|a| want.as_ref().is_some_and(|w| w.1 == a.width())) {
                **art = None;
            }
            self.missing = want.as_ref().map(|_| Instant::now());
            self.want = want;
        }
        let Some(want) = self.want.clone().filter(|w| self.missing.is_some() && !self.reading.contains(w)) else { return };
        if self.reading.len() < READERS {
            self.reading.push(want.clone());
            let (read, done) = (self.read.clone(), self.done.clone());
            std::thread::spawn(move || {
                // (what makes a decoder panic is a picture that cannot be shown)
                let picture = catch_unwind(AssertUnwindSafe(|| read(&want.0, want.1))).ok().flatten();
                let _ = done.send(Cover { of: want, picture });
            });
        }
    }

    /// One was read. Whether the card is to be drawn again.
    pub fn came(&mut self, art: &mut Counted<Option<Pixmap>>, cover: Cover) -> bool {
        self.reading.retain(|r| *r != cover.of);
        if self.missing.is_none() {
            return false;
        }
        // (another one than is wanted by now: at least there is room to read that)
        if self.want.as_ref() == Some(&cover.of) {
            (**art, self.missing) = (cover.picture, None);
        }
        true
    }

    /// Every second: the last song's cover goes when the next one takes long. Whether it went.
    pub fn late(&mut self, art: &mut Counted<Option<Pixmap>>, now: Instant) -> bool {
        self.missing.is_some_and(|since| now.saturating_duration_since(since) >= STAYS) && art.is_some() && art.take().is_some()
    }

    /// The notch or quick settings opens. The cover of the song before is not seen there, and one that could not be read is tried
    /// again.
    pub fn opens(&mut self, art: &mut Counted<Option<Pixmap>>, address: Option<&str>) {
        if art.is_none() || self.missing.is_some() || self.want.as_ref().map(|w| w.0.as_str()) != address {
            (**art, self.want, self.missing) = (None, None, None);
        }
    }
}

/// The cover at this address, as it is shown. Those from the web are kept in `folder`.
fn read(address: &str, px: u32, folder: &Path) -> Option<Pixmap> {
    let cover = if address.starts_with("https://") {
        from_web(&folder.join(name_of(address)), px, || fetched(curl(address)))
    } else if address.starts_with("file://") {
        // (looked at before it is opened: some devices do something already when they are opened)
        file_path(address).map(PathBuf::from).filter(|p| p.is_file()).and_then(|p| draw(plain_file(&p)?.into(), px))
    } else {
        None
    };
    clean(folder);
    cover
}

/// All of a plain file, if it is not too large. Opened without waiting: a pipe has no end, and nobody may ever write to it.
fn plain_file(path: &Path) -> Option<Vec<u8>> {
    let file = OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY).open(path).ok()?;
    let is = file.metadata().ok()?;
    if !is.is_file() || is.len() > FILE {
        return None;
    }
    at_most(file, FILE)
}

/// All there is, if it is not more than this.
fn at_most(from: impl Read, most: u64) -> Option<Vec<u8>> {
    let mut data = vec![];
    from.take(most + 1).read_to_end(&mut data).ok()?;
    (data.len() as u64 <= most).then_some(data)
}

/// The file a cover from the web is kept in.
fn name_of(address: &str) -> String {
    let hash = address.bytes().fold(0xcbf29ce484222325u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x100000001b3)); // FNV-1a
    format!("cover-{hash:016x}")
}

/// A cover from the web: fetched once, and kept there when it can be shown.
fn from_web(kept: &Path, px: u32, fetch: impl FnOnce() -> Option<Vec<u8>>) -> Option<Pixmap> {
    if let Some(cover) = plain_file(kept).and_then(|d| draw(d.into(), px)) {
        // (used now, so that others go first)
        let _ = File::options().write(true).open(kept).and_then(|f| f.set_modified(SystemTime::now()));
        return Some(cover);
    }
    let data = Arc::new(fetch()?);
    let cover = draw(data.clone(), px)?;
    let part = kept.with_extension("part");
    let _ = fs::create_dir_all(kept.parent()?).and_then(|()| fs::write(&part, &*data)).and_then(|()| fs::rename(&part, kept));
    Some(cover)
}

/// Asks for it over https and over nothing else, wherever it was moved to.
fn curl(address: &str) -> Command {
    let mut curl = Command::new("curl");
    curl.args(["--silent", "--fail", "--globoff", "--proto", "=https", "--location", "--max-redirs", "3"]);
    curl.args(["--max-time", "6", "--max-filesize", &WEB.to_string(), "--url", address]);
    curl
}

fn fetched(mut curl: Command) -> Option<Vec<u8>> {
    let mut curl = curl.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
    // (it does not always know how much will come; when nobody reads on, it ends)
    let data = curl.stdout.take().and_then(|out| at_most(out, WEB));
    let fine = curl.wait().is_ok_and(|s| s.success());
    data.filter(|_| fine)
}

/// What kind of picture this is, by its first bytes: one of those that are shown, and not too large. A small file can hold one that
/// fills the memory, so what it says of its size is read before anything is unpacked.
fn picture(data: Arc<Vec<u8>>) -> Option<ImageKind> {
    type Kind = fn(Arc<Vec<u8>>) -> ImageKind;
    let d = data.as_slice();
    let pixels = |w: u32, h: u32| u64::from(w) * u64::from(h);
    let (kind, large): (Kind, u64) = if d.starts_with(&[0xFF, 0xD8, 0xFF]) {
        let mut jpeg = zune_jpeg::JpegDecoder::new(Cursor::new(d));
        jpeg.decode_headers().ok()?;
        let (w, h) = jpeg.dimensions()?;
        (ImageKind::JPEG, pixels(w as u32, h as u32))
    } else if d.starts_with(b"\x89PNG") && d.get(12..16) == Some(b"IHDR") {
        let side = |at: usize| Some(u32::from_be_bytes(d.get(at..at + 4)?.try_into().ok()?));
        (ImageKind::PNG, pixels(side(16)?, side(20)?))
    } else if d.starts_with(b"RIFF") && d.get(8..12) == Some(b"WEBP") {
        let (w, h) = image_webp::WebPDecoder::new(Cursor::new(d)).ok()?.dimensions();
        // a part of it is unpacked at the size it says itself, and only then compared with the whole
        let side = |part: &[u8], at: usize| u32::from(u16::from_le_bytes([part[at], part[at + 1]]) & 0x3FFF);
        let parts = d.windows(18).filter(|p| p.starts_with(b"VP8 ") && p[11..14] == [0x9D, 0x01, 0x2A]);
        (ImageKind::WEBP, parts.map(|p| pixels(side(p, 14), side(p, 16))).fold(pixels(w, h), u64::max))
    } else if d.starts_with(b"GIF8") {
        // (its decoder looks at the size first by itself, and takes 50 MB at most)
        (ImageKind::GIF, 0)
    } else {
        return None;
    };
    (large <= PIXELS).then(|| kind(data))
}

/// The picture as it is shown: `px` wide and high, the middle of one that is not square, with round corners.
fn draw(data: Arc<Vec<u8>>, px: u32) -> Option<Pixmap> {
    let picture = picture(data)?;
    // drawn several times larger and then averaged down, as every small picture here (fylgja::load_image says why)
    const TIMES: u32 = 6;
    let side = px * TIMES;
    let svg = format!(
        "<svg xmlns='http://www.w3.org/2000/svg' xmlns:xlink='http://www.w3.org/1999/xlink' width='{side}' height='{side}'><image width='{side}' height='{side}' preserveAspectRatio='xMidYMid slice' xlink:href='cover'/></svg>"
    );
    let mut options = usvg::Options::default();
    options.image_href_resolver.resolve_string = Box::new(move |_, _| Some(picture.clone()));
    let tree = usvg::Tree::from_data(svg.as_bytes(), &options).ok()?;
    let mut large = Pixmap::new(side, side)?;
    resvg::render(&tree, Transform::identity(), &mut large.as_mut());
    // (a broken one leaves it empty)
    if large.data().iter().all(|b| *b == 0) {
        return None;
    }
    let mut small = Pixmap::new(px, px)?;
    average_down(&large, &mut small, TIMES);
    round_corners(&mut small, CORNER * px as f32 / SIDE);
    Some(small)
}

/// The covers used last are kept, the oldest go first.
fn clean(folder: &Path) {
    let Ok(files) = fs::read_dir(folder) else { return };
    let covers = files.flatten().filter(|f| f.file_name().to_string_lossy().starts_with("cover-"));
    let mut covers: Vec<_> = covers.filter_map(|f| Some((f.metadata().ok()?.modified().ok()?, f.path()))).collect();
    covers.sort();
    covers.truncate(covers.len().saturating_sub(KEPT));
    for (_, old) in covers {
        let _ = fs::remove_file(old);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use calloop::channel::{channel, Channel};
    use std::net::TcpListener;
    use std::process::Child;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::mpsc;

    /// A folder of a test's own.
    struct Folder(PathBuf);

    impl Folder {
        fn new() -> Folder {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let n = NEXT.fetch_add(1, Ordering::Relaxed);
            let folder = std::env::temp_dir().join(format!("ygg-panel-covers-{}-{n}", std::process::id()));
            fs::create_dir_all(&folder).unwrap();
            Folder(folder)
        }

        fn file(&self, name: &str, data: &[u8]) -> PathBuf {
            let path = self.0.join(name);
            fs::write(&path, data).unwrap();
            path
        }

        /// `read` with this for the folder of the web's covers.
        fn read(&self, address: &str, px: u32) -> Option<Pixmap> {
            read(address, px, &self.0)
        }

        fn names(&self) -> Vec<String> {
            let mut names: Vec<_> = fs::read_dir(&self.0).unwrap().map(|f| f.unwrap().file_name().into_string().unwrap()).collect();
            names.sort();
            names
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn address(path: &Path) -> String {
        format!("file://{}", path.display())
    }

    /// What `read` gives, or a failed test when it does not come back.
    fn comes_back<T: Send + 'static>(what: &str, read: impl FnOnce() -> T + Send + 'static) -> T {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || tx.send(read()));
        rx.recv_timeout(Duration::from_secs(120)).unwrap_or_else(|_| panic!("{what}: still being read"))
    }

    /// A picture that is not square, with something in it.
    fn png(w: u32, h: u32) -> Vec<u8> {
        let mut pix = Pixmap::new(w, h).unwrap();
        for (i, p) in pix.pixels_mut().iter_mut().enumerate() {
            let (x, y) = (i as u32 % w, i as u32 / w);
            *p = resvg::tiny_skia::PremultipliedColorU8::from_rgba((x * 5) as u8, (y * 7) as u8, (x * y) as u8, 255).unwrap();
        }
        pix.encode_png().unwrap()
    }

    /// A grey JPEG: its tables hold nothing but "as before", so every square of it is one bit twice.
    fn jpeg(w: u16, h: u16) -> Vec<u8> {
        let mut d = vec![0xFF, 0xD8, 0xFF, 0xDB, 0, 67, 0];
        d.extend([1; 64]);
        d.extend([0xFF, 0xC0, 0, 11, 8, (h >> 8) as u8, h as u8, (w >> 8) as u8, w as u8, 1, 1, 0x11, 0]);
        for table in [0x00, 0x10] {
            d.extend([0xFF, 0xC4, 0, 20, table, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        }
        d.extend([0xFF, 0xDA, 0, 8, 1, 1, 0, 0, 63, 0]);
        d.extend(vec![0; (usize::from(w).div_ceil(8) * usize::from(h).div_ceil(8)).div_ceil(4)]);
        d.extend([0xFF, 0xD9]);
        d
    }

    /// Two by two red pixels.
    const WEBP: [u8; 68] = [
        0x52, 0x49, 0x46, 0x46, 0x3c, 0x00, 0x00, 0x00, 0x57, 0x45, 0x42, 0x50, 0x56, 0x50, 0x38, 0x20, 0x30, 0x00, 0x00, 0x00, 0xd0, 0x01,
        0x00, 0x9d, 0x01, 0x2a, 0x02, 0x00, 0x02, 0x00, 0x02, 0x00, 0x34, 0x25, 0xa0, 0x02, 0x74, 0xba, 0x01, 0xf8, 0x00, 0x03, 0xb0, 0x00,
        0xfe, 0xf0, 0xc4, 0x0b, 0xff, 0x20, 0xb9, 0x61, 0x75, 0xc8, 0xd7, 0xff, 0x20, 0x3f, 0xe4, 0x07, 0xfc, 0x80, 0xff, 0xf8, 0xf2, 0x00,
        0x00, 0x00,
    ];
    /// One red pixel.
    const GIF: &[u8] =
        b"GIF89a\x01\x00\x01\x00\x80\x00\x00\xff\x00\x00\x00\x00\x00\x2c\x00\x00\x00\x00\x01\x00\x01\x00\x00\x02\x02\x44\x01\x00\x3b";

    /// The colour in the middle.
    fn middle(pix: &Pixmap) -> (u8, u8, u8, u8) {
        let p = pix.pixel(pix.width() / 2, pix.height() / 2).unwrap();
        (p.red(), p.green(), p.blue(), p.alpha())
    }

    #[test]
    fn a_cover_looks_as_it_did_and_is_told_by_what_it_is() {
        let folder = Folder::new();
        let before = |file: &Path, px, corner| crate::fylgja::load_image(&file.display().to_string(), px, px, corner);
        let file = folder.file("cover.png", &png(100, 60));
        for (px, corner) in [(58, 8.0), (116, 16.0)] {
            assert!(folder.read(&address(&file), px).unwrap() == before(&file, px, corner).unwrap(), "{px} pixels wide");
        }
        // no ending, and what an address writes otherwise
        let odd = folder.file("Bj\u{f6}rk 100%", &png(100, 60));
        let written = address(&odd).replace('%', "%25").replace(' ', "%20").replace('\u{f6}', "%C3%B6");
        assert_eq!(folder.read(&written, 58), folder.read(&address(&file), 58));
        for (kind, data, colour) in [
            ("JPEG", jpeg(20, 9), (128, 128, 128, 255)),
            ("WebP", WEBP.to_vec(), (255, 0, 2, 255)),
            ("GIF", GIF.to_vec(), (255, 0, 0, 255)),
        ] {
            let odd = folder.file("odd.png", &data);
            let cover = folder.read(&address(&odd), 58);
            assert_eq!(cover.as_ref().map(middle), Some(colour), "{kind}");
            assert_eq!(cover, before(&odd, 58, 8.0), "{kind}");
        }
        assert_eq!(folder.names(), ["Bj\u{f6}rk 100%", "cover.png", "odd.png"], "nothing is kept of a file");
    }

    #[test]
    fn what_is_not_a_plain_file_of_a_fair_size_is_not_read() {
        let folder = Folder::new();
        let pipe = folder.0.join("pipe");
        let name = std::ffi::CString::new(pipe.to_str().unwrap()).unwrap();
        // SAFETY: mkfifo reads the path, which a zero byte ends
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        for odd in [&pipe, &folder.0, Path::new("/dev/zero"), &folder.0.join("nobody")] {
            let (address, own) = (address(odd), folder.0.clone());
            assert!(comes_back(&address.clone(), move || read(&address, 58, &own)).is_none(), "{odd:?}");
        }
        // one put there between the look and the opening
        assert!(comes_back("a pipe", move || plain_file(&pipe)).is_none());
        // a picture with nothing behind it, and with one byte too many
        let large = folder.file("large", &png(60, 60));
        let long = |bytes| File::options().write(true).open(&large).unwrap().set_len(bytes).unwrap();
        long(FILE);
        assert!(folder.read(&address(&large), 58).is_some());
        long(FILE + 1);
        assert!(folder.read(&address(&large), 58).is_none());
        // (one that says it is empty, as the system's own do, or that grows meanwhile)
        assert!(at_most(std::io::repeat(1), FILE).is_none());
    }

    #[test]
    fn a_broken_one_is_none() {
        let folder = Folder::new();
        let whole = png(60, 60);
        let svg = b"<svg xmlns='http://www.w3.org/2000/svg' width='9' height='9'><rect width='9' height='9' fill='red'/></svg>";
        for (what, data) in [("half", &whole[..whole.len() / 2]), ("text", b"not a picture"), ("empty", b""), ("a drawing", svg)] {
            assert!(folder.read(&address(&folder.file("cover.png", data)), 58).is_none(), "{what}");
        }
        for elsewhere in ["", "cover.png", "ftp://127.0.0.1/cover.png", "data:image/png;base64,AAAA", "file:cover.png"] {
            assert!(folder.read(elsewhere, 58).is_none(), "{elsewhere}");
        }
    }

    /// Told from the first bytes alone, before anything is unpacked.
    #[test]
    fn a_picture_that_would_fill_the_memory_is_not_unpacked() {
        let fair = |data: Vec<u8>| picture(data.into()).is_some();
        let png = |w: u32, h: u32| [b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".as_slice(), &w.to_be_bytes(), &h.to_be_bytes()].concat();
        assert_eq!((fair(png(4096, 4096)), fair(png(4097, 4096)), fair(png(u32::MAX, u32::MAX))), (true, false, false));
        assert_eq!((fair(jpeg(4096, 4096)), fair(jpeg(4097, 4096)), fair(jpeg(16384, 16384))), (true, false, false));
        let sized = |mut webp: Vec<u8>, at: usize, w: u16, h: u16| {
            webp.splice(at..at + 4, [w.to_le_bytes(), h.to_le_bytes()].concat());
            webp
        };
        let plain = |w, h| sized(WEBP.to_vec(), 26, w, h);
        assert_eq!((fair(plain(4096, 4096)), fair(plain(4097, 4096)), fair(plain(16383, 16383))), (true, false, false));
        // a whole of two by two pixels that holds the same part
        let holds = |part: Vec<u8>| {
            let whole = [b"RIFF\x4e\0\0\0WEBPVP8X\x0a\0\0\0\0\0\0\0\x01\0\0\x01\0\0".as_slice(), &part[12..]].concat();
            (whole.clone(), fair(whole))
        };
        let (small, fine) = holds(WEBP.to_vec());
        assert!(fine && draw(small.into(), 58).is_some());
        assert!(!holds(plain(16383, 16383)).1, "the part says it is larger than the whole");
    }

    /// Programs of a test's own that answer over https, and one that answers over http and is not to be asked.
    struct Web {
        server: Child,
        folder: Folder,
        port: String,
        plain: TcpListener,
    }

    impl Web {
        fn new(pages: &[(&str, Vec<u8>)]) -> Web {
            let (folder, plain) = (Folder::new(), TcpListener::bind("127.0.0.1:0").unwrap());
            plain.set_nonblocking(true).unwrap();
            for (name, answer) in pages {
                folder.file(name, answer);
            }
            let openssl = |args: &str| {
                let mut openssl = Command::new("openssl");
                openssl.args(args.split(' ')).current_dir(&folder.0).stdin(Stdio::null()).stderr(Stdio::null());
                openssl
            };
            let cert = "req -x509 -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes -keyout key.pem -out cert.pem -days 2 \
                        -subj /CN=stand-in -addext subjectAltName=IP:127.0.0.1";
            assert!(openssl(cert).status().unwrap().success());
            let mut server =
                openssl("s_server -accept 127.0.0.1:0 -cert cert.pem -key key.pem -HTTP").stdout(Stdio::piped()).spawn().unwrap();
            let mut says = std::io::BufRead::lines(std::io::BufReader::new(server.stdout.take().unwrap()));
            let port = says.find_map(|l| Some(l.unwrap().strip_prefix("ACCEPT 127.0.0.1:")?.to_string())).expect("the server's port");
            std::thread::spawn(move || says.for_each(drop));
            Web { server, folder, port, plain }
        }

        fn curl(&self, address: &str) -> Command {
            let mut curl = curl(address);
            curl.env("CURL_CA_BUNDLE", self.folder.0.join("cert.pem"));
            curl
        }

        fn page(&self, name: &str) -> Option<Vec<u8>> {
            fetched(self.curl(&format!("https://127.0.0.1:{}/{name}", self.port)))
        }
    }

    impl Drop for Web {
        fn drop(&mut self) {
            let _ = self.server.kill();
            let _ = self.server.wait();
        }
    }

    fn answer(head: &str, body: &[u8]) -> Vec<u8> {
        [format!("HTTP/1.0 {head}\r\n\r\n").as_bytes(), body].concat()
    }

    #[test]
    fn the_web_is_asked_over_https_alone_and_for_so_much() {
        let cover = png(60, 60);
        let most = vec![7; WEB as usize];
        let more = vec![7; WEB as usize + 1];
        let web = Web::new(&[
            ("cover", answer("200 OK", &cover)),
            ("{a,b}", answer("200 OK", &cover)),
            ("gone", answer("404 Not Found", &cover)),
            ("most", answer("200 OK", &most)),
            ("more", answer("200 OK", &more)),
            ("more-as-said", answer(&format!("200 OK\r\nContent-Length: {}", more.len()), &more)),
        ]);
        let (tls, plain) = (format!("https://127.0.0.1:{}", web.port), format!("http://{}", web.plain.local_addr().unwrap()));
        let moved = |name: &str, to: String| web.folder.file(name, &answer(&format!("302 Found\r\nLocation: {to}"), b""));
        moved("away", format!("{plain}/cover"));
        for (name, to) in [("moved", "cover"), ("twice", "moved"), ("thrice", "twice"), ("too-often", "thrice")] {
            moved(name, format!("{tls}/{to}"));
        }
        assert!(web.page("cover").is_some_and(|d| d == cover));
        assert!(web.page("thrice").is_some_and(|d| d == cover), "https to https");
        assert!(web.page("{a,b}").is_some_and(|d| d == cover), "one address is one question");
        assert_eq!(web.page("most").map(|d| d.len()), Some(most.len()));
        for page in ["away", "too-often", "gone", "more", "more-as-said"] {
            assert!(web.page(page).is_none(), "{page}");
        }
        let said = web.curl(&format!("{tls}/more-as-said")).output().unwrap();
        assert_eq!((said.status.code(), said.stdout.len()), (Some(63), 0), "nothing is fetched when it is known to be too much");
        let address = format!("{plain}/cover");
        assert!(fetched(web.curl(&address)).is_none() && web.folder.read(&address, 58).is_none());
        assert!(web.plain.accept().is_err(), "nobody came over http");
        assert!(fetched(curl(&format!("{tls}/cover"))).is_none(), "a server nobody vouches for");
    }

    #[test]
    fn a_server_that_says_nothing_is_not_waited_for_long() {
        let silent = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("https://{}/cover", silent.local_addr().unwrap());
        assert!(comes_back("the silent one", move || fetched(curl(&address))).is_none());
    }

    #[test]
    fn a_cover_from_the_web_is_fetched_once() {
        let folder = Folder::new();
        let kept = folder.0.join("made/for/it").join(name_of("https://example.com/cover"));
        let asked = AtomicU32::new(0);
        let get = |data: Option<Vec<u8>>| {
            let cover = from_web(&kept, 58, || {
                asked.fetch_add(1, Ordering::Relaxed);
                data
            });
            (cover.is_some(), asked.swap(0, Ordering::Relaxed), fs::read(&kept).ok())
        };
        let cover = png(60, 60);
        assert_eq!(get(None), (false, 1, None));
        assert_eq!(get(Some(b"not a picture".to_vec())), (false, 1, None), "only what can be shown is kept");
        assert_eq!(get(Some(cover.clone())), (true, 1, Some(cover.clone())));
        assert_eq!(get(None), (true, 0, Some(cover.clone())), "it is there");
        fs::write(&kept, &cover[..40]).unwrap();
        assert_eq!(get(Some(cover.clone())), (true, 1, Some(cover.clone())), "broken: once more");
        assert_eq!(fs::read_dir(kept.parent().unwrap()).unwrap().count(), 1, "nothing half done lies there");
        assert_ne!(name_of("https://example.com/1"), name_of("https://example.com/2"));
    }

    #[test]
    fn only_the_covers_used_last_are_kept() {
        let folder = Folder::new();
        let ago = |file: &Path, s: u64| {
            File::options().write(true).open(file).unwrap().set_modified(SystemTime::now() - Duration::from_secs(s)).unwrap()
        };
        // the last is the oldest; before, a file had an ending, and one of another program is none of ours
        let covers: Vec<_> = (0..KEPT + 4).map(|i| folder.file(&format!("cover-{i:02}{}", ["", ".jpg"][i % 2]), &png(60, 60))).collect();
        for (i, cover) in covers.iter().enumerate() {
            ago(cover, 100 * (i as u64 + 1));
        }
        let other = folder.file("other", b"");
        ago(&other, 100_000);
        // the oldest one is shown again
        assert!(from_web(covers.last().unwrap(), 58, || None).is_some());
        folder.read("", 58);
        let mut left: Vec<_> = covers[..KEPT - 1].iter().chain(covers.last()).chain([&other]).collect();
        left.sort();
        assert_eq!(folder.names(), left.iter().map(|p| p.file_name().unwrap().to_str().unwrap()).collect::<Vec<_>>());
        clean(&folder.0.join("nobody"));
    }

    /// Covers that are read as the test says: `asked` hears of each reading, which then waits for its picture.
    struct Stand {
        covers: Covers,
        art: Counted<Option<Pixmap>>,
        done: Channel<Cover>,
        asked: mpsc::Receiver<(String, u32, mpsc::Sender<Option<Pixmap>>)>,
    }

    impl Stand {
        fn new() -> Stand {
            let ((tx, done), (ask, asked)) = (channel(), mpsc::channel());
            let main = std::thread::current().id();
            let read = move |address: &str, px: u32| {
                assert_ne!(std::thread::current().id(), main, "beside the main thread");
                let (give, given) = mpsc::channel();
                ask.send((address.to_string(), px, give)).unwrap();
                given.recv().expect("a decoder that panics")
            };
            let covers = Covers { read: Arc::new(read), done: tx, want: None, missing: None, reading: vec![] };
            Stand { covers, art: None.into(), done, asked }
        }

        fn wants(&mut self, address: Option<&str>) {
            self.covers.wants(&mut self.art, address, 1.0);
        }

        /// The next reading that begins, which has to be of this one.
        fn begins(&self, address: &str) -> mpsc::Sender<Option<Pixmap>> {
            let (of, px, give) = self.asked.recv_timeout(Duration::from_secs(60)).unwrap();
            assert_eq!((of.as_str(), px), (address, 58));
            give
        }

        /// One comes back from its thread. Whether the card is drawn again.
        fn comes(&mut self) -> bool {
            let since = Instant::now();
            loop {
                match self.done.try_recv() {
                    Ok(cover) => return self.covers.came(&mut self.art, cover),
                    Err(_) => assert!(since.elapsed() < Duration::from_secs(60), "none comes back"),
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        }

        fn shown(&self) -> Option<u8> {
            self.art.as_ref().map(|a| a.data()[3])
        }
    }

    /// A picture with a number in it.
    fn number(n: u8) -> Option<Pixmap> {
        let mut pix = Pixmap::new(58, 58)?;
        pix.data_mut().fill(n);
        Some(pix)
    }

    #[test]
    fn a_cover_is_read_once_and_the_last_one_stays_for_a_moment() {
        let mut s = Stand::new();
        s.covers.opens(&mut s.art, Some("a"));
        s.wants(Some("a"));
        s.wants(Some("a"));
        s.begins("a").send(number(1)).unwrap();
        assert_eq!((s.shown(), s.comes(), s.shown()), (None, true, Some(1)));
        s.wants(Some("a"));
        // the next song
        s.wants(Some("b"));
        let b = s.begins("b");
        assert!(!s.covers.late(&mut s.art, Instant::now()));
        assert_eq!(s.shown(), Some(1));
        assert!(s.covers.late(&mut s.art, Instant::now() + STAYS));
        assert_eq!(s.shown(), None, "it takes long: rather none than the wrong one");
        assert!(!s.covers.late(&mut s.art, Instant::now() + STAYS), "that is told once");
        b.send(number(2)).unwrap();
        assert_eq!((s.comes(), s.shown()), (true, Some(2)));
        assert!(!s.covers.late(&mut s.art, Instant::now() + STAYS));
        assert_eq!(s.shown(), Some(2));
        s.wants(None);
        assert_eq!(s.shown(), None, "a song without a cover");
        assert!(s.asked.try_recv().is_err(), "each was read once");
    }

    #[test]
    fn a_card_that_opens_shows_no_other_songs_cover_and_tries_again() {
        let mut s = Stand::new();
        s.wants(Some("a"));
        s.begins("a").send(number(1)).unwrap();
        assert!(s.comes());
        s.covers.opens(&mut s.art, Some("a"));
        s.wants(Some("a"));
        assert_eq!(s.shown(), Some(1), "the same song: there at once");
        s.covers.opens(&mut s.art, Some("b"));
        assert_eq!(s.shown(), None);
        s.wants(Some("b"));
        // the decoder panics (`given` finds nobody)
        drop(s.begins("b"));
        assert_eq!((s.comes(), s.shown()), (true, None));
        s.wants(Some("b"));
        assert!(s.asked.try_recv().is_err(), "not again and again");
        s.covers.opens(&mut s.art, Some("b"));
        s.wants(Some("b"));
        let b = s.begins("b");
        // closed, and opened while it is still on its way
        s.covers.opens(&mut s.art, Some("b"));
        s.wants(Some("b"));
        b.send(number(2)).unwrap();
        assert_eq!((s.comes(), s.shown()), (true, Some(2)));
        assert!(s.asked.try_recv().is_err());
        // on a screen with another scale
        s.covers.wants(&mut s.art, Some("b"), 1.25);
        assert_eq!(s.shown(), None);
        assert_eq!(s.asked.recv().unwrap().1, 73);
    }

    #[test]
    fn songs_passed_over_quickly_do_not_become_a_crowd() {
        let mut s = Stand::new();
        let [a, b] = ["a", "b"].map(|song| {
            s.wants(Some(song));
            s.begins(song)
        });
        s.wants(Some("c"));
        s.wants(Some("d"));
        assert_eq!(s.covers.reading.len(), READERS);
        a.send(number(1)).unwrap();
        assert_eq!((s.comes(), s.shown()), (true, None), "nobody waits for it any more, but now there is room");
        s.wants(Some("d"));
        s.begins("d").send(number(4)).unwrap();
        assert_eq!((s.comes(), s.shown()), (true, Some(4)));
        b.send(number(2)).unwrap();
        assert_eq!((s.comes(), s.shown()), (false, Some(4)), "a late one changes nothing");
        assert!(s.asked.try_recv().is_err());
    }
}

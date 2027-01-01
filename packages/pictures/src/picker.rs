//! What the viewer does outside of its window: choosing a file, the clipboard, and the way back from the trash.

use crate::folder;
use minos_core::undo::Binned;
use std::collections::HashMap;
use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use zbus::zvariant::{OwnedValue, Value};

/// What was asked to be opened: a path, or an address that begins with file://.
pub fn path_of(arg: OsString) -> PathBuf {
    let text = arg.to_string_lossy();
    let Some(rest) = text.strip_prefix("file://").filter(|r| r.starts_with('/')) else { return arg.into() };
    let (b, mut out, mut i) = (rest.as_bytes(), vec![], 0);
    while i < b.len() {
        let hex = b.get(i + 1..i + 3).filter(|_| b[i] == b'%').and_then(|h| std::str::from_utf8(h).ok());
        match hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
            Some(v) => {
                out.push(v);
                i += 3;
            }
            None => {
                out.push(b[i]);
                i += 1;
            }
        }
    }
    OsString::from_vec(out).into()
}

/// The desktop's own file chooser (the FileChooser portal; in Yggdrasil it is Minos), for one picture.
pub fn pick() -> Option<PathBuf> {
    let conn = zbus::blocking::Connection::session().ok()?;
    let token = format!("yggdrasil_pictures_{}", std::process::id());
    let sender = conn.unique_name()?.trim_start_matches(':').replace('.', "_");
    let request = format!("/org/freedesktop/portal/desktop/request/{sender}/{token}");
    let portal = "org.freedesktop.portal.Desktop";
    let proxy = zbus::blocking::Proxy::new(&conn, portal, request, "org.freedesktop.portal.Request").ok()?;
    let mut answers = proxy.receive_signal("Response").ok()?;
    let endings = folder::ENDINGS.iter().map(|e| (0u32, format!("*.{e}"))).collect();
    let filters: Vec<(&str, Vec<(u32, String)>)> = vec![("Pictures", endings)];
    let mut opts: HashMap<&str, Value> = HashMap::new();
    opts.insert("handle_token", Value::from(token.as_str()));
    opts.insert("filters", Value::from(filters));
    let at = "/org/freedesktop/portal/desktop";
    conn.call_method(Some(portal), at, Some("org.freedesktop.portal.FileChooser"), "OpenFile", &("", "Open a picture", opts)).ok()?;
    let (code, results): (u32, HashMap<String, OwnedValue>) = answers.next()?.body().deserialize().ok()?;
    let uris = results.get("uris").filter(|_| code == 0).and_then(|v| Vec::<String>::try_from(v.clone()).ok())?;
    uris.into_iter().next().map(|u| path_of(u.into()))
}

/// wl-copy has what it needs; it goes on serving it by itself, and its first process says whether the clipboard took it.
fn taken(mut c: std::process::Child) -> Result<(), String> {
    match c.wait() {
        Ok(status) if status.success() => Ok(()),
        _ => Err("the clipboard didn't accept it".into()),
    }
}

/// The file's bytes on the clipboard, as what FORMAT says they are. (Not for the window's own thread: it waits.)
pub fn copy(path: &Path, format: &str) -> Result<(), String> {
    let kind = match format {
        "PNG" => "image/png",
        "JPEG" => "image/jpeg",
        "GIF" => "image/gif",
        "WebP" => "image/webp",
        "BMP" => "image/bmp",
        "TIFF" => "image/tiff",
        "SVG" => "image/svg+xml",
        "JPEG XL" => "image/jxl",
        _ => return Err(format!("other apps don't accept {format} pictures")),
    };
    let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut run = Command::new("wl-copy");
    let run = run.args(["--type", kind]).stdin(file).stdout(Stdio::null()).stderr(Stdio::null());
    taken(run.spawn().map_err(|e| format!("wl-copy: {e}"))?)
}

/// Puts words on the clipboard. (It waits too.)
pub fn copy_text(text: &str) -> Result<(), String> {
    let mut run = Command::new("wl-copy");
    let run = run.args(["--type", "text/plain"]).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null());
    let mut c = run.spawn().map_err(|e| format!("wl-copy: {e}"))?;
    let mut to = c.stdin.take().ok_or("wl-copy isn't accepting anything")?;
    let _ = std::io::Write::write_all(&mut to, text.as_bytes());
    drop(to);
    taken(c)
}

/// Brings back what went to the trash, and says where it is now.
pub fn put_back(b: &Binned) -> Result<PathBuf, String> {
    let gone = "it's no longer in the trash";
    let (root, name) = b.item.parent().and_then(Path::parent).zip(b.item.file_name()).ok_or(gone)?;
    // (another thing can have its name there by now)
    let mut record = name.to_os_string();
    record.push(".trashinfo");
    if std::fs::read_to_string(root.join("info").join(record)).ok().as_ref() != Some(&b.record) {
        return Err(gone.into());
    }
    let r = minos_core::fileops::restore_from_trash(root, std::slice::from_ref(&b.item));
    r.back.into_iter().next().ok_or_else(|| r.failed.into_iter().next().unwrap_or_else(|| gone.into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_become_paths() {
        let p = |s: &str| path_of(s.into());
        assert_eq!(p("file:///home/a/My%20Photo%20(1).jpg"), Path::new("/home/a/My Photo (1).jpg"));
        assert_eq!(p("file:///a/%C3%A9%zz%4"), Path::new("/a/é%zz%4"));
        assert_eq!(p("a b.png"), Path::new("a b.png"));
        assert_eq!(p("file://host/a.png"), Path::new("file://host/a.png"), "not on this computer");
    }
}

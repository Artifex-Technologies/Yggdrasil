//! A stranger's file opens in a guest of Limbo's that is gone with its window (`limbo view`; YGG-773). Limbo writes for which types
//! there is a viewer in that guest (docs/CONTRACTS.md there, "Which files can be opened in a throwaway guest"); without that file, or
//! for another type, Minos offers nothing.

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, OnceLock};
use std::time::SystemTime;

const SAYS: &str = "/var/lib/limbo/viewer.json";
/// The one format that is read here.
const FORMAT: i64 = 1;

/// (another file in the tests)
fn says() -> PathBuf {
    std::env::var_os("MINOS_LIMBO_VIEWER").map_or_else(|| SAYS.into(), PathBuf::from)
}

/// The types that Limbo has a viewer for, in small letters.
fn types_in(text: &[u8]) -> Vec<String> {
    let v: serde_json::Value = serde_json::from_slice(text).unwrap_or_default();
    if v["format"].as_i64() != Some(FORMAT) {
        return vec![];
    }
    v["types"].as_array().into_iter().flatten().filter_map(|t| Some(t.as_str()?.to_lowercase())).collect()
}

/// What `file` ends with, and the types that this stands for: of the system's list the ones with the greatest weight.
struct Endings(HashMap<String, (u32, Vec<String>)>);

impl Endings {
    /// shared-mime-info's globs2, `50:application/pdf:*.pdf` a line. Patterns that are more than an ending are left out.
    fn read(texts: impl IntoIterator<Item = String>) -> Endings {
        let mut all: HashMap<String, (u32, Vec<String>)> = HashMap::new();
        for text in texts {
            for line in text.lines() {
                let mut parts = line.split(':');
                let (Some(Ok(weight)), Some(mime), Some(pattern)) = (parts.next().map(str::parse::<u32>), parts.next(), parts.next())
                else {
                    continue;
                };
                let Some(ending) = pattern.strip_prefix("*.").filter(|e| !e.contains(['*', '?', '['])) else { continue };
                let (most, types) = all.entry(ending.to_lowercase()).or_default();
                if weight > *most {
                    (*most, *types) = (weight, vec![]);
                }
                if weight == *most {
                    types.push(mime.to_lowercase());
                }
            }
        }
        Endings(all)
    }

    /// Of `name.tar.gz` first what `tar.gz` stands for.
    fn types(&self, name: &str) -> &[String] {
        let name = name.to_lowercase();
        let found = name.match_indices('.').find_map(|(i, _)| self.0.get(&name[i + 1..]));
        found.map_or(&[], |(_, types)| types)
    }
}

fn endings() -> &'static Endings {
    static ALL: OnceLock<Endings> = OnceLock::new();
    ALL.get_or_init(|| {
        let of = |var: &str, or: &str| std::env::var_os(var).filter(|v| !v.is_empty()).unwrap_or_else(|| or.into());
        let home = PathBuf::from(of("HOME", "/")).join(".local/share");
        let mut dirs = vec![PathBuf::from(of("XDG_DATA_HOME", &home.to_string_lossy()))];
        dirs.extend(std::env::split_paths(&of("XDG_DATA_DIRS", "/usr/local/share:/usr/share")));
        Endings::read(dirs.iter().filter_map(|d| std::fs::read_to_string(d.join("mime/globs2")).ok()))
    })
}

/// Whether Limbo opens a file of this name in a throwaway guest. Asked for each picture of an open menu: Limbo's word is read again
/// only when it has changed.
pub fn opens(name: &str) -> bool {
    static KNOWN: Mutex<Option<(SystemTime, Vec<String>)>> = Mutex::new(None);
    let says = says();
    let Ok(changed) = std::fs::metadata(&says).and_then(|m| m.modified()) else { return false };
    let mut known = KNOWN.lock().unwrap_or_else(|e| e.into_inner());
    if known.as_ref().is_none_or(|(at, _)| *at != changed) {
        *known = Some((changed, types_in(&std::fs::read(&says).unwrap_or_default())));
    }
    let Some((_, types)) = &*known else { return false };
    endings().types(name).iter().any(|t| types.contains(t)) && crate::privacy::on_path("limbo")
}

/// Limbo itself says that the file opens, asks for the password when the guest is to have the internet, and says what went wrong.
pub fn open(file: &Path, internet: bool) -> io::Result<()> {
    let mut c = Command::new("limbo");
    c.arg("view").args(internet.then_some("--internet")).arg("--").arg(file);
    let mut child = c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?;
    std::thread::spawn(move || child.wait());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_type_is_known_by_the_ending() {
        let e = Endings::read([
            "# a comment\n50:application/pdf:*.pdf\n50:application/gzip:*.gz\n50:application/x-compressed-tar:*.tar.gz\n".to_string(),
            "40:text/x-c++src:*.C:cs\n50:text/x-csrc:*.c\n10:x/y:*.pdf\n50:text/x-readme:readme*\n50:a/b:*.[1-9]\nno line\n".into(),
            "50:application/vnd.ms-word.document.macroEnabled.12:*.docm\n50:video/x-one:*.mkv\n50:video/two:*.mkv\n".into(),
        ]);
        assert_eq!(e.types("Bill.PDF"), ["application/pdf"]);
        assert_eq!(e.types("a.b.tar.gz"), ["application/x-compressed-tar"]);
        assert_eq!(e.types("a.pdf.gz"), ["application/gzip"]);
        assert_eq!(e.types("x.docm"), ["application/vnd.ms-word.document.macroenabled.12"]);
        assert_eq!(e.types("film.mkv"), ["video/x-one", "video/two"]);
        assert!(e.types("readme").is_empty() && e.types("a.").is_empty() && e.types("pdf").is_empty());
    }

    #[test]
    fn only_the_known_format_is_read() {
        assert_eq!(types_in(br#"{"format": 1, "types": ["Application/PDF", 3], "image": {}}"#), ["application/pdf"]);
        for other in [&br#"{"format": 2, "types": ["application/pdf"]}"#[..], b"{}", b"[]", b"", b"{\"format\": 1}"] {
            assert!(types_in(other).is_empty());
        }
    }
}

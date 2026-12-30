//! Actions of one's own in the right-click menu (YGG-710): a program that is started with the chosen files. No shell is involved: the
//! words are split here, nothing in them is expanded, and each file is an argument of its own, whatever its name.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Where the files go in the command, as in a .desktop file; without it they come last.
const FILES: &str = "%F";

const FILE: &str = "actions.json";

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct OwnAction {
    pub name: String,
    /// The program and what it is told before the files.
    pub command: String,
    /// What it is for: endings ("png jpg"), "folders", or empty for everything.
    pub kinds: String,
}

impl OwnAction {
    /// Whether it is for all of these files (with whether each is a folder).
    pub fn is_for<'a>(&self, mut files: impl Iterator<Item = (&'a str, bool)>) -> bool {
        let kinds: Vec<String> = self
            .kinds
            .split(|c: char| c.is_whitespace() || c == ',' || c == ';')
            .map(|k| k.trim_start_matches('*').trim_start_matches('.').to_lowercase())
            .filter(|k| !k.is_empty())
            .collect();
        let any = |is: &dyn Fn(&str) -> bool| kinds.iter().any(|k| is(k));
        !self.name.trim().is_empty()
            && !self.command.trim().is_empty()
            && files.all(|(name, is_dir)| {
                let name = name.to_lowercase();
                kinds.is_empty()
                    || if is_dir {
                        any(&|k| k == "folder" || k == "folders")
                    } else {
                        any(&|k| name.strip_suffix(k).is_some_and(|n| n.len() > 1 && n.ends_with('.')))
                    }
            })
    }

    /// The program and its arguments with the files in their place.
    pub fn argv(&self, files: &[PathBuf]) -> Result<Vec<OsString>, String> {
        let words = words(&self.command)?;
        let mut argv: Vec<OsString> = vec![];
        for w in &words {
            if w == FILES {
                argv.extend(files.iter().map(OsString::from));
            } else {
                argv.push(w.into());
            }
        }
        if !words.iter().any(|w| w == FILES) {
            argv.extend(files.iter().map(OsString::from));
        }
        match words.first() {
            Some(first) if first != FILES => Ok(argv),
            _ => Err("no program is named".into()),
        }
    }

    /// What stands in its way, for the settings.
    pub fn trouble(&self) -> Option<String> {
        if self.command.trim().is_empty() {
            return None;
        }
        let program = match self.argv(&[]) {
            Ok(argv) => argv[0].clone(),
            Err(e) => return Some(e),
        };
        let there = match program.to_str() {
            Some(p) if !p.contains('/') => crate::preview::tool_exists(p),
            _ => std::path::Path::new(&program).is_file(),
        };
        (!there).then(|| format!("there is no program {}", program.to_string_lossy()))
    }
}

/// The actions kept beside Minos's state. Each window writes the whole state when it closes, so in there an action added in another
/// one would be lost.
pub fn load(state: &Path) -> Vec<OwnAction> {
    let kept = std::fs::read(state.with_file_name(FILE)).ok();
    kept.and_then(|t| serde_json::from_slice(&t).ok()).unwrap_or_default()
}

pub fn save(state: &Path, actions: &[OwnAction]) -> std::io::Result<()> {
    let path = state.with_file_name(FILE);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(actions).map_err(std::io::Error::other)?)?;
    std::fs::rename(tmp, path)
}

/// The words of a line; quotes of either kind keep one together, and a backslash takes the next character as it is.
fn words(line: &str) -> Result<Vec<String>, String> {
    let (mut all, mut word, mut quote) = (vec![], None::<String>, None);
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match (c, quote) {
            ('\\', q) if q != Some('\'') => word.get_or_insert_default().extend(chars.next()),
            (c, Some(q)) if c == q => quote = None,
            ('"' | '\'', None) => {
                quote = Some(c);
                word.get_or_insert_default();
            }
            (c, None) if c.is_whitespace() => all.extend(word.take()),
            (c, _) => word.get_or_insert_default().push(c),
        }
    }
    if quote.is_some() {
        return Err("a quotation mark is not closed".into());
    }
    all.extend(word);
    Ok(all)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn action(command: &str, kinds: &str) -> OwnAction {
        OwnAction { name: "Shrink".into(), command: command.into(), kinds: kinds.into() }
    }

    #[test]
    fn each_file_is_one_argument_and_nothing_is_expanded() {
        let files = [PathBuf::from("/p/a b; rm.png"), PathBuf::from("/p/$(x).png")];
        let argv = |c: &str| action(c, "").argv(&files).map(|v| v.into_iter().map(|w| w.into_string().unwrap()).collect::<Vec<_>>());
        assert_eq!(argv("shrink -q 80").unwrap(), ["shrink", "-q", "80", "/p/a b; rm.png", "/p/$(x).png"]);
        assert_eq!(argv("mv %F '/my place' $HOME").unwrap(), ["mv", "/p/a b; rm.png", "/p/$(x).png", "/my place", "$HOME"]);
        assert_eq!(argv(r#""/opt/My App/run" a\ b "" "it's""#).unwrap()[..4], ["/opt/My App/run", "a b", "", "it's"]);
        assert!(argv("say \"hello").is_err() && argv("  ").is_err() && argv("%F").is_err());
    }

    #[test]
    fn it_is_shown_for_its_kinds_only() {
        let is = |kinds: &str, files: &[(&str, bool)]| action("x", kinds).is_for(files.iter().copied());
        assert!(is("", &[("a", false), ("b", true)]));
        assert!(is("png, *.JPG", &[("a.png", false), ("b.jpg", false)]));
        assert!(!is("png", &[("a.png", false), ("b.txt", false)]), "all of them have to fit");
        assert!(!is("png", &[("a.png", true)]) && !is("png", &[("apng", false)]) && !is("png", &[(".png", false)]));
        assert!(is("folders tar.gz", &[("a", true), ("b.tar.gz", false)]));
        // one that is not filled in yet is not in the menu
        assert!(!OwnAction { name: " ".into(), ..action("x", "") }.is_for([("a", false)].into_iter()));
        assert!(!action("", "").is_for([("a", false)].into_iter()));
    }

    #[test]
    fn a_program_that_is_missing_is_told() {
        assert_eq!(action("sh -c", "").trouble(), None);
        assert_eq!(action("/no/such -x", "").trouble().unwrap(), "there is no program /no/such");
        assert!(action("no-such-program-here", "").trouble().is_some());
    }
}

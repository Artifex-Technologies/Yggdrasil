//! The files that wait to go into a cloud drive, one by one: since when, what the drive has against them, and what can be done.
//!
//! **Where the causes come from.** rclone's queue (`vfs/queue`) says how often an upload was tried, and not why it failed. The last
//! hundred transfers that ended (`core/transferred`) have the error of each, under the file's path in the drive. What Minos itself
//! sends (held.rs) has its cause in the note on the file.
//!
//! **Sent again.** A plain upload of rclone's goes up at once (`vfs/queue-set-expiry`). One that stayed from rclone's last run, and one
//! that was set aside, could replace something newer in the cloud: `minos-cloud resume-uploads` looks after those and asks the cloud
//! first. It is told which ones the person wants now, by a socket it sleeps on.
//!
//! **Not uploaded any more.** rclone has no call that takes an upload out of its queue. Deleting the file in the drive deletes what the
//! cloud has of it, too, and renaming it moves that. So there is only one way that can lose nothing: the waiting file itself is moved,
//! by a rename, to a folder outside of the drive, and only while no rclone has it at work ([`CloudDrive::keep_cached`]).

use std::collections::HashMap;
use std::ffi::OsStr;
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::net::UnixDatagram;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use serde_json::Value;

use crate::cloud::{self, QueueItem, RC_LIMIT};
use crate::drives::CloudDrive;
use crate::held;

/// Why an upload failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Cause {
    /// Proton has a half upload of the file.
    Draft,
    Full,
    /// The disk here, not the cloud: rclone fetches the parts that are missing before it uploads a file.
    DiskFull,
    TooBig,
    SignedOut,
    NoConnection,
    NoAnswer,
    Busy,
    Changed,
    Altered,
    Folder,
    Denied,
    /// rclone does not remember it.
    Unknown,
    /// What the drive said, when it is none of these.
    Said(String),
    /// What this computer has against it.
    Here(String),
}

/// The words by which each cause is known, the first that fits: what rclone and the clouds' programs for it say, in small letters. An
/// error often has several, "Post https://...: i/o timeout" or "403: storageQuotaExceeded".
const WORDS: [(Cause, &[&str]); 12] = [
    (Cause::Draft, &["a draft exist", "draft already exists"]),
    (
        Cause::Full,
        &[
            "storage quota",
            "storagequotaexceeded",
            "quotalimitreached",
            "insufficient_space",
            "insufficient storage",
            "storage_limit_exceeded",
            "not enough space",
            "not enough storage",
        ],
    ),
    (Cause::DiskFull, &["no space left on device"]),
    (Cause::TooBig, &["too large", "too big", "maximum file size", "status=413"]),
    (
        Cause::SignedOut,
        &[
            "invalid_grant",
            "couldn't fetch token",
            "token expired",
            "expired_access_token",
            "invalidauthenticationtoken",
            "invalid refresh token",
            "invalid access token",
            "status=401",
            "401 unauthorized",
            "code=10013",
        ],
    ),
    (
        Cause::Busy,
        &[
            "status=429",
            "too many requests",
            "ratelimitexceeded",
            "rate_limit",
            "status=500",
            "status=502",
            "status=503",
            "status=504",
            "internal server error",
            "bad gateway",
            "service unavailable",
            "gateway timeout",
        ],
    ),
    (
        Cause::NoConnection,
        &["no such host", "server misbehaving", "network is unreachable", "no route to host", "connection refused", "connection reset"],
    ),
    // "does not answer": in the notes of older versions on files that still wait (held.rs)
    (
        Cause::NoAnswer,
        &["timeout", "timed out", "deadline exceeded", "isn't responding", "does not answer", "no answer from rclone", "unexpected eof"],
    ),
    (Cause::Changed, &["source file is being updated", "changed meanwhile"]),
    (Cause::Altered, &["corrupted on transfer"]),
    (Cause::Folder, &["is a directory not a file"]),
    (Cause::Denied, &["status=403", "access denied", "forbidden", "insufficientfilepermissions"]),
];

impl Cause {
    /// From the words of rclone or its cloud.
    pub fn of(said: &str) -> Cause {
        let small = said.to_lowercase();
        let known = WORDS.iter().find(|(_, words)| words.iter().any(|w| small.contains(w)));
        known.map_or_else(|| Cause::Said(short(said)), |(cause, _)| cause.clone())
    }

    /// As the person reads it. `keeps_drafts`: rclone is set to leave a half upload where it is.
    pub fn text(&self, drive: &str, keeps_drafts: bool) -> String {
        match self {
            Cause::Draft => {
                let then = if keeps_drafts {
                    "rclone is set to leave it there (replace_existing_draft = false)."
                } else {
                    "If that doesn't help, disconnect the drive and connect it again so rclone replaces the incomplete upload."
                };
                format!(
                    "An incomplete upload of this file is in the way in {drive}. It's from an earlier try, or another computer is \
                     uploading the file right now. Retry uploads it again. {then}"
                )
            }
            Cause::Full => format!("There's no space left in {drive}."),
            Cause::DiskFull => "There's no space left on your computer's disk.".into(),
            Cause::TooBig => format!("The file is too big for {drive}."),
            Cause::SignedOut => format!("{drive} no longer accepts your sign-in. Sign in again in Settings > Cloud storage."),
            Cause::NoConnection => format!("There's no connection to {drive}."),
            Cause::NoAnswer => format!("{drive} didn't respond in time, or the connection was lost."),
            Cause::Busy => format!("{drive} can't accept files right now."),
            Cause::Changed => "The file changed while it was being uploaded.".into(),
            Cause::Altered => format!("What arrived in {drive} doesn't match what was sent."),
            Cause::Folder => format!("{drive} has a folder with this name."),
            Cause::Denied => format!("{drive} doesn't allow you to save this file there."),
            Cause::Unknown => "The last try failed, and rclone no longer says why. Retry to find out.".into(),
            Cause::Said(said) => format!("{drive} didn't accept it: {said}"),
            Cause::Here(why) => format!("It isn't in the drive: {why}."),
        }
    }
}

/// In one line that can be read: some clouds answer with a whole web page.
fn short(said: &str) -> String {
    let mut line = said.split_whitespace().collect::<Vec<_>>().join(" ");
    if let Some((end, _)) = line.char_indices().nth(300) {
        line.truncate(end);
        line += "...";
    }
    line
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    Failed(Cause),
    Uploading,
    Waiting,
}

/// A file that is not in the drive yet.
#[derive(Clone, Debug, PartialEq)]
pub struct Upload {
    /// Its path in the drive.
    pub name: PathBuf,
    pub size: u64,
    /// Since when it waits, as far as this computer knows.
    pub since: Option<SystemTime>,
    pub state: State,
    /// Whether it can be sent again now.
    pub retry: bool,
    pub at: At,
    /// The folder it can be moved to instead of being uploaded.
    pub keep: Option<PathBuf>,
}

/// Where the waiting file is.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum At {
    /// In rclone's hands, with this number in its queue.
    Queue(u64),
    /// In rclone's cache, which no rclone has at work.
    Cache,
    /// Here: set aside by Minos, or in the drive's folder while that is off.
    File(PathBuf),
}

/// What waits for a drive.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct List {
    /// Whether the drive is on.
    pub on: bool,
    /// Whether its rclone did not say what it has to upload.
    pub silent: bool,
    /// Those that failed first, then the one that waits longest.
    pub uploads: Vec<Upload>,
}

/// How the last try of each file ended, by its path in the drive: its error, "" when it went well.
pub type Errors = HashMap<String, String>;

/// The errors of what is in rclone's queue. It is asked only when there is something to find out.
pub fn errors(socket: &Path, queue: &[QueueItem]) -> Errors {
    if !queue.iter().any(tried) {
        return Errors::new();
    }
    let said = cloud::rc_at(socket, "core/transferred", &[("group", OsStr::new("global_stats"))], RC_LIMIT);
    last_errors(&said.ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default())
}

/// The same from the answer to `core/transferred`.
fn last_errors(answer: &Value) -> Errors {
    let mut last: HashMap<&str, (SystemTimeText, &str)> = HashMap::new();
    for t in answer["transferred"].as_array().into_iter().flatten() {
        let (Some(name), Some(error)) = (t["name"].as_str(), t["error"].as_str()) else { continue };
        // a download and a file that is only compared are listed as well
        if t["checked"] == true {
            continue;
        }
        let at = sortable(t["completed_at"].as_str().unwrap_or_default());
        if last.get(name).is_none_or(|(before, _)| *before <= at) {
            last.insert(name, (at, error));
        }
    }
    last.into_iter().map(|(name, (_, error))| (name.into(), error.into())).collect()
}

/// A time of rclone's in a form that can be compared: it writes no zeros at the end of a second's parts.
type SystemTimeText = (String, String);

fn sortable(at: &str) -> SystemTimeText {
    let (second, rest) = at.split_at_checked(19).unwrap_or((at, ""));
    (second.into(), rest.trim_start_matches('.').chars().take_while(char::is_ascii_digit).collect())
}

/// How an item of rclone's queue stands.
fn state(i: &QueueItem, errors: &Errors) -> State {
    match errors.get(&i.name) {
        _ if i.uploading => State::Uploading,
        _ if !failed(i, errors) => State::Waiting,
        Some(e) if !e.is_empty() => State::Failed(Cause::of(e)),
        _ => State::Failed(Cause::Unknown),
    }
}

/// Whether a try of this item of the queue has ended.
fn tried(i: &QueueItem) -> bool {
    i.tries > u64::from(i.uploading)
}

/// Whether it failed so far. While it is tried once more that is not over yet. A try that was called off is no failure: the file was
/// saved once more, and it begins anew.
pub fn failed(i: &QueueItem, errors: &Errors) -> bool {
    tried(i) && !errors.get(&i.name).is_some_and(|e| e.contains("context canceled"))
}

/// Since when a file waits: since it was last changed, or since it was made when it has an older date (a copy keeps that of its original).
fn since(file: &Path) -> Option<SystemTime> {
    began(&fs::symlink_metadata(file).ok()?)
}

fn began(m: &fs::Metadata) -> Option<SystemTime> {
    let changed = m.modified().ok().filter(|at| *at <= SystemTime::now());
    m.created().ok().max(changed)
}

/// The size of a file that was just found, and since when it waits. None: it has gone since (uploaded, or moved for the next try), so it is
/// no longer one that waits there.
fn found(file: &Path) -> Option<(u64, Option<SystemTime>)> {
    match fs::symlink_metadata(file) {
        Ok(m) => Some((m.len(), began(&m))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(_) => Some((0, None)),
    }
}

/// All that waits for a drive. `added`: false of a Proton Drive that was not added; then only what was set aside is meant for it.
pub fn list(drive: &CloudDrive, added: bool) -> List {
    let on = added && drive.mounted();
    let (mut silent, mut uploads) = (false, vec![]);
    let to = drive.out();
    let keep = |file: &Path| held::out_to(file, &to).cloned();
    let size = |file: &Path| fs::symlink_metadata(file).map_or(0, |m| m.len());
    for a in held::aside(&drive.places) {
        let Some((size, since)) = found(&a.file) else { continue };
        let last = !a.whole || a.why.as_ref().is_some_and(|w| w.last);
        let cause = a.why.map(|w| if w.cloud { Cause::of(&w.text) } else { Cause::Here(w.text) });
        let cause = cause.or_else(|| (!a.whole).then(|| Cause::Here("a part is missing".into())));
        uploads.push(Upload {
            size,
            since,
            retry: on && cause.is_some() && !last,
            state: cause.map_or(State::Waiting, State::Failed),
            keep: keep(&a.file).filter(|_| a.whole && !a.link),
            at: At::File(a.file),
            name: a.rel,
        });
    }
    let cache = drive.cache().filter(|_| added);
    if on {
        let queue = cloud::upload_queue_at(&drive.socket);
        silent = queue.is_none();
        let queue = queue.unwrap_or_default();
        let errors = errors(&drive.socket, &queue);
        for i in queue {
            let state = state(&i, &errors);
            uploads.push(Upload {
                size: i.size,
                since: cache.as_ref().and_then(|(data, _)| since(&data.join(&i.name))),
                retry: matches!(state, State::Failed(_)),
                state,
                at: At::Queue(i.id),
                keep: None,
                name: i.name.into(),
            });
        }
    } else if added {
        let (data, meta) = cache.unwrap_or_default();
        for p in held::pending(&data, &meta) {
            let file = data.join(&p.rel);
            let (size, since, keep) = (size(&file), since(&file), keep(&file).filter(|_| p.sure()));
            uploads.push(Upload { name: p.rel, size, since, state: State::Waiting, retry: false, at: At::Cache, keep });
        }
        // in this order: what somebody mounted there is not looked through
        let here = if drive.stranger().is_none() { held::files_below(drive.folder()) } else { vec![] };
        for name in here {
            let file = drive.folder().join(&name);
            let Some((size, since)) = found(&file) else { continue };
            uploads.push(Upload { name, size, since, state: State::Waiting, retry: false, at: At::File(file), keep: None });
        }
    }
    if added {
        // those of an alias among the files of another drive
        let data = drive.before().map(|(data, _)| data).unwrap_or_default();
        for name in drive.left_behind() {
            if !uploads.iter().any(|u| u.at == At::Cache && u.name == name) {
                let (size, since) = (size(&data.join(&name)), since(&data.join(&name)));
                uploads.push(Upload { name, size, since, state: State::Waiting, retry: false, at: At::Cache, keep: None });
            }
        }
    }
    let order = |u: &Upload| match u.state {
        State::Failed(_) => 0,
        State::Uploading => 1,
        State::Waiting => 2,
    };
    uploads.sort_by(|a, b| (order(a), a.since, &a.name).cmp(&(order(b), b.since, &b.name)));
    List { on, silent, uploads }
}

/// Has uploads of these files of the drive tried again now, those that go on by themselves later. An error says how many of them it is
/// not, and why: nothing is changed about those.
pub fn retry(drive: &CloudDrive, names: &[PathBuf]) -> Result<usize, String> {
    let (stay, queue) = (drive.stay(), cloud::upload_queue_at(&drive.socket).ok_or("The drive's rclone isn't responding.")?);
    // the uploads that rclone kept from its last run have the first numbers
    let kept = |i: &QueueItem| i.id <= stay.len() as u64 && stay.iter().any(|s| s.name == i.name);
    let sender = UnixDatagram::unbound().and_then(|s| {
        s.set_write_timeout(Some(RC_LIMIT))?;
        s.connect(drive.wanted_socket()).map(|()| s)
    });
    let (mut done, mut why) = (0, None);
    for name in names {
        let start = Instant::now();
        let item = queue.iter().find(|i| Path::new(&i.name) == name && !i.uploading);
        let own = item.filter(|i| !kept(i)).map(|i| {
            let id = i.id.to_string();
            let with = [("id", OsStr::new(&id)), ("expiry", OsStr::new(AT_ONCE))];
            cloud::rc_at(&drive.socket, "vfs/queue-set-expiry", &with, RC_LIMIT).map(|_| ())
        });
        let looked_after = item.is_some_and(kept) || held::waits(&drive.places, name);
        let told = looked_after.then(|| {
            let told = sender.as_ref().is_ok_and(|s| s.send(name.as_os_str().as_bytes()).is_ok());
            // nobody would ask the cloud first whether it has something newer
            told.then_some(()).ok_or_else(|| {
                "the part of Minos that handles uploads isn't running. Uploading continues the next time the drive starts".into()
            })
        });
        match own.into_iter().chain(told).reduce(Result::and).unwrap_or_else(|| Err("nothing is waiting there anymore".into())) {
            Ok(()) => {
                if let Some(i) = item.filter(|_| drive.drive.is_proton()) {
                    cloud::note_retry(i);
                }
                done += 1;
            }
            Err(e) => {
                why = Some(e);
                // whoever gives no answer gives none about the others either, and that may be hundreds
                if start.elapsed() >= RC_LIMIT {
                    break;
                }
            }
        }
    }
    match why {
        None => Ok(done),
        Some(why) if names.len() == 1 => Err(format!("Couldn't retry: {why}.")),
        Some(why) => Err(format!("Couldn't retry {} of {} files: {why}.", names.len() - done, names.len())),
    }
}

/// For `vfs/queue-set-expiry`: before all others, as rclone's documentation has it.
const AT_ONCE: &str = "-1000000000";

/// Moves a waiting file to where the person finds it, and nothing uploads it any more. Nothing is deleted, here or in the cloud. An error
/// means that nothing was changed.
pub fn keep_here(drive: &CloudDrive, upload: &Upload) -> Result<PathBuf, String> {
    let kept = match &upload.at {
        At::File(file) => drive.keep_aside(file),
        At::Cache => drive.keep_cached(&upload.name),
        At::Queue(_) => return Err("Nothing was changed: the drive is connected.".into()),
    };
    kept.map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => "Nothing was changed: the file is no longer waiting.".into(),
        _ => format!("Nothing was changed: {}.", crate::fileops::reason(&e)),
    })
}

/// How long to wait before the next look at a list that took this long to read.
pub fn again(took: Duration) -> Duration {
    (took * 20).max(Duration::from_secs(2))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// What rclone 1.76.1 and the clouds' programs for it write.
    #[test]
    fn the_cause_is_told_in_clear_words() {
        let post = r#"Post "https://drive-api.proton.me/drive/blocks": "#;
        for (said, want) in [
            (
                "a draft exist - usually this means a file is being uploaded at another client, or, there was a failed upload attempt",
                Cause::Draft,
            ),
            ("409 POST https://x/files: Draft already exists on this revision (Code=2500, Status=409)", Cause::Draft),
            ("422 POST https://x/blocks: Storage quota exceeded (Code=1, Status=422)", Cause::Full),
            ("googleapi: Error 403: The user's Drive storage quota has been exceeded., storageQuotaExceeded", Cause::Full),
            ("upload failed: path/insufficient_space/...", Cause::Full),
            ("write /home/me/.cache/rclone/vfs/Work/a.mp4: no space left on device", Cause::DiskFull),
            ("googleapi: Error 403: Rate limit exceeded, rateLimitExceeded", Cause::Busy),
            ("503 POST https://x/files: Service Unavailable (Code=0, Status=503)", Cause::Busy),
            ("504 Gateway Timeout", Cause::Busy),
            ("couldn't fetch token: invalid_grant: maybe token expired? - try refreshing", Cause::SignedOut),
            ("422 POST https://x/auth/refresh: Invalid refresh token (Code=10013, Status=422)", Cause::SignedOut),
            (&format!("{post}dial tcp: lookup drive-api.proton.me: no such host"), Cause::NoConnection),
            (&format!("{post}dial tcp 1.2.3.4:443: connect: network is unreachable"), Cause::NoConnection),
            (&format!("{post}dial tcp 1.2.3.4:443: i/o timeout"), Cause::NoAnswer),
            (&format!("{post}context deadline exceeded (Client.Timeout exceeded while awaiting headers)"), Cause::NoAnswer),
            ("can't copy - source file is being updated (size changed from 3 to 4)", Cause::Changed),
            ("corrupted on transfer: sizes differ src 3 vs dst 4", Cause::Altered),
            ("the cloud does not answer", Cause::NoAnswer), // a note of an older version
            ("is a directory not a file", Cause::Folder),
            ("something new", Cause::Said("something new".into())),
        ] {
            assert_eq!(Cause::of(said), want, "{said}");
        }
        let page = format!("<html>\n  <body>{}", "ü".repeat(5000));
        assert_eq!(Cause::of(&page), Cause::Said(format!("<html> <body>{}...", "ü".repeat(287))));
        for (cause, _) in &WORDS {
            let text = cause.text("Work", false);
            assert!(!text.to_lowercase().contains("timeout") && text.ends_with('.'), "{text}");
        }
        let of_draft = |keeps| Cause::Draft.text("Proton Drive", keeps);
        assert!(of_draft(false).contains("incomplete upload") && of_draft(false).contains("connect it again"), "{}", of_draft(false));
        assert!(of_draft(true).contains("set to leave it there") && !of_draft(true).contains("connect it again"), "{}", of_draft(true));
    }

    #[test]
    fn the_last_try_of_a_file_counts() {
        let ended = |name: &str, at: &str, error: &str| json!({"name": name, "completed_at": at, "error": error, "checked": false});
        let mut compared = ended("a", "2026-12-31T10:00:09+01:00", "");
        compared["checked"] = json!(true);
        let answer = json!({"transferred": [
            ended("a", "2026-12-31T10:00:05.15+01:00", "no such host"),
            ended("a", "2026-12-31T10:00:05.5+01:00", "a draft exist"),
            ended("a", "2026-12-31T10:00:05+01:00", "first"),
            ended("b", "2026-12-31T10:00:05+01:00", "context canceled"),
            compared,
        ]});
        let errors = last_errors(&answer);
        let item = |name: &str, tries, uploading| QueueItem { id: 1, name: name.into(), size: 0, tries, uploading };
        let of = |name, tries, uploading| state(&item(name, tries, uploading), &errors);
        assert_eq!(of("a", 2, false), State::Failed(Cause::Draft));
        assert_eq!(of("a", 3, true), State::Uploading);
        assert_eq!(of("a", 0, false), State::Waiting, "another save of it");
        assert_eq!(of("b", 1, false), State::Waiting, "it was saved again while it was uploaded");
        assert_eq!(of("c", 1, false), State::Failed(Cause::Unknown));
        let failed = |name, tries, uploading| failed(&item(name, tries, uploading), &errors);
        assert_eq!([failed("a", 1, true), failed("a", 2, true), failed("a", 1, false)], [false, true, true]);
        assert!(!failed("b", 1, false) && !failed("b", 2, true), "it was saved again while it was uploaded");
    }

    /// Files come and go while the list is made: one that has just been uploaded stood in it with no size and no time.
    #[test]
    fn a_file_that_goes_while_the_list_is_made_is_not_in_it() {
        let dir = std::env::temp_dir().join(format!("minos-goes-{}", std::process::id()));
        let file = dir.join("saved 2026-12-20 10-00-00/b.txt");
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        let kind = yggdrasil_clouddrives::Kind::Remote { provider: "drive".into(), mount: "/nowhere/work".into() };
        let drive = yggdrasil_clouddrives::Drive { name: "work".into(), kind };
        let drive = CloudDrive { drive, remote: "work:".into(), socket: dir.join("no.sock"), places: vec![dir.clone()] };
        let over = std::sync::atomic::AtomicBool::new(false);
        let relaxed = std::sync::atomic::Ordering::Relaxed;
        let (mut there, mut odd) = (0, vec![]);
        std::thread::scope(|s| {
            s.spawn(|| {
                while !over.load(relaxed) {
                    // (whole at once, as it is moved there)
                    fs::write(dir.with_extension("new"), "b").unwrap();
                    fs::rename(dir.with_extension("new"), &file).unwrap();
                    fs::remove_file(&file).unwrap();
                }
            });
            let t = Instant::now();
            while t.elapsed() < Duration::from_millis(1500) {
                for u in list(&drive, false).uploads {
                    there += 1;
                    odd.extend((u.size != 1 || u.since.is_none()).then_some(u));
                }
            }
            over.store(true, relaxed);
        });
        let _ = fs::remove_dir_all(&dir);
        assert!(there > 0);
        assert!(odd.is_empty(), "{} of {there}: {:?}", odd.len(), odd[0]);
    }

    /// "Retry all" of a few hundred files would take a quarter of an hour, with each button out of reach.
    #[test]
    fn an_rclone_that_says_nothing_is_asked_once() {
        use std::io::{Read, Write};
        let dir = std::env::temp_dir().join(format!("minos-silent-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let socket = dir.join("work.sock");
        let _ = fs::remove_file(&socket);
        let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut open = vec![];
            for mut s in listener.incoming().flatten() {
                let mut asked = [0; 1024];
                let n = s.read(&mut asked).unwrap();
                if String::from_utf8_lossy(&asked[..n]).starts_with("POST /vfs/queue ") {
                    let queue = ["a", "b", "c"].iter().enumerate().map(|(i, name)| json!({"id": i + 1, "name": name, "tries": 1}));
                    let _ = write!(s, "HTTP/1.0 200 OK\r\n\r\n{}", json!({"queue": queue.collect::<Vec<_>>()}));
                } else {
                    let _ = tx.send(());
                    open.push(s);
                }
            }
        });
        let kind = yggdrasil_clouddrives::Kind::Remote { provider: "drive".into(), mount: "/nowhere/work".into() };
        let drive = yggdrasil_clouddrives::Drive { name: "work".into(), kind };
        let drive = CloudDrive { drive, remote: "work:".into(), socket, places: vec![] };
        let said = retry(&drive, &["a", "b", "c"].map(PathBuf::from)).unwrap_err();
        assert!(said.starts_with("Couldn't retry 3 of 3 files"), "{said}");
        assert_eq!(rx.try_iter().count(), 1);
        let _ = fs::remove_dir_all(&dir);
    }
}

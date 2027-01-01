//! A stand-in for the control connection of a cloud drive's mount: the calls that Minos makes, answered as rclone 1.76.1 answers them.
//! The cloud is a folder. So is the drive: it shows what the cloud had when rclone was last told to look again. It is Proton Drive
//! unless it is told what else it can.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs::{self, File};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde_json::{json, Value};

use super::{datetime, seconds};

pub type With = BTreeMap<String, OsString>;

#[derive(Default)]
pub struct Rclone {
    cloud: PathBuf,
    drive: PathBuf,
    /// The remote's name, what it stands for when that is another one, and the kind of checksum its files have.
    pub name: String,
    pub alias: Option<(&'static str, &'static str)>,
    pub sums: &'static str,
    /// What the cloud says to everything, and to uploads only.
    pub down: Option<&'static str>,
    pub refuses: Option<&'static str>,
    /// The changes that the mount still has to upload, and those of them that are on their way.
    pub queue: Vec<String>,
    pub uploading: Vec<String>,
    /// How often each of them failed, and those that are up by now.
    pub tries: u64,
    pub up: Vec<String>,
    /// The transfers of the mount that ended: each with its file and its error.
    pub ended: Vec<(&'static str, &'static str)>,
    /// When they were let go up, one after the other: the name, and in how many seconds.
    pub expiry: Vec<(String, String)>,
    /// How often an upload is not finished yet when it is asked for, and the files that nothing is said of (or the whole "work:").
    pub slow: u32,
    pub silent: Vec<&'static str>,
    /// Whether the cloud has no checksums, and whether it keeps something else than it was sent.
    pub no_sums: bool,
    pub spoils: bool,
    /// Whether it keeps the length of what it is sent and another text, whether it keeps no times, and whether it has no regard to
    /// capitals.
    pub swaps: bool,
    pub no_times: bool,
    pub fold: bool,
    /// A file of which there are two, and the text of the one that is found; and a document that has no length.
    pub twin: Option<(&'static str, &'static str)>,
    pub document: &'static str,
    /// Whether it finds a file only by the name it lists it under: with a symbol for each control character, and the sign ‛ twice. And how
    /// often it says of a new file that it is not there.
    pub symbols: bool,
    pub lags: u32,
    /// Whether rclone does not find a file right after it uploaded it, and says so.
    pub misses: bool,
    hidden: BTreeMap<OsString, u32>,
    jobs: Vec<Job>,
}

struct Job {
    call: String,
    with: With,
    left: u32,
    done: Option<Result<Value, String>>,
}

impl Rclone {
    pub fn new(cloud: &Path, drive: &Path) -> Rclone {
        Rclone { cloud: cloud.into(), drive: drive.into(), name: "proton".into(), sums: "sha1", ..Default::default() }
    }

    pub fn ask(&mut self, call: &str, with: &With) -> Result<Value, String> {
        let number = || with["jobid"].to_str().unwrap().parse::<usize>().unwrap();
        match call {
            "vfs/queue" => {
                let size = |name: &String| fs::metadata(self.drive.join(name)).map_or(0, |m| m.len());
                let item = |(i, name): (usize, &String)| json!({"name": name, "id": i + 1, "size": size(name), "tries": self.tries, "uploading": self.uploading.contains(name)});
                Ok(
                    json!({"queue": self.queue.iter().enumerate().filter(|(_, name)| !self.up.contains(name)).map(item).collect::<Vec<_>>()}),
                )
            }
            "vfs/queue-set-expiry" => {
                let (id, time) = (with["id"].to_str().unwrap().parse::<usize>().unwrap(), with["expiry"].to_str().unwrap());
                time.parse::<f64>().map_err(|e| e.to_string())?;
                let name = self.queue.get(id - 1).ok_or("item not found in queue")?;
                self.expiry.push((name.clone(), time.to_string()));
                Ok(json!({}))
            }
            "core/transferred" => {
                assert_eq!(with["group"], "global_stats", "the others are of Minos itself");
                let ended = |(name, error): &(&str, &str)| json!({"name": name, "error": error, "checked": false, "completed_at": "2026-12-31T10:00:05.5+01:00"});
                Ok(json!({"transferred": self.ended.iter().map(ended).collect::<Vec<_>>()}))
            }
            "vfs/forget" => {
                // the folders first, as a program finds them on its way to the file
                let mut names: Vec<&OsString> =
                    with.iter().map(|(key, name)| if key.starts_with("file") { name } else { panic!("{key}") }).collect();
                names.sort();
                names.into_iter().for_each(|name| self.show(Path::new(name)));
                Ok(json!({"forgotten": []}))
            }
            // it forgets what ended a minute ago
            "job/status" if number() >= self.jobs.len() => Err("job not found".into()),
            "job/status" => Ok(self.status(number())),
            "job/stop" => {
                self.stop(number());
                Ok(json!({}))
            }
            "job/stopgroup" => {
                (0..self.jobs.len()).for_each(|i| self.stop(i));
                Ok(json!({}))
            }
            "operations/fsinfo" if !with.contains_key("_async") => self.answer(call, with),
            _ if with.contains_key("_async") => {
                let left = if call == "operations/copyfile" { self.slow } else { 0 };
                self.jobs.push(Job { call: call.into(), with: with.clone(), left, done: None });
                Ok(json!({"jobid": self.jobs.len() - 1}))
            }
            _ => panic!("rclone was asked for {call}"),
        }
    }

    fn finds(&self, name: &OsString) -> bool {
        !self.symbols || name.to_str().is_some_and(|name| listed(name) == name)
    }

    /// Where the cloud has a file or folder.
    fn there(&self, name: &Path) -> PathBuf {
        let mut at = self.cloud.clone();
        for part in name {
            let like = |n: &OsString| self.fold && n.to_string_lossy().to_lowercase() == part.to_string_lossy().to_lowercase();
            let mut names = fs::read_dir(&at).into_iter().flatten().flatten().map(|e| e.file_name());
            let name = if at.join(part).exists() { None } else { names.find(like) };
            at.push(name.unwrap_or_else(|| part.into()));
        }
        at
    }

    fn show(&self, name: &Path) {
        let (from, to) = (self.there(name), self.drive.join(name));
        if from.is_dir() {
            fs::create_dir_all(to).unwrap();
        } else if from.is_file() {
            copy(&from, &to);
        } else if to.exists() {
            fs::remove_file(to).unwrap();
        }
    }

    fn stop(&mut self, i: usize) {
        self.jobs[i].done.get_or_insert_with(|| Err("context canceled".into()));
    }

    fn status(&mut self, i: usize) -> Value {
        let with = |key: &str| self.jobs[i].with.get(key);
        let silent = self.silent.iter().any(|s| ["fs", "remote"].iter().any(|key| with(key).is_some_and(|w| w == s)));
        if self.jobs[i].done.is_none() && (silent || self.jobs[i].left > 0) {
            self.jobs[i].left = self.jobs[i].left.saturating_sub(1);
            return json!({"finished": false, "success": false, "error": ""});
        }
        if self.jobs[i].done.is_none() {
            let (call, with) = (self.jobs[i].call.clone(), self.jobs[i].with.clone());
            let hidden = with.get("remote").and_then(|name| self.hidden.get_mut(name)).filter(|n| **n > 0).map(|n| *n -= 1);
            let done = if hidden.is_some() { Ok(json!({"item": null})) } else { self.answer(&call, &with) };
            if call == "operations/copyfile" {
                self.hidden.insert(with["dstRemote"].clone(), self.lags);
            }
            self.jobs[i].done = Some(done);
        }
        match self.jobs[i].done.as_ref().unwrap() {
            Ok(output) => json!({"finished": true, "success": true, "error": "", "output": output}),
            Err(e) => json!({"finished": true, "success": false, "error": e, "output": {}}),
        }
    }

    fn answer(&self, call: &str, with: &With) -> Result<Value, String> {
        let remote = format!("{}:", self.name);
        let at = |fs: &str, name: &str| match with[fs].to_str().unwrap() {
            fs if fs == remote => self.there(Path::new(&with[name])),
            // ":local,copy_links=true:/proc/1/fd"
            own => Path::new(own.strip_prefix(":local").unwrap().rsplit(':').next().unwrap()).join(&with[name]),
        };
        let in_cloud = ["fs", "dstFs"].iter().any(|key| with.get(*key).is_some_and(|fs| fs == remote.as_str()));
        let twin = self.twin.filter(|(name, _)| in_cloud && with.get("remote").is_some_and(|n| n == name)).map(|(_, text)| text);
        let sum = |kind: &str, file: &Path| sum(kind, &twin.map_or_else(|| fs::read(file).unwrap(), Vec::from));
        if let (Some(error), true) = (self.down, in_cloud) {
            return Err(error.into());
        }
        match call {
            "operations/fsinfo" => Ok(json!({
                "Name": self.alias.map_or(&*self.name, |a| a.0),
                "Root": self.alias.map_or("", |a| a.1),
                "Hashes": if self.no_sums { vec![] } else { vec![self.sums, "another kind"] },
                "Precision": if self.no_times { 3_153_600_000_000_000_000_u64 } else { 1_000_000_000 },
                "Features": {"CaseInsensitive": self.fold},
            })),
            "operations/stat" => {
                let file = at("fs", "remote");
                let opt: Value = serde_json::from_str(with["opt"].to_str().unwrap()).unwrap();
                if opt["dirsOnly"] == true {
                    return Ok(json!({"item": file.is_dir().then(|| json!({"Size": -1, "IsDir": true}))}));
                }
                assert_eq!(opt["filesOnly"], true, "rclone takes an error for a file that is not there");
                let there = fs::metadata(&file).ok().filter(|m| m.is_file() && self.finds(&with["remote"]));
                let Some(m) = there else { return Ok(json!({"item": null})) };
                let mut item = json!({"Size": twin.map_or(m.len(), |t| t.len() as u64), "ModTime": time(m.modified().unwrap())});
                if in_cloud && with["remote"] == self.document {
                    item["Size"] = json!(-1);
                } else if !(self.no_sums && in_cloud) {
                    let kind = opt["hashTypes"][0].as_str().unwrap();
                    assert!(!in_cloud || kind == self.sums, "the cloud has no {kind}");
                    item["Hashes"] = json!({kind: sum(kind, &file)});
                }
                Ok(json!({"item": item}))
            }
            "operations/hashsumfile" => {
                assert_eq!((with["download"].to_str(), in_cloud), (Some("true"), true), "else a cloud without checksums has none to say");
                let (file, kind) = (at("fs", "remote"), with["hashType"].to_str().unwrap());
                if file.is_file() {
                    Ok(json!({"hash": sum(kind, &file), "hashType": kind}))
                } else {
                    Err("object not found".into())
                }
            }
            "operations/mkdir" => fs::create_dir_all(at("fs", "remote")).map(|()| json!({})).map_err(|e| e.to_string()),
            "operations/copyfile" => {
                let (from, mut to) = (at("srcFs", "srcRemote"), at("dstFs", "dstRemote"));
                if self.symbols {
                    to = listed(&to.to_string_lossy()).into();
                }
                let config: Value = serde_json::from_str(with["_config"].to_str().unwrap()).unwrap();
                assert!(self.name != "proton" || config["IgnoreSize"].is_null(), "rclone checks what Proton Drive got");
                if let Some(error) = self.refuses {
                    return Err(error.into());
                }
                if to.is_dir() {
                    return Err("is a directory not a file".into());
                }
                if let (Ok(a), Ok(b), true) = (fs::metadata(&from), fs::metadata(&to), self.finds(&with["dstRemote"])) {
                    let len = a.len() == b.len() || config["IgnoreSize"] == true;
                    let at = self.no_times || time(a.modified().unwrap()) == time(b.modified().unwrap());
                    if len && at && config["IgnoreTimes"] != true {
                        return Ok(json!({}));
                    }
                    if config["Immutable"] == true {
                        return Err("immutable file modified".into());
                    }
                }
                copy(&from, &to);
                if self.spoils {
                    fs::write(&to, "something else").unwrap();
                    if self.name != "proton" && config["IgnoreSize"] != true {
                        fs::remove_file(&to).unwrap();
                        return Err("corrupted on transfer: sizes differ".into());
                    }
                }
                if self.swaps {
                    fs::write(&to, fs::read(&to).unwrap().into_iter().rev().collect::<Vec<u8>>()).unwrap();
                }
                if self.swaps && !self.no_times {
                    File::options().write(true).open(&to).unwrap().set_modified(fs::metadata(&from).unwrap().modified().unwrap()).unwrap();
                } else if self.no_times {
                    File::options().write(true).open(&to).unwrap().set_modified(SystemTime::now()).unwrap();
                }
                if self.misses {
                    return Err("object not found".into());
                }
                Ok(json!({}))
            }
            _ => panic!("rclone was asked for {call}"),
        }
    }
}

/// The name under which rclone lists a file (enough of it for the tests).
fn listed(name: &str) -> String {
    name.replace('\t', "\u{2409}").replace('\r', "\u{240d}").replace("‛‛", "‛").replace('‛', "‛‛")
}

/// The checksum of a text: each kind has another one.
pub fn sum(kind: &str, text: &[u8]) -> String {
    let mut sum = DefaultHasher::new();
    text.hash(&mut sum);
    if kind != "sha1" {
        kind.hash(&mut sum);
    }
    format!("{:x}", sum.finish())
}

fn copy(from: &Path, to: &Path) {
    fs::create_dir_all(to.parent().unwrap()).unwrap();
    let (text, at) = (fs::read(from).unwrap(), fs::metadata(from).unwrap().modified().unwrap());
    fs::write(to, text).unwrap();
    File::options().write(true).open(to).unwrap().set_modified(at).unwrap();
}

/// As rclone writes it on a computer that is an hour ahead: "2026-12-08T14:21:05+01:00".
fn time(at: SystemTime) -> String {
    let second = seconds(at).rem_euclid(60);
    format!("{}:{second:02}+01:00", datetime(at + Duration::from_secs(3600)).replace(' ', "T"))
}

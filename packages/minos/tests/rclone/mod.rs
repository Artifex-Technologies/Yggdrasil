//! A stand-in for the control connection of Proton Drive's mount: the calls that Minos makes, answered as rclone 1.76.1 answers them.
//! The cloud is a folder. So is the drive: it shows what the cloud had when rclone was last told to look again.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs::{self, File};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

use super::datetime;

pub type With = BTreeMap<String, OsString>;

#[derive(Default)]
pub struct Rclone {
    cloud: PathBuf,
    drive: PathBuf,
    /// What the cloud says to everything, and to uploads only.
    pub down: Option<&'static str>,
    pub refuses: Option<&'static str>,
    /// The changes that the mount still has to upload.
    pub queue: Vec<String>,
    /// How often an upload is not finished yet when it is asked for.
    pub slow: u32,
    /// Whether the cloud has no checksums, and whether it keeps something else than it was sent.
    pub no_sums: bool,
    pub spoils: bool,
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
        Rclone { cloud: cloud.into(), drive: drive.into(), ..Default::default() }
    }

    pub fn ask(&mut self, call: &str, with: &With) -> Result<Value, String> {
        let number = || with["jobid"].to_str().unwrap().parse::<usize>().unwrap();
        match call {
            "vfs/queue" => Ok(json!({"queue": self.queue.iter().map(|name| json!({"name": name, "id": 1})).collect::<Vec<_>>()})),
            "vfs/forget" => {
                // the folders first, as a program finds them on its way to the file
                let mut names: Vec<&OsString> =
                    with.iter().map(|(key, name)| if key.starts_with("file") { name } else { panic!("{key}") }).collect();
                names.sort();
                names.into_iter().for_each(|name| self.show(Path::new(name)));
                Ok(json!({"forgotten": []}))
            }
            "job/status" => Ok(self.status(number())),
            "job/stop" => {
                self.stop(number());
                Ok(json!({}))
            }
            "job/stopgroup" => {
                (0..self.jobs.len()).for_each(|i| self.stop(i));
                Ok(json!({}))
            }
            _ if with.contains_key("_async") => {
                let left = if call == "operations/copyfile" { self.slow } else { 0 };
                self.jobs.push(Job { call: call.into(), with: with.clone(), left, done: None });
                Ok(json!({"jobid": self.jobs.len() - 1}))
            }
            _ => panic!("rclone was asked for {call}"),
        }
    }

    fn show(&self, name: &Path) {
        let (from, to) = (self.cloud.join(name), self.drive.join(name));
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
        if self.jobs[i].done.is_none() && self.jobs[i].left > 0 {
            self.jobs[i].left -= 1;
            return json!({"finished": false, "success": false, "error": ""});
        }
        if self.jobs[i].done.is_none() {
            self.jobs[i].done = Some(self.answer(&self.jobs[i].call, &self.jobs[i].with));
        }
        match self.jobs[i].done.as_ref().unwrap() {
            Ok(output) => json!({"finished": true, "success": true, "error": "", "output": output}),
            Err(e) => json!({"finished": true, "success": false, "error": e, "output": {}}),
        }
    }

    fn answer(&self, call: &str, with: &With) -> Result<Value, String> {
        let at = |fs: &str, remote: &str| match with[fs].to_str().unwrap() {
            "proton:" => self.cloud.join(&with[remote]),
            // ":local,copy_links=true:/proc/1/fd"
            own => Path::new(own.rsplit(':').next().unwrap()).join(&with[remote]),
        };
        let in_cloud = ["fs", "dstFs"].iter().any(|key| with.get(*key).is_some_and(|fs| fs == "proton:"));
        if let (Some(error), true) = (self.down, in_cloud) {
            return Err(error.into());
        }
        match call {
            "operations/stat" => {
                let file = at("fs", "remote");
                let Some(m) = fs::metadata(&file).ok().filter(|m| m.is_file()) else { return Ok(json!({"item": null})) };
                let mut item = json!({"Size": m.len(), "ModTime": time(m.modified().unwrap())});
                if !(self.no_sums && in_cloud) {
                    let mut sum = DefaultHasher::new();
                    fs::read(file).unwrap().hash(&mut sum);
                    item["Hashes"] = json!({"sha1": format!("{:x}", sum.finish())});
                }
                Ok(json!({"item": item}))
            }
            "operations/list" if at("fs", "remote").is_dir() => Ok(json!({"list": []})),
            "operations/list" => Err("directory not found".into()),
            "operations/mkdir" => fs::create_dir_all(at("fs", "remote")).map(|()| json!({})).map_err(|e| e.to_string()),
            "operations/copyfile" => {
                let (from, to) = (at("srcFs", "srcRemote"), at("dstFs", "dstRemote"));
                let config: Value = serde_json::from_str(with["_config"].to_str().unwrap()).unwrap();
                if let Some(error) = self.refuses {
                    return Err(error.into());
                }
                if to.is_dir() {
                    return Err("is a directory not a file".into());
                }
                if let (Ok(a), Ok(b)) = (fs::metadata(&from), fs::metadata(&to)) {
                    if a.len() == b.len() && time(a.modified().unwrap()) == time(b.modified().unwrap()) && config["IgnoreTimes"] != true {
                        return Ok(json!({}));
                    }
                    if config["Immutable"] == true {
                        return Err("immutable file modified".into());
                    }
                }
                copy(&from, &to);
                if self.spoils {
                    fs::write(&to, "something else").unwrap();
                }
                Ok(json!({}))
            }
            _ => panic!("rclone was asked for {call}"),
        }
    }
}

fn copy(from: &Path, to: &Path) {
    fs::create_dir_all(to.parent().unwrap()).unwrap();
    let (text, at) = (fs::read(from).unwrap(), fs::metadata(from).unwrap().modified().unwrap());
    fs::write(to, text).unwrap();
    File::options().write(true).open(to).unwrap().set_modified(at).unwrap();
}

/// As rclone writes it on a computer that is an hour ahead: "2026-12-08T14:21:05+01:00".
fn time(at: SystemTime) -> String {
    let second = at.duration_since(UNIX_EPOCH).unwrap().as_secs() % 60;
    format!("{}:{second:02}+01:00", datetime(at + Duration::from_secs(3600)).replace(' ', "T"))
}

//! Which numbers the accounts of this computer ever had. userdel forgets them, and useradd gives the next account the same ones: its
//! own, and the two ranges that its containers use (/etc/subuid, /etc/subgid). Whatever the deleted account left would be the new
//! one's then: its journal, its crash dumps, its files on other drives, and those of its containers in a folder that stayed.
//!
//! The record lies in /home: a rollback leaves that as it is, and so does an install that keeps it.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{ErrorKind, Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use crate::account_number::{self, PEOPLE};

/// Its name there. Only root can read it.
pub const NAME: &str = ".account-numbers";
const HEAD: &str = "# The numbers that accounts of this computer have or had, so that no new one gets them (Yggdrasil)\n";

/// The two kinds of ranges: as the record calls them, and how the names of useradd's settings for them begin.
const KINDS: [(&str, &str); 2] = [("subuid", "SUB_UID"), ("subgid", "SUB_GID")];

/// Where useradd gives out ranges, and how long each is.
struct Limits {
    min: u32,
    max: u32,
    count: u32,
}

impl Limits {
    /// By the text of /etc/login.defs, read as shadow reads it: what is missing there, or is no number, is the usual one. Nothing where
    /// useradd gives no ranges, or counts them out by the account's number itself.
    fn of(kind: usize, login_defs: &str) -> Option<Limits> {
        let value = |name: &str| {
            let name = format!("{}_{name}", KINDS[kind].1);
            let mut lines = login_defs.lines().rev().filter_map(|line| line.trim().split_once([' ', '\t']));
            lines.find(|(word, _)| *word == name)?.1.trim_start_matches([' ', '\t', '"']).split('"').next()
        };
        let number = |name: &str, usual: u32| {
            let Some(text) = value(name) else { return usual };
            let (digits, radix) = match text.strip_prefix("0x").or(text.strip_prefix("0X")) {
                Some(rest) => (rest, 16),
                None => (text, if text.starts_with('0') { 8 } else { 10 }),
            };
            u32::from_str_radix(digits, radix).unwrap_or(usual)
        };
        let limits = Limits { min: number("MIN", 100_000), max: number("MAX", 600_100_000), count: number("COUNT", 65_536) };
        let counted_out = value("DETERMINISTIC").is_some_and(|v| v.eq_ignore_ascii_case("yes"));
        (limits.count > 0 && !counted_out).then_some(limits)
    }
}

/// A range: where it starts, and how long it is.
type Range = (u32, u32);

/// Each number with its ranges of both `KINDS`.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Ever(BTreeMap<u32, [BTreeSet<Range>; 2]>);

impl Ever {
    /// The record in `homes` (/home); nothing where there is none yet. What is not a line of it is left out.
    pub fn read(homes: &Path) -> Result<Ever, String> {
        let path = homes.join(NAME);
        let wrong = |why: &str| format!("{path:?}, which lists the account numbers used before, {why}");
        let file = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(&path);
        let mut bytes = vec![];
        match file {
            Ok(file) if !file.metadata().is_ok_and(|m| m.is_file()) => return Err(wrong("isn't a regular file")),
            Ok(mut file) => _ = file.read_to_end(&mut bytes).map_err(|e| wrong(&format!("couldn't be read ({e})")))?,
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => return Err(wrong(&format!("couldn't be read ({e})"))),
        }
        let mut ever = Ever::default();
        for line in String::from_utf8_lossy(&bytes).lines() {
            let words: Vec<&str> = line.split_whitespace().collect();
            let Some(number) = words.first().and_then(|n| n.parse().ok()) else { continue };
            let range = match words[1..] {
                [kind, start, count] => KINDS.iter().position(|(name, _)| *name == kind).zip(range(start, count)),
                _ => None,
            };
            ever.add(number, range);
        }
        Ok(ever)
    }

    fn add(&mut self, number: u32, range: Option<(usize, Range)>) {
        if PEOPLE.contains(&number) {
            let of = self.0.entry(number).or_default();
            range.into_iter().for_each(|(kind, range)| _ = of[kind].insert(range));
        }
    }

    /// The accounts that there are, by the texts of /etc/passwd, /etc/subuid and /etc/subgid.
    pub fn add_accounts(&mut self, passwd: &str, ranges: [&str; 2]) {
        let mut numbers = BTreeMap::new();
        for line in passwd.lines() {
            let mut fields = line.split(':');
            if let Some((login, number)) = fields.next().zip(fields.nth(1).and_then(|n| n.parse().ok())) {
                self.add(number, None);
                numbers.insert(login, number);
            }
        }
        for (kind, text) in ranges.into_iter().enumerate() {
            for (owner, range) in given(text) {
                // (the file may have the number in place of the name)
                if let Some(number) = numbers.get(owner).copied().or_else(|| owner.parse().ok()) {
                    self.add(number, Some((kind, range)));
                }
            }
        }
    }

    /// Accounts from before the record, by what they left: a folder in `homes` (/home), a journal or a crash dump in `var` (/var). Which
    /// ranges they had nothing says. (`account_number::next` stops where `homes` cannot be read.)
    pub fn add_traces(&mut self, homes: &Path, var: &Path) {
        account_number::owners(homes).into_iter().flatten().for_each(|(_, owner, _)| self.add(owner, None));
        let names = |dir: &Path| -> Vec<String> {
            std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect()
        };
        let journals = var.join("log/journal");
        for computer in names(&journals) {
            for name in names(&journals.join(computer)) {
                let number = name.strip_prefix("user-").and_then(|rest| rest.split(['.', '@']).next());
                number.and_then(|n| n.parse().ok()).into_iter().for_each(|n| self.add(n, None));
            }
        }
        for name in names(&var.join("lib/systemd/coredump")) {
            // core.PROGRAM.NUMBER.START.PROCESS.TIME, and the program's name can have dots too. The start's id has 32 digits
            let parts: Vec<&str> = name.split('.').collect();
            let id = |part: &str| part.len() == 32 && part.bytes().all(|b| b.is_ascii_hexdigit());
            let number = parts.iter().rposition(|part| id(part)).and_then(|i| parts.get(i.checked_sub(1)?)?.parse().ok());
            number.into_iter().for_each(|n| self.add(n, None));
        }
    }

    /// The record of it in `homes`, when that says something else.
    pub fn write(&self, homes: &Path) -> std::io::Result<()> {
        if Ever::read(homes).is_ok_and(|there| there == *self) {
            return Ok(());
        }
        let mut text = HEAD.to_string();
        for (number, ranges) in &self.0 {
            text += &format!("{number}\n");
            for ((name, _), ranges) in KINDS.iter().zip(ranges) {
                ranges.iter().for_each(|(start, count)| text += &format!("{number} {name} {start} {count}\n"));
            }
        }
        let new = homes.join(format!("{NAME}.new"));
        match std::fs::remove_file(&new) {
            Err(e) if e.kind() != ErrorKind::NotFound => return Err(e),
            _ => {}
        }
        let mut file = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&new)?;
        file.write_all(text.as_bytes()).and_then(|()| file.sync_all())?;
        std::fs::rename(new, homes.join(NAME))?;
        // (userdel takes the account out of the other files right after this)
        std::fs::File::open(homes)?.sync_all()
    }

    pub fn numbers(&self) -> impl Iterator<Item = u32> + '_ {
        self.0.keys().copied()
    }

    /// What useradd is told so that the account NUMBER gets ranges for its containers that nobody else ever had: those from before when
    /// it is there again, else the ones that its number stands for. RANGES: the texts of /etc/subuid and /etc/subgid. Nothing for one
    /// where useradd's own search comes to the same, where the numbers end, or where `Limits` has none.
    pub fn options(&self, number: u32, ranges: [&str; 2], login_defs: &str) -> Vec<String> {
        let start = |(kind, text): (usize, &str)| {
            let limits = Limits::of(kind, login_defs)?;
            let start = self.start(number, kind, text, &limits).filter(|start| *start != limits.min)?;
            Some(["-K".to_string(), format!("{}_MIN={start}", KINDS[kind].1)])
        };
        ranges.into_iter().enumerate().filter_map(start).flatten().collect()
    }

    fn start(&self, number: u32, kind: usize, text: &str, limits: &Limits) -> Option<u32> {
        let mut taken: Vec<Range> = given(text).map(|(_, range)| range).collect();
        taken.extend(self.0.iter().filter(|(n, _)| **n != number).flat_map(|(_, ranges)| &ranges[kind]));
        let end = |start: u32, count: u32| u64::from(start) + u64::from(count);
        let fits = |start: &u32| *start >= limits.min && end(*start, limits.count) <= u64::from(limits.max);
        // useradd can give it, and nobody else has or had any of it
        let good = |start: &u32| {
            let last = end(*start, limits.count);
            let apart = |(s, c): &Range| end(*s, *c) <= u64::from(*start) || last <= u64::from(*s);
            fits(start) && taken.iter().all(apart)
        };
        // (where people alone have ranges, no account with a lower number had this one from useradd, which gives the lowest that is free)
        let stands_for = |number: u32| number.checked_sub(PEOPLE.start)?.checked_mul(limits.count)?.checked_add(limits.min).filter(fits);
        // (an account can have got more by hand: the longest is the one that useradd gave)
        let mut before: Vec<Range> = self.0.get(&number).into_iter().flat_map(|ranges| ranges[kind].iter().copied()).collect();
        before.sort_by_key(|(start, count)| (std::cmp::Reverse(*count), *start));
        // accounts whose ranges nobody wrote down: those lie below as many more, by the same rule
        let others = self.0.iter().filter(|(n, ranges)| **n != number && ranges[kind].is_empty()).count() as u64;
        let highest = taken.iter().map(|(s, c)| end(*s, *c)).filter(|end| *end <= u64::from(limits.max)).max();
        let clear = highest.unwrap_or(limits.min.into()) + others * u64::from(limits.count);
        let clear = u32::try_from(clear).ok().filter(|_| others > 0).max(stands_for(number));
        before.into_iter().map(|(start, _)| start).chain(clear).chain(stands_for(number)).find(good).or_else(|| {
            let known = self.0.keys().next_back().and_then(|highest| stands_for(highest + 1));
            let ends = taken.iter().filter_map(|(s, c)| u32::try_from(end(*s, *c)).ok());
            ends.chain(known).filter(good).max()
        })
    }
}

fn range(start: &str, count: &str) -> Option<Range> {
    Some((start.parse().ok()?, count.parse().ok()?))
}

/// The ranges in the text of /etc/subuid or /etc/subgid, with whose they are.
fn given(text: &str) -> impl Iterator<Item = (&str, Range)> {
    text.lines().filter_map(|line| {
        let mut fields = line.trim().split(':');
        Some((fields.next()?, range(fields.next()?, fields.next()?)?))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::account_number::{next, tests::Homes};
    use std::os::unix::fs::{symlink, PermissionsExt};

    const PASSWD: &str = "root:x:0:0::/root:/bin/sh\na:x:1000:1000::/home/a:/bin/sh\nb:x:1001:1001::/home/b:/bin/sh\n";
    const RANGES: &str = "a:100000:65536\nb:165536:65536\n";

    fn options(ids: [u32; 2]) -> Vec<String> {
        vec!["-K".into(), format!("SUB_UID_MIN={}", ids[0]), "-K".into(), format!("SUB_GID_MIN={}", ids[1])]
    }

    /// a goes with its folder: the next one gets another number and other ranges, also after a rollback to before b.
    #[test]
    fn nothing_of_a_deleted_account_is_given_again() {
        let h = Homes::new("ever");
        let mut ever = Ever::read(&h.0).unwrap();
        assert_eq!(ever, Ever::default());
        ever.add_accounts(PASSWD, [RANGES, RANGES]);
        ever.write(&h.0).unwrap();
        let file = h.0.join(NAME);
        assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
        let ever = Ever::read(&h.0).unwrap();
        // b is deleted: the lowest free number, and its ranges, are not the next one's
        let (one, its) = (PASSWD.rsplit_once("b:").unwrap().0, "a:100000:65536\n");
        assert_eq!(next(&h.0, one, "", &ever), Ok(1002));
        assert_eq!(ever.options(1002, [its, its], ""), options([231072; 2]));
        // both are
        assert_eq!(next(&h.0, "", "", &ever), Ok(1002));
        assert_eq!(ever.options(1002, ["", ""], ""), options([231072; 2]));
        // b is there again with its folder, and a, where useradd finds its range itself
        assert_eq!(ever.options(1001, [its, its], ""), options([165536; 2]));
        assert_eq!(ever.options(1000, ["", ""], ""), [""; 0]);
        // what was a's is somebody else's by now: above all
        assert_eq!(ever.options(1000, ["c:100000:65536\n", ""], ""), ["-K", "SUB_UID_MIN=231072"]);
    }

    /// Ranges that were not given in order: those of somebody else are kept clear of, in the file and in the record.
    #[test]
    fn ranges_in_any_order() {
        let mut ever = Ever::default();
        ever.add_accounts("a:x:1000:1::/:\nc:x:1002:1::/:\n1004:x:1003:1::/:\n", ["c:100000:65536\n1005:400000:65536\n", "a:231000:100\n"]);
        assert_eq!(ever.numbers().collect::<Vec<_>>(), [1000, 1002, 1003, 1005]);
        // (two have no uids in it and three no gids: as many more above 465536 and 231100, where the number does not stand for more)
        assert_eq!(ever.options(1006, ["", ""], ""), options([596608, 493216]));
        assert_eq!(ever.options(1004, ["", ""], ""), options([596608, 427708]));
        assert_eq!(ever.options(1002, ["", ""], ""), ["-K", "SUB_GID_MIN=362172"]);
        // what lies past the end, or reaches over it, is in nobody's way
        assert_eq!(ever.options(30000, ["z:600034464:65536\n", "z:4294967295:4294967295\n"], ""), options([493216, 427708]));
        // nothing is free: nothing is said, and useradd finds that out itself
        assert_eq!(ever.options(30000, ["", "z:1:600099999\n"], ""), ["-K", "SUB_UID_MIN=596608"]);
        ever.add(59999, None);
        // (the last number was given: the lowest one that nobody had)
        assert_eq!(next(&Homes::new("last").0, "", "", &ever), Ok(1001));
        assert_eq!(ever.options(40000, ["", ""], ""), options([662144, 493244]));
    }

    /// Ranges that were added by hand: useradd is never told one that it cannot give, and one far up does not end the search.
    #[test]
    fn ranges_that_were_added_by_hand() {
        let passwd = "a:x:1000:1::/:\nb:x:1001:1::/:\n";
        let mut ever = Ever::default();
        ever.add_accounts(passwd, ["b:1000000000:65536\n", "a:100000:65536\nb:2000:1\nb:165536:65536\nb:400000:10\n"]);
        assert_eq!(ever.options(1001, ["", ""], ""), options([165536; 2]));
        ever.add_accounts(passwd, ["b:10000:65536\n", ""]);
        assert_eq!(ever.options(1001, ["", ""], ""), options([165536; 2]));
        // (the longest is the one that its containers used)
        ever.add_accounts("c:x:1002:1::/:\n", ["c:300000:10\nc:500000:65536\n"; 2]);
        assert_eq!(ever.options(1002, ["", ""], ""), options([500000; 2]));
        let files = "a:100000:65536\na:200000:65536\ncontainers:2147483647:2147483648\n";
        let mut ever = Ever::default();
        ever.add_accounts("a:x:1000:1::/:\nb:x:1001:1::/:\n", [&format!("{files}b:265536:65536\n"), files]);
        assert_eq!(ever.options(1002, [files, files], ""), options([331072; 2]));
    }

    /// Nobody wrote down which ranges b (1001) had. A service took the one that its number stands for, or a has more by hand.
    #[test]
    fn unknown_ranges_are_kept_clear_of_too() {
        for (more, start) in [("dockremap:165536:65536\n", 296608), ("a:200000:65536\n", 331072)] {
            let files = format!("a:100000:65536\n{more}");
            let mut ever = Ever::default();
            ever.add_accounts("a:x:1000:1::/:\n", [&files, &files]);
            ever.add(1001, None);
            assert_eq!(ever.options(1002, [&files, &files], ""), options([start; 2]));
        }
        // where b is the only one that nothing is known of, it gets the range that its number stands for, as it had most likely
        let mut ever = Ever::default();
        ever.add_accounts("c:x:1002:1::/:\n", ["c:231072:65536\n"; 2]);
        ever.add(1001, None);
        assert_eq!(ever.options(1001, [""; 2], ""), options([165536; 2]));
        // a folder in /home is such a trace (a user's own number may be none of a person)
        let (h, me) = (Homes::new("folder"), unsafe { libc::geteuid() });
        std::fs::create_dir(h.0.join("b")).unwrap();
        let mut ever = Ever::default();
        ever.add_traces(&h.0, &h.0);
        assert_eq!(ever.numbers().collect::<Vec<_>>(), if PEOPLE.contains(&me) { vec![me] } else { vec![] });
    }

    /// The computer's own settings of useradd hold.
    #[test]
    fn useradd_s_settings() {
        let mut ever = Ever::default();
        ever.add_accounts("a:x:1000:1::/:\nb:x:1050:1::/:\n", [RANGES, RANGES]);
        let defs = "# SUB_UID_MAX 1\nSUB_UID_MAX 1\n SUB_UID_MAX\t 524287\nSUB_GID_MIN 1000000\nSUB_GID_COUNT \"1000\"\nUID_MIN 5\n";
        assert_eq!(ever.options(1051, [RANGES, RANGES], defs), options([231072, 1051000]));
        for (defs, uids) in
            [("SUB_UID_COUNT 65536 # each", 3442336), ("SUB_UID_MIN \"0x30d40\" # low", 3542336), ("SUB_UID_MIN 0606500\n", 3542336)]
        {
            assert_eq!(ever.options(1051, [RANGES, RANGES], defs), options([uids, 3442336]), "{defs}");
        }
        for no in ["SUB_UID_COUNT 0", "SUB_UID_DETERMINISTIC \"yes\" # so", "SUB_UID_MAX 200000"] {
            assert_eq!(ever.options(1051, [RANGES, RANGES], no), ["-K", "SUB_GID_MIN=3442336"], "{no}");
        }
    }

    #[test]
    fn accounts_from_before_the_record_are_known_by_what_they_left() {
        let h = Homes::new("traces");
        let id = "0123456789abcdef0123456789abcdef";
        let (journal, dumps) = (h.0.join("log/journal").join(id), h.0.join("lib/systemd/coredump"));
        for (dir, names) in [
            (
                &journal,
                vec![
                    "system.journal".to_string(),
                    "user-1002.journal".into(),
                    format!("user-1003@{id}-1-2.journal"),
                    "user-5.journal".into(),
                ],
            ),
            (
                &dumps,
                vec![
                    format!("core.a.1000.b.1005.{id}.77.1700000000.zst"),
                    format!("core.x.0.{id}.1.2.zst"),
                    format!("{id}.x"),
                    "odd".into(),
                ],
            ),
        ] {
            std::fs::create_dir_all(dir).unwrap();
            names.iter().for_each(|name| std::fs::write(dir.join(name), "").unwrap());
        }
        let mut ever = Ever::default();
        ever.add_traces(&h.0.join("none"), &h.0.join("none"));
        assert_eq!(ever, Ever::default());
        ever.add_traces(&h.0.join("none"), &h.0);
        assert_eq!(ever.numbers().collect::<Vec<_>>(), [1002, 1003, 1005]);
        assert_eq!(next(&h.0.join("none"), "", "", &ever), Ok(1006));
    }

    /// Lines that are none are left out; a record that is something else than a file is not passed over.
    #[test]
    fn a_damaged_record() {
        let h = Homes::new("damaged");
        let file = h.0.join(NAME);
        std::fs::write(&file, b"# x\n1001 subuid 5\n\xff\n1002 other 1 2\n1003 subgid 300000 65536\n99999999999\n70000\n-1\n10").unwrap();
        let ever = Ever::read(&h.0).unwrap();
        assert_eq!(ever.numbers().collect::<Vec<_>>(), [1001, 1002, 1003]);
        assert_eq!(ever.options(1003, ["", ""], ""), options([296608, 300000]));
        std::fs::remove_file(&file).unwrap();
        symlink("/etc/passwd", &file).unwrap();
        assert!(Ever::read(&h.0).unwrap_err().contains("couldn't be read"));
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir(&file).unwrap();
        assert!(Ever::read(&h.0).unwrap_err().ends_with("isn't a regular file"));
        assert!(ever.write(&h.0).is_err());
    }
}

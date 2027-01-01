//! The number of a new account, for the installer and Settings' account helper. Linux keeps the owner of a file as a number, and
//! useradd only looks at the accounts that there are. So a folder in /home whose account is gone (a /home that was kept for a new
//! install, an account deleted without its folder, a rollback to before an account was made) would belong to whoever gets its
//! number next. Here a number that anything in /home has is taken, and one that an account ever had (`account_record`).

use std::collections::BTreeSet;
use std::io::ErrorKind;
use std::ops::Range;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use crate::account_record::{self, Ever};

/// People's numbers (login.defs starts there too). Settings shows and changes the accounts in this range.
pub const PEOPLE: Range<u32> = 1000..60000;

/// What is there already as a new account's folder.
#[derive(Debug, PartialEq, Clone, Copy)]
pub enum Before {
    /// of this number, which no account or group has: with it the folder is the account's own again
    Own(u32),
    /// of this number, which the new account cannot have
    Other(u32),
    /// it may lead anywhere, so nothing follows it here
    Link,
}

/// The numbers in one field of /etc/passwd or /etc/group.
fn field(text: &str, n: usize) -> impl Iterator<Item = u32> + '_ {
    text.lines().filter_map(move |l| l.split(':').nth(n)?.parse().ok())
}

/// Every number of an account or a group: the accounts' own, the groups that they start in, and the groups.
fn given(passwd: &str, group: &str) -> BTreeSet<u32> {
    field(passwd, 2).chain(field(passwd, 3)).chain(field(group, 2)).collect()
}

/// What `homes` (/home) has as `login`'s folder; `passwd` and `group` are the texts of the two files.
pub fn before(homes: &Path, login: &str, passwd: &str, group: &str) -> Result<Option<Before>, String> {
    let path = homes.join(login);
    let found = match std::fs::symlink_metadata(&path) {
        Ok(found) => found,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(unread(&path, &e)),
    };
    let number = found.uid();
    Ok(Some(if found.file_type().is_symlink() {
        Before::Link
    } else if PEOPLE.contains(&number) && !given(passwd, group).contains(&number) {
        Before::Own(number)
    } else {
        Before::Other(number)
    }))
}

/// A number that no account, no group and nothing directly in `homes` has, and that no account `ever` had. Counted up from the highest
/// one, as useradd does: a number in between may have been somebody's whose files are still on another drive.
pub fn next(homes: &Path, passwd: &str, group: &str, ever: &Ever) -> Result<u32, String> {
    let mut taken = given(passwd, group);
    taken.extend(ever.numbers());
    let mut people: BTreeSet<u32> = field(passwd, 2).chain(ever.numbers()).collect();
    for (_, owner, its_group) in owners(homes)? {
        taken.extend([owner, its_group]);
        people.insert(owner);
    }
    let after = people.range(PEOPLE).next_back().map_or(PEOPLE.start, |n| n + 1);
    (after..PEOPLE.end).chain(PEOPLE).find(|n| !taken.contains(n)).ok_or_else(|| "no account number is free".to_string())
}

/// Whether `homes` has something of a person who has no account.
pub fn left_behind(homes: &Path, passwd: &str) -> Result<bool, String> {
    let accounts: BTreeSet<u32> = field(passwd, 2).collect();
    Ok(owners(homes)?.iter().any(|(_, owner, _)| PEOPLE.contains(owner) && !accounts.contains(owner)))
}

/// Something else in `homes` than `login`'s folder that belongs to the same number: accounts that had it one after the other left both,
/// or one person did.
pub fn shared(homes: &Path, login: &str, number: u32) -> Result<Option<PathBuf>, String> {
    let own = homes.join(login);
    Ok(owners(homes)?.into_iter().find(|(path, owner, _)| *owner == number && *path != own).map(|(path, ..)| path))
}

/// Everything directly in `homes` with its owner and its group; of a link its own, not those of what it leads to. Without the record,
/// which is nobody's folder.
pub(crate) fn owners(homes: &Path) -> Result<Vec<(PathBuf, u32, u32)>, String> {
    let entries = match std::fs::read_dir(homes) {
        Ok(entries) => entries,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(vec![]),
        Err(e) => return Err(unread(homes, &e)),
    };
    let mut out = vec![];
    for entry in entries {
        let entry = entry.map_err(|e| unread(homes, &e))?;
        if entry.file_name().as_encoded_bytes().starts_with(account_record::NAME.as_bytes()) {
            continue;
        }
        let path = entry.path();
        match std::fs::symlink_metadata(&path) {
            Ok(m) => out.push((path, m.uid(), m.gid())),
            // (it went away in between)
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            // (root may not look into what a user has mounted for themselves)
            Err(e) => return Err(unread(&path, &e) + ". If someone mounted a drive there, unmount it first"),
        }
    }
    Ok(out)
}

fn unread(path: &Path, e: &std::io::Error) -> String {
    format!("Couldn't read {path:?} ({e}), so it isn't certain which account numbers are free")
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::os::unix::fs::{lchown, symlink};

    pub(crate) struct Homes(pub std::path::PathBuf);

    impl Homes {
        pub fn new(name: &str) -> Homes {
            let d = std::env::temp_dir().join(format!("account-number-{}-{name}", std::process::id()));
            _ = std::fs::remove_dir_all(&d);
            std::fs::create_dir_all(&d).unwrap();
            Homes(d)
        }
        fn folder(&self, name: &str) -> u32 {
            std::fs::create_dir(self.0.join(name)).unwrap();
            std::fs::metadata(self.0.join(name)).unwrap().uid()
        }
    }

    impl Drop for Homes {
        fn drop(&mut self) {
            _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// Without a record.
    fn next(homes: &Path, passwd: &str, group: &str) -> Result<u32, String> {
        super::next(homes, passwd, group, &Ever::default())
    }

    const ROOT: &str = "root:x:0:0::/root:/bin/bash\n";

    /// One above the highest account, as useradd has it; never a group's number, and never that of an account's first group.
    #[test]
    fn without_folders_it_is_useradd_s_own_choice() {
        let h = Homes::new("plain");
        let gone = h.0.join("nothing-there");
        for homes in [&h.0, &gone] {
            assert_eq!(next(homes, ROOT, "root:x:0:\n"), Ok(1000));
            let passwd = format!("{ROOT}a:x:1000:1000::/home/a:/bin/sh\nc:x:1002:1005::/home/c:/bin/sh\nnobody:x:65534:65534::/:/bin/sh\n");
            assert_eq!(next(homes, &passwd, "a:x:1000:\n"), Ok(1003));
            assert_eq!(next(homes, &passwd, "plug:x:1003:\nmore:x:1004:\n"), Ok(1006));
            // the last number is somebody's: the first free one
            assert_eq!(next(homes, &format!("{passwd}z:x:59999:59999::/:/bin/sh\n"), ""), Ok(1001));
        }
        let full: String = PEOPLE.map(|n| format!("u{n}:x:{n}:{n}::/:/bin/sh\n")).collect();
        assert_eq!(next(&h.0, &full, ""), Err("no account number is free".into()));
    }

    /// A folder whose account is gone keeps its number for itself: after a deletion, on a kept /home, after a rollback. With
    /// made-up owners where that may be done (root, as in CI), else with the number of whoever runs the test.
    #[test]
    fn a_number_that_something_in_home_has_is_taken() {
        let h = Homes::new("owned");
        let mine = h.folder("ada");
        // (root in a namespace of its own may have no other numbers to give)
        if mine == 0 && lchown(h.0.join("ada"), Some(1000), Some(1000)).is_ok() {
            let own = |name: &str, uid, gid| lchown(h.0.join(name), Some(uid), Some(gid)).unwrap();
            assert_eq!(next(&h.0, ROOT, ""), Ok(1001));
            // a file counts as a folder does, a group as an account does, and a link by what it is itself
            std::fs::write(h.0.join("list"), "").unwrap();
            own("list", 1004, 1005);
            symlink("/", h.0.join("way")).unwrap();
            own("way", 1006, 0);
            assert_eq!(next(&h.0, ROOT, ""), Ok(1007));
            own("way", 0, 0);
            assert_eq!(next(&h.0, ROOT, ""), Ok(1006));
            assert_eq!(before(&h.0, "ada", ROOT, ""), Ok(Some(Before::Own(1000))));
            assert_eq!(shared(&h.0, "ada", 1000), Ok(None));
        } else if PEOPLE.contains(&mine) {
            assert!(next(&h.0, ROOT, "").unwrap() > mine);
            assert_eq!(before(&h.0, "ada", ROOT, ""), Ok(Some(Before::Own(mine))));
            assert_eq!(left_behind(&h.0, ROOT), Ok(true));
            assert_eq!(shared(&h.0, "ada", mine), Ok(None));
            h.folder("bob");
            assert_eq!(shared(&h.0, "ada", mine), Ok(Some(h.0.join("bob"))));
            let passwd = format!("{ROOT}bob:x:{mine}:{mine}::/home/bob:/bin/sh\n");
            assert_eq!(before(&h.0, "ada", &passwd, ""), Ok(Some(Before::Other(mine))));
            assert_eq!(left_behind(&h.0, &passwd), Ok(false));
            assert_eq!(before(&h.0, "ada", ROOT, &format!("plug:x:{mine}:\n")), Ok(Some(Before::Other(mine))));
        }
        symlink("ada", h.0.join("eve")).unwrap();
        assert_eq!(before(&h.0, "eve", ROOT, ""), Ok(Some(Before::Link)));
        assert_eq!(before(&h.0, "new", ROOT, ""), Ok(None));
    }

    /// What cannot be read may be anybody's: no number then.
    #[test]
    fn a_home_that_cannot_be_read_gives_no_number() {
        let h = Homes::new("unread");
        std::fs::write(h.0.join("file"), "").unwrap();
        let said = next(&h.0.join("file"), ROOT, "").unwrap_err();
        assert!(said.contains("Couldn't read") && said.ends_with("it isn't certain which account numbers are free"), "{said}");
        assert!(before(&h.0.join("file"), "ada", ROOT, "").is_err());
    }
}

use super::*;
use std::os::unix::fs::PermissionsExt;

/// A folder of the test's own under the system's temporary folder (removed when dropped); never the real home.
struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Scratch {
        let d = std::env::temp_dir().join(format!("ygg-tags-test-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        Scratch(d)
    }
    fn file(&self, name: &str) -> PathBuf {
        let p = self.0.join(name);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, name).unwrap();
        p
    }
    fn tags(&self) -> Tags {
        Tags::at(self.0.join("store"))
    }
    fn fallback(&self) -> Tags {
        Tags::fallback_only(self.0.join("store"))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Whether the temporary folder's disk takes `user.` attributes (tmpfs does since Linux 6.6); the tests of the attribute itself
/// pass with a note where it does not, and the fallback's tests run everywhere.
fn attributes_here(d: &Scratch) -> bool {
    let p = d.file("probe");
    match xattr::set(&p, "user.probe", b"1") {
        Ok(()) => true,
        Err(e) => {
            eprintln!("no user extended attributes in {}: {e}; skipped", d.0.display());
            false
        }
    }
}

fn names(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

#[test]
fn values_are_split_at_commas_and_names_cleaned() {
    assert_eq!(parse(b"Red,Work"), names(&["Red", "Work"]));
    assert_eq!(parse(b" Red , Work,,red, \n"), names(&["Red", "Work"]), "spaces, empty names and repeats in either case go");
    assert_eq!(parse(b""), Vec::<String>::new());
    assert_eq!(format(&names(&["Red", "Work"])), "Red,Work");
    assert_eq!(clean(" a,b\tc "), Some("abc".into()));
    assert_eq!(clean(" , "), None);
    assert_eq!(clean(&"x".repeat(100)).unwrap().chars().count(), NAME_CHARS);
    let many: Vec<String> = (0..50).map(|n| format!("t{n}")).collect();
    assert_eq!(parse(format(&many).as_bytes()).len(), MAX_TAGS);
}

/// The attribute holds exactly what `getfattr -n user.xdg.tags` shows: the names joined by commas.
#[test]
fn a_tag_set_reads_back_from_the_attribute() {
    let d = Scratch::new("attr");
    if !attributes_here(&d) {
        return;
    }
    let t = d.tags();
    let p = d.file("plan.md");
    assert_eq!(t.set(&p, &names(&["red", "Work", "work"])).unwrap(), Where::Attribute);
    assert_eq!(xattr::get(&p, ATTR).unwrap().unwrap(), b"Red,Work", "a colour's tag in its own spelling, a repeat dropped");
    assert_eq!(t.get(&p).unwrap(), names(&["Red", "Work"]));
    assert_eq!(t.location(&p).unwrap(), Where::Attribute);
    // and as the attr package's getfattr prints it, where that is installed
    if let Ok(out) = std::process::Command::new("getfattr").args(["--only-values", "-n", ATTR]).arg(&p).output() {
        if out.status.success() {
            assert_eq!(out.stdout, b"Red,Work");
        }
    }
    assert!(!t.dir().join(store::FALLBACK).exists(), "nothing in the fallback store");
    assert_eq!(t.registry().find("work").map(|x| x.colour), Some(None), "a new name is an own tag without a colour");

    // a value another program wrote is read the same way
    xattr::set(&p, ATTR, b"Plans, Work,,plans").unwrap();
    assert_eq!(t.get(&p).unwrap(), names(&["Plans", "Work"]));
    t.add(&p, "Blue").unwrap();
    t.remove(&p, "plans").unwrap();
    assert_eq!(xattr::get(&p, ATTR).unwrap().unwrap(), b"Work,Blue");
    t.set(&p, &[]).unwrap();
    assert_eq!(xattr::get(&p, ATTR).unwrap(), None, "no tags: no attribute");
    assert!(t.get(&p).unwrap().is_empty());
}

#[test]
fn an_ordinary_copy_loses_the_attribute_and_copy_puts_it_back() {
    let d = Scratch::new("copy");
    if !attributes_here(&d) {
        return;
    }
    let t = d.tags();
    let a = d.file("a.txt");
    t.set(&a, &names(&["Green"])).unwrap();
    let b = d.0.join("b.txt");
    fs::copy(&a, &b).unwrap();
    assert_eq!(xattr::get(&b, ATTR).unwrap(), None, "std's copy does not carry it");
    t.copy(&a, &b).unwrap();
    assert_eq!(t.get(&b).unwrap(), names(&["Green"]));
    // a rename keeps it by itself, and moved has nothing to do
    let c = d.0.join("c.txt");
    fs::rename(&b, &c).unwrap();
    t.moved(&b, &c).unwrap();
    assert_eq!(t.get(&c).unwrap(), names(&["Green"]));
}

#[test]
fn carry_copies_every_user_attribute() {
    let d = Scratch::new("carry");
    if !attributes_here(&d) {
        return;
    }
    let a = d.file("a.txt");
    xattr::set(&a, ATTR, b"Red").unwrap();
    xattr::set(&a, "user.other", b"\x00\x01kept").unwrap();
    let b = d.file("b.txt");
    xattr::carry(&a, &b).unwrap();
    assert_eq!(xattr::get(&b, ATTR).unwrap().unwrap(), b"Red");
    assert_eq!(xattr::get(&b, "user.other").unwrap().unwrap(), b"\x00\x01kept");
}

/// A disk without extended attributes (forced: `fallback_only`, as FAT and exFAT are): the tags go in the fallback store, by the
/// file's full path, and follow a move, a folder's move, a copy and a delete.
#[test]
fn the_fallback_store_keeps_tags_where_the_disk_cannot() {
    let d = Scratch::new("fallback");
    let t = d.fallback();
    let a = d.file("stick/a.txt");
    assert_eq!(t.set(&a, &names(&["Red", "Trip"])).unwrap(), Where::Fallback);
    assert_eq!(t.location(&a).unwrap(), Where::Fallback);
    assert_eq!(t.get(&a).unwrap(), names(&["Red", "Trip"]));
    if xattr::set(&d.file("probe"), "user.probe", b"1").is_ok() {
        assert_eq!(xattr::get(&a, ATTR).unwrap(), None, "nothing on the file itself");
    }
    let kept = fs::read_to_string(t.dir().join(store::FALLBACK)).unwrap();
    assert!(kept.contains(&fs::canonicalize(&a).unwrap().display().to_string()) && kept.contains("Trip"), "{kept}");
    assert_eq!(fs::metadata(t.dir()).unwrap().permissions().mode() & 0o777, 0o700);
    assert_eq!(fs::metadata(t.dir().join(store::FALLBACK)).unwrap().permissions().mode() & 0o777, 0o600);

    t.add(&a, "trip").unwrap();
    t.add(&a, "Blue").unwrap();
    t.remove(&a, "red").unwrap();
    assert_eq!(t.get(&a).unwrap(), names(&["Trip", "Blue"]));

    // a file moved
    let b = d.0.join("stick/b.txt");
    fs::rename(&a, &b).unwrap();
    t.moved(&a, &b).unwrap();
    assert!(t.get(&a).unwrap().is_empty() && t.get(&b).unwrap() == names(&["Trip", "Blue"]));
    // its folder moved: what is under it follows
    let (old, new) = (d.0.join("stick"), d.0.join("moved"));
    fs::rename(&old, &new).unwrap();
    t.moved(&old, &new).unwrap();
    let b = new.join("b.txt");
    assert_eq!(t.get(&b).unwrap(), names(&["Trip", "Blue"]));
    // copied
    let c = d.file("moved/c.txt");
    t.copy(&b, &c).unwrap();
    assert_eq!(t.get(&c).unwrap(), names(&["Trip", "Blue"]));
    assert_eq!(t.fallback_files().len(), 2);
    // deleted
    fs::remove_file(&c).unwrap();
    t.forget(&c).unwrap();
    fs::remove_dir_all(&new).unwrap();
    t.forget(&new).unwrap();
    assert!(t.fallback_files().is_empty());
    // a name that only starts like a folder's is not under it
    let x = d.file("move/x.txt");
    t.set(&x, &names(&["Red"])).unwrap();
    t.forget(&d.0.join("mov")).unwrap();
    assert_eq!(t.get(&x).unwrap(), names(&["Red"]));
}

/// From a disk without attributes to one with them (a file off a memory stick into the home folder): the tags go on the file.
#[test]
fn tags_move_from_the_fallback_store_onto_the_attribute() {
    let d = Scratch::new("onto");
    if !attributes_here(&d) {
        return;
    }
    let a = d.file("a.txt");
    d.fallback().set(&a, &names(&["Purple"])).unwrap();
    let b = d.0.join("b.txt");
    fs::rename(&a, &b).unwrap();
    let t = d.tags();
    t.moved(&a, &b).unwrap();
    assert_eq!(xattr::get(&b, ATTR).unwrap().unwrap(), b"Purple");
    assert!(t.fallback_files().is_empty());
}

#[test]
fn colours_and_names_are_kept_and_renamed() {
    let d = Scratch::new("registry");
    let t = d.tags();
    let reg = t.registry();
    assert_eq!(reg.tags.len(), 7);
    assert_eq!(reg.tags.iter().map(|x| x.colour.unwrap()).collect::<Vec<_>>(), Colour::ALL);
    assert_eq!(reg.colour("red"), Some(Colour::Red));
    assert_eq!(reg.tags.last().unwrap().name, "Gray", "as the other texts spell it");
    assert!(!t.dir().exists(), "reading makes no file");

    assert_eq!(t.create("Work", Some(Colour::Blue)).unwrap(), "Work");
    assert_eq!(t.create("work", None).unwrap(), "Work", "a known name keeps its spelling");
    t.set_colour("Work", Some(Colour::Green)).unwrap();
    assert_eq!(t.registry().colour("WORK"), Some(Colour::Green));

    // a colour's tag renamed: the files given and the fallback store follow, the colour stays
    let on_attr = d.file("a.txt");
    let attrs = attributes_here(&d);
    if attrs {
        t.set(&on_attr, &names(&["Red", "Work"])).unwrap();
    }
    let fb = d.file("b.txt");
    d.fallback().set(&fb, &names(&["Red"])).unwrap();
    assert_eq!(t.rename("red", "Urgent", std::slice::from_ref(&on_attr)).unwrap(), "Urgent");
    let reg = t.registry();
    assert_eq!(reg.colour("Urgent"), Some(Colour::Red));
    assert!(reg.find("Red").is_none());
    assert_eq!(reg.tags[0].name, "Urgent", "in its place");
    if attrs {
        assert_eq!(t.get(&on_attr).unwrap(), names(&["Urgent", "Work"]));
    }
    assert_eq!(d.fallback().get(&fb).unwrap(), names(&["Urgent"]));
    // renamed into another known tag: the two become one
    t.rename("Urgent", "work", std::slice::from_ref(&on_attr)).unwrap();
    assert_eq!(t.registry().find("Work").unwrap().colour, Some(Colour::Green));
    if attrs {
        assert_eq!(t.get(&on_attr).unwrap(), names(&["Work"]));
    }

    t.delete("Work", std::slice::from_ref(&on_attr)).unwrap();
    assert!(t.registry().find("Work").is_none());
    assert!(t.get(&on_attr).unwrap().is_empty() && d.fallback().get(&fb).unwrap().is_empty());
    assert_eq!(fs::metadata(t.dir().join(store::REGISTRY)).unwrap().permissions().mode() & 0o777, 0o600);
}

#[test]
fn a_menu_offers_the_known_tags_and_other_programs_ones() {
    let reg = Registry { tags: store::default_tags() };
    let all = reg.with(["blue", "Holiday"]);
    assert_eq!(all.len(), 8);
    assert_eq!(all[7], Tag { name: "Holiday".into(), colour: None });
}

/// Two programs (here two threads, each with its own lock file handle) adding tags to the same file at once: every tag lands.
#[test]
fn changes_at_the_same_time_are_all_kept() {
    let d = Scratch::new("lock");
    for t in [d.tags(), d.fallback()] {
        let p = d.file("shared.txt");
        let _ = t.set(&p, &[]);
        let threads: Vec<_> = (0..2)
            .map(|n| {
                let (t, p) = (t.clone(), p.clone());
                std::thread::spawn(move || {
                    for i in 0..10 {
                        t.add(&p, &format!("t{n}-{i}")).unwrap();
                    }
                })
            })
            .collect();
        for th in threads {
            th.join().unwrap();
        }
        assert_eq!(t.get(&p).unwrap().len(), 20);
    }
}

#[test]
fn a_broken_file_is_set_aside_not_lost() {
    let d = Scratch::new("broken");
    let t = d.fallback();
    fs::create_dir_all(t.dir()).unwrap();
    fs::write(t.dir().join(store::REGISTRY), "not json").unwrap();
    fs::write(t.dir().join(store::FALLBACK), "{").unwrap();
    assert_eq!(t.registry().tags.len(), 7, "read as the defaults");
    let p = d.file("a.txt");
    t.set(&p, &names(&["Red"])).unwrap();
    assert_eq!(fs::read_to_string(t.dir().join("tags.json.broken")).unwrap(), "not json");
    assert_eq!(fs::read_to_string(t.dir().join("fallback.json.broken")).unwrap(), "{");
    assert_eq!(t.get(&p).unwrap(), names(&["Red"]));
}

#[test]
fn a_missing_file_is_not_tagged() {
    let d = Scratch::new("missing");
    for t in [d.tags(), d.fallback()] {
        assert_eq!(t.set(&d.0.join("nope"), &names(&["Red"])).unwrap_err().kind(), io::ErrorKind::NotFound);
    }
}

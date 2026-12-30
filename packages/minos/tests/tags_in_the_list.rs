//! Tags on drives that cannot hold them (FAT, exFAT) are kept in one list by the files' paths: they have to follow every copy and
//! move there. Such a drive cannot be mounted without root, so the list stands in for one here: what a file has on itself is taken
//! off, and set in the list. A program of its own, because where the list is can be said only once.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use minos_core::fileops::{self, Decision, Progress};
use minos_core::{flush, tagged, trash};
use yggdrasil_tags::Tags;

fn listed(store: &Tags) -> Vec<(PathBuf, String)> {
    store.fallback_files().into_iter().map(|(p, t)| (p, t.join(","))).collect()
}

fn bring(srcs: &[PathBuf], dest: &Path, mv: bool) {
    let out = fileops::transfer(srcs, dest, mv, &mut |_, _| Some(Decision::Replace), &Progress::default(), Arc::new(flush::Drives));
    assert!(out.stats.errors.is_empty(), "{:?}", out.stats.errors);
}

#[test]
fn tags_in_the_list_follow_renames_moves_and_the_trash() {
    let d = std::env::temp_dir().join(format!("minos-tags-list-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(d.join("a/deep")).unwrap();
    std::fs::create_dir_all(d.join("b")).unwrap();
    let d = d.canonicalize().unwrap();
    // every drive is taken for one that holds no tags
    let store = Tags::fallback_only(d.join("tags"));
    tagged::keep_in(store.clone());
    for (file, tags) in [("a/plan.txt", "Red"), ("a/deep/bill.txt", "Work")] {
        std::fs::write(d.join(file), file).unwrap();
        store.set(&d.join(file), &[tags.to_string()]).unwrap();
    }
    std::fs::write(d.join("a/bare.txt"), "no tags").unwrap();

    let new = fileops::rename(&d.join("a/plan.txt"), "Plan.txt").unwrap();
    assert_eq!(listed(&store), [(d.join("a/Plan.txt"), "Red".into()), (d.join("a/deep/bill.txt"), "Work".into())]);

    // a file, then a whole folder in one step
    bring(&[new], &d.join("b"), true);
    bring(&[d.join("a/deep")], &d.join("b"), true);
    assert_eq!(listed(&store), [(d.join("b/Plan.txt"), "Red".into()), (d.join("b/deep/bill.txt"), "Work".into())]);

    // what is put over a file does not get the tags of that one
    std::fs::rename(d.join("a/bare.txt"), d.join("a/Plan.txt")).unwrap();
    bring(&[d.join("a/Plan.txt")], &d.join("b"), true);
    assert_eq!(std::fs::read_to_string(d.join("b/Plan.txt")).unwrap(), "no tags");
    assert_eq!(listed(&store), [(d.join("b/deep/bill.txt"), "Work".into())]);

    // into the trash and out of it
    let gone = trash::to_trash(&[d.join("b/deep")], &d.join("bin"));
    assert_eq!((gone.items.len(), gone.failed.len()), (1, 0), "{:?}", gone.failed);
    assert_eq!(listed(&store), [(d.join("bin/files/deep/bill.txt"), "Work".into())]);
    std::fs::remove_dir_all(&d).unwrap();
}

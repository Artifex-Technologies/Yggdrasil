//! The command bar above the list (the third row of the window's top, as in the Files app): which commands apply to what is
//! selected and where, what their buttons are called, and their keyboard shortcuts (shown in each button's tooltip).

/// A command on the bar's left side.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Command {
    NewFolder,
    NewFile,
    Cut,
    Copy,
    Paste,
    Rename,
    Share,
    Delete,
    /// In the trash only: put the selection back where it was.
    Restore,
    Properties,
}

/// What the commands depend on.
#[derive(Clone, Copy, Debug, Default)]
pub struct Facts {
    /// How many items are selected.
    pub selected: usize,
    /// Minos holds files to paste (its own copy or cut, or another program's files taken from the clipboard).
    pub clipboard: bool,
    /// The folder is one Minos makes up (This PC, a disk's partitions): nothing in it is a file.
    pub virtual_folder: bool,
    /// The folder is inside an archive (read-only here).
    pub in_archive: bool,
    /// The folder is the trash: nothing is made in it (the New button gives way to the trash's Empty button).
    pub in_trash: bool,
    /// The folder is a trash or a folder opened from it: Cut, Paste and Rename are not there, and Delete is for good.
    pub inside_trash: bool,
}

/// Why Share is greyed: no program on the system shares files (the share picker that exists asks which screen to share).
pub const SHARE_UNAVAILABLE: &str = "Can't share: no file sharing service is installed";

/// Whether a command can be used now.
pub fn enabled(c: Command, f: &Facts) -> bool {
    let files = !f.virtual_folder;
    let writable = files && !f.in_archive;
    match c {
        Command::NewFolder | Command::NewFile => writable && !f.in_trash,
        // cut, rename and delete change the folder; copying out of an archive extracts, so Copy works there too
        Command::Cut => writable && !f.inside_trash && f.selected > 0,
        Command::Delete => writable && f.selected > 0,
        Command::Copy => files && f.selected > 0,
        Command::Paste => writable && !f.inside_trash && f.clipboard,
        Command::Rename => writable && !f.inside_trash && f.selected > 0,
        Command::Share => false,
        // only in the trash folder itself, where each item has its record (the bar draws it nowhere else)
        Command::Restore => writable && f.in_trash && f.selected > 0,
        // nothing selected: the folder itself
        Command::Properties => writable,
    }
}

/// The button's tooltip: its name and, when it has one, its keyboard shortcut.
pub fn tooltip(c: Command, inside_trash: bool) -> &'static str {
    match c {
        Command::NewFolder => "New folder (Ctrl+Shift+N)",
        Command::NewFile => "New file",
        Command::Cut => "Cut (Ctrl+X)",
        Command::Copy => "Copy (Ctrl+C)",
        Command::Paste => "Paste (Ctrl+V)",
        Command::Rename => "Rename (F2)",
        Command::Share => SHARE_UNAVAILABLE,
        Command::Delete if inside_trash => "Delete permanently (Delete)",
        Command::Delete => "Move to trash (Delete)",
        Command::Restore => "Restore to the original location",
        Command::Properties => "Properties (Alt+Enter)",
    }
}

/// The left side of the bar, in order (New is a menu of the first two).
const LEFT: [Command; 8] =
    [Command::Cut, Command::Copy, Command::Paste, Command::Rename, Command::Share, Command::Delete, Command::Restore, Command::Properties];

/// Those of them that are there in a folder: Restore is only for the trash folder itself; Cut, Paste and Rename are not in the trash at
/// all.
pub fn left(f: &Facts) -> Vec<Command> {
    let not_inside = |c| matches!(c, Command::Cut | Command::Paste | Command::Rename);
    LEFT.into_iter().filter(|&c| !(c == Command::Restore && !f.in_trash || not_inside(c) && f.inside_trash)).collect()
}

/// The quick filter: whether a name has `filter` (given in lower case) in it, in any case. An empty filter lets everything through.
pub fn filter_matches(name: &str, filter: &str) -> bool {
    filter.is_empty() || name.to_lowercase().contains(filter)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts(selected: usize, clipboard: bool) -> Facts {
        Facts { selected, clipboard, ..Default::default() }
    }

    #[test]
    fn paste_needs_something_to_paste_and_the_others_something_selected() {
        assert!(!enabled(Command::Paste, &facts(0, false)));
        assert!(enabled(Command::Paste, &facts(0, true)));
        for c in [Command::Cut, Command::Copy, Command::Rename, Command::Delete] {
            assert!(!enabled(c, &facts(0, true)), "{c:?} with nothing selected");
            assert!(enabled(c, &facts(3, false)), "{c:?} with several selected");
        }
        assert!(enabled(Command::NewFolder, &facts(0, false)) && enabled(Command::Properties, &facts(0, false)));
    }

    #[test]
    fn nothing_is_made_in_the_trash() {
        let bin = Facts { in_trash: true, inside_trash: true, ..Default::default() };
        assert!(!enabled(Command::NewFolder, &bin) && !enabled(Command::NewFile, &bin));
        assert!(enabled(Command::Properties, &bin));
    }

    #[test]
    fn restore_is_for_selected_items_in_the_trash_only() {
        let bin = |selected| Facts { in_trash: true, inside_trash: true, selected, ..Default::default() };
        assert!(enabled(Command::Restore, &bin(2)) && !enabled(Command::Restore, &bin(0)));
        assert!(!enabled(Command::Restore, &facts(2, false)), "outside the trash");
        assert!(enabled(Command::Delete, &bin(1)));
        assert_eq!(tooltip(Command::Delete, true), "Delete permanently (Delete)");
        assert_eq!(tooltip(Command::Delete, false), "Move to trash (Delete)");
    }

    #[test]
    fn a_trash_has_restore_and_neither_cut_paste_nor_rename() {
        use Command::*;
        assert_eq!(left(&facts(0, false)), [Cut, Copy, Paste, Rename, Share, Delete, Properties]);
        assert_eq!(left(&Facts { in_trash: true, inside_trash: true, ..facts(0, false) }), [Copy, Share, Delete, Restore, Properties]);
        assert_eq!(left(&Facts { inside_trash: true, ..facts(0, false) }), [Copy, Share, Delete, Properties]);
    }

    #[test]
    fn cut_paste_and_rename_are_not_in_the_trash_and_restore_is_only_in_its_top_folder() {
        let top = Facts { in_trash: true, inside_trash: true, selected: 2, clipboard: true, ..Default::default() };
        let deeper = Facts { in_trash: false, ..top };
        for f in [top, deeper] {
            assert!(!enabled(Command::Cut, &f) && !enabled(Command::Paste, &f));
            assert!(!enabled(Command::Rename, &Facts { selected: 1, ..f }), "an item's record is found by its name (YGG-368)");
            assert!(enabled(Command::Copy, &f) && enabled(Command::Delete, &f));
        }
        assert!(enabled(Command::Restore, &top) && !enabled(Command::Restore, &deeper), "a folder's contents have no records");
    }

    #[test]
    fn this_pc_and_archives_allow_less() {
        let pc = Facts { selected: 1, clipboard: true, virtual_folder: true, in_archive: false, in_trash: false, inside_trash: false };
        for c in [Command::NewFolder, Command::NewFile, Command::Cut, Command::Copy, Command::Paste, Command::Rename, Command::Delete] {
            assert!(!enabled(c, &pc), "{c:?} in This PC");
        }
        let arc = Facts { selected: 1, clipboard: true, virtual_folder: false, in_archive: true, in_trash: false, inside_trash: false };
        assert!(enabled(Command::Copy, &arc), "copying out of an archive extracts");
        for c in [Command::Cut, Command::Paste, Command::Rename, Command::Delete, Command::NewFolder, Command::Properties] {
            assert!(!enabled(c, &arc), "{c:?} in an archive");
        }
    }

    #[test]
    fn share_is_greyed_with_the_reason_and_every_tooltip_names_its_shortcut() {
        assert!(!enabled(Command::Share, &facts(1, true)));
        assert_eq!(tooltip(Command::Share, false), SHARE_UNAVAILABLE);
        for (c, key) in [
            (Command::Cut, "Ctrl+X"),
            (Command::Copy, "Ctrl+C"),
            (Command::Paste, "Ctrl+V"),
            (Command::Rename, "F2"),
            (Command::Delete, "Delete"),
            (Command::Properties, "Alt+Enter"),
            (Command::NewFolder, "Ctrl+Shift+N"),
        ] {
            assert!(tooltip(c, false).contains(key) && tooltip(c, true).contains(key), "{c:?}");
        }
    }

    #[test]
    fn the_filter_matches_any_case_anywhere_in_the_name() {
        assert!(filter_matches("Holiday Photos", ""));
        assert!(filter_matches("Holiday Photos", "photo"));
        assert!(filter_matches("REPORT.PDF", "port.p"), "the name in any case");
        assert!(!filter_matches("notes.txt", "pdf"));
    }
}

//! A folder with a view of its own (YGG-709): details or gallery, the order and the grouping, for itself or with the folders in it.
//! Kept with Minos's state, never in the folder. Every other folder is shown the usual way.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::grouping::GroupBy;
use crate::listing::Sort;
use crate::places;
use crate::state::{State, ViewMode};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct FolderView {
    pub view: ViewMode,
    pub group: GroupBy,
    pub sort: Sort,
    /// The folders in it are shown the same way, unless one has a view of its own.
    pub inside_too: bool,
}

impl State {
    /// The folder whose view `dir` is shown in: itself, or the nearest above it that has one for those inside. None for the usual.
    pub fn view_from<'a>(&self, dir: &'a Path) -> Option<(&'a Path, FolderView)> {
        if self.folder_views.is_empty() || places::is_virtual(dir) {
            return None;
        }
        let own = |d: &'a Path| self.folder_views.get(d).map(|v| (d, *v));
        dir.ancestors().find_map(|d| own(d).filter(|(_, v)| d == dir || v.inside_too))
    }

    pub fn view_in(&self, dir: &Path) -> ViewMode {
        self.view_from(dir).map_or(self.view, |(_, v)| v.view)
    }

    pub fn group_in(&self, dir: &Path) -> GroupBy {
        self.view_from(dir).map_or(self.group, |(_, v)| v.group)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::listing::SortKey;
    use crate::undo::Pair;

    #[test]
    fn a_folder_has_its_own_view_or_the_nearest_above_or_the_usual() {
        let mut st = State::default();
        let gallery = FolderView { view: ViewMode::Gallery, inside_too: true, ..FolderView::default() };
        let by_size = FolderView { sort: Sort { key: SortKey::Size, descending: true }, group: GroupBy::Type, ..FolderView::default() };
        st.folder_views = [("/p".into(), gallery), ("/p/bills".into(), by_size)].into();
        let from = |d: &'static str| st.view_from(Path::new(d)).map(|(at, _)| at.to_str().unwrap());
        assert_eq!([from("/p"), from("/p/a/b"), from("/p/bills")], [Some("/p"), Some("/p"), Some("/p/bills")]);
        // not for those in it: they are as the one above has it, and a name that only begins alike is no folder in it
        assert_eq!([from("/p/bills/old"), from("/photos"), from("/")], [Some("/p"), None, None]);
        assert_eq!((st.view_in(Path::new("/p/a")), st.view_in(Path::new("/x"))), (ViewMode::Gallery, ViewMode::Details));
        assert_eq!((st.group_in(Path::new("/p/bills")), st.group_in(Path::new("/x"))), (GroupBy::Type, GroupBy::None));

        // it goes with a folder that is renamed, and is there again when Minos starts
        st.rekey(Path::new("/p/bills"), Path::new("/p/paid"));
        st.rekey_all(&[Pair { from: "/p".into(), to: "/q".into() }]);
        let kept: State = serde_json::from_str(&serde_json::to_string(&st).unwrap()).unwrap();
        assert_eq!(kept.folder_views, [("/p/paid".into(), by_size), ("/q".into(), gallery)].into());
        assert!(serde_json::from_str::<State>("{}").unwrap().folder_views.is_empty(), "an older state has none");
    }
}

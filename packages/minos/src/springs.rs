//! Files held for a moment over a folder open it, as deep as wanted in one drag (YGG-705). Every place that takes files says each
//! frame where it is ([`Spot`]); what the pointer has held long enough opens. Escape, and letting go where nothing takes them,
//! brings back what was on the screen when the drag began.

use eframe::egui::{self, Pos2, Rect};
use minos_core::{archive, fileops, places};
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::{Action, App, DragPaths, TabView};

/// How long files are held over a folder until it opens. Over a tab less: that only shows what is open already.
const FOLDER: f64 = 0.8;
const TAB: f64 = 0.5;
/// What opened puts another folder below the pointer. That one waits until the pointer moves so far, in points.
const STILL: f32 = 6.0;

/// What a place does when files are held over it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Opens {
    /// Its folder opens in this pane.
    In(usize),
    /// Its folder opens in the pane that has the focus (the sidebar).
    InFocus,
    /// This tab of a pane comes to the front.
    Tab(usize, usize),
    /// Nothing: it is the list of a folder that is open.
    Not,
    /// Nothing: it is the drawer, which keeps them (drawer.rs).
    Drawer,
}

/// A place on the screen that takes files into the folder `dest`.
#[derive(Clone, Debug)]
pub(crate) struct Spot {
    pub rect: Rect,
    pub dest: PathBuf,
    pub opens: Opens,
}

fn spots_id() -> egui::Id {
    egui::Id::unique("minos-spots")
}

/// `spot` is on the screen in this frame, over those named before it.
pub(crate) fn here(ctx: &egui::Context, spot: Spot) {
    ctx.data_mut(|d| d.get_temp_mut_or_default::<Vec<Spot>>(spots_id()).push(spot));
}

/// All of this frame.
pub(crate) fn take_spots(ctx: &egui::Context) -> Vec<Spot> {
    ctx.data_mut(|d| std::mem::take(d.get_temp_mut_or_default(spots_id())))
}

/// The one that files at `at` would go to.
pub(crate) fn spot_at(spots: &[Spot], at: Pos2) -> Option<&Spot> {
    spots.iter().rfind(|s| s.rect.contains(at))
}

/// What was on the screen before the first folder opened.
struct Before {
    focus: usize,
    active: [usize; 2],
    /// How many tabs there were. With another number their places are not the same any more, and nothing is brought back.
    count: [usize; 2],
    /// The tabs that show another folder since, as they were.
    tabs: Vec<(usize, usize, TabView)>,
}

#[derive(Default)]
pub(crate) struct Springs {
    /// What files are held over, and since when.
    over: Option<(Opens, PathBuf, f64)>,
    /// Where the pointer was when something opened, until it moves on.
    rest: Option<Pos2>,
    before: Option<Before>,
    /// Files from outside, or that were outside, were let go on a place that takes them.
    pub landed: bool,
}

impl App {
    /// `spots`: what takes files in this frame. After the drawing, and before `actions` are done.
    pub(crate) fn spring(&mut self, ctx: &egui::Context, spots: &[Spot], actions: &mut Vec<Action>) {
        let ours = egui::DragAndDrop::payload::<DragPaths>(ctx);
        let outside = self.dnd.as_ref().filter(|d| d.dragging_out());
        // what others drag here is not known until it is let go
        let paths: Option<Vec<PathBuf>> = ours.as_ref().map(|p| p.0.clone()).or_else(|| outside.map(|d| d.out_paths()));
        let drags = ours.is_some() || outside.is_some() || self.ext_hover.is_some();
        // (a finger that is up has only the place where it was)
        let (now, up, latest) = ctx.input(|i| (i.time, i.pointer.any_released(), i.pointer.latest_pos().or(i.pointer.interact_pos())));
        let at = if ours.is_some() { latest } else { self.ext_hover.map(|(x, y)| Pos2::new(x, y)) };
        let spot = at.and_then(|at| spot_at(spots, at));

        // on the empty space of a list, or on a file in it: into its folder
        if let (true, Some(p), Some(s)) = (up, &ours, spot.filter(|s| s.opens == Opens::Not)) {
            // (all trashes are one list, whose items are in different folders)
            let stays = fileops::in_trash_tree(&s.dest) && p.0.iter().any(|p| fileops::in_trash_tree(p));
            if !stays && fileops::drop_allowed(&p.0, &s.dest) {
                actions.push(Action::Move(p.0.clone(), s.dest.clone()));
            }
        }
        if let (true, Some(p), Some(Opens::Drawer)) = (up, &ours, spot.map(|s| s.opens)) {
            self.keep_in_drawer(ctx, p.0.clone());
            self.springs.landed = true;
        }
        if std::mem::take(&mut self.springs.landed) || actions.iter().any(|a| matches!(a, Action::Move(..))) {
            self.springs = Springs::default();
            return;
        }
        // (a drag that leaves the window ends with the button up here, and goes on)
        if !drags || (up && ours.is_some()) {
            if let Some(before) = std::mem::take(&mut self.springs).before {
                self.bring_back(before);
                ctx.request_repaint();
            }
            return;
        }
        if let (Some(rest), Some(at)) = (self.springs.rest, at) {
            if rest.distance(at) < STILL {
                return;
            }
            self.springs.rest = None;
        }
        let Some(s) = spot.filter(|s| self.can_open(s, paths.as_deref().unwrap_or_default())) else {
            self.springs.over = None;
            return;
        };
        let since = match &self.springs.over {
            Some((opens, dest, since)) if (*opens, dest) == (s.opens, &s.dest) => *since,
            _ => now,
        };
        let left = since + if matches!(s.opens, Opens::Tab(..)) { TAB } else { FOLDER } - now;
        if left > 0.0 {
            self.springs.over = Some((s.opens, s.dest.clone(), since));
            ctx.request_repaint_after(Duration::from_secs_f64(left));
            return;
        }
        (self.springs.over, self.springs.rest) = (None, at);
        self.open(s, actions);
        ctx.request_repaint();
    }

    fn can_open(&self, s: &Spot, held: &[PathBuf]) -> bool {
        let pane = match s.opens {
            Opens::Not | Opens::Drawer => return false,
            Opens::Tab(p, i) => return self.panes[p].active != i,
            Opens::In(p) => p,
            Opens::InFocus => self.focus,
        };
        let pane = &self.panes[pane];
        // a folder does not go into itself, nor does anything go into an archive; a trash takes files as it is, and a disk that is
        // not open yet can ask for a password
        pane.tabs[pane.active].dir() != s.dest
            && !held.iter().any(|p| s.dest.starts_with(p))
            && !fileops::in_trash_tree(&s.dest)
            && archive::split(&s.dest).is_none()
            && !s.dest.to_string_lossy().starts_with(places::PART_PREFIX)
    }

    fn open(&mut self, s: &Spot, actions: &mut Vec<Action>) {
        let [a, b] = &self.panes;
        let before = self.springs.before.get_or_insert_with(|| Before {
            focus: self.focus,
            active: [a.active, b.active],
            count: [a.tabs.len(), b.tabs.len()],
            tabs: vec![],
        });
        let pane = match s.opens {
            Opens::Tab(p, i) => return actions.push(Action::SelectTab(p, i)),
            Opens::In(p) => p,
            _ => self.focus,
        };
        let i = self.panes[pane].active;
        if !before.tabs.iter().any(|(p, t, _)| (*p, *t) == (pane, i)) {
            let tab = &mut self.panes[pane].tabs[i];
            let mut other = TabView::unlisted(tab.dir(), tab.tab.pinned);
            other.tab = tab.tab.clone();
            before.tabs.push((pane, i, std::mem::replace(tab, other)));
        }
        actions.push(Action::Go(pane, s.dest.clone()));
    }

    fn bring_back(&mut self, before: Before) {
        if before.count != [0, 1].map(|p| self.panes[p].tabs.len()) {
            return;
        }
        for (p, i, tab) in before.tabs {
            self.panes[p].tabs[i] = tab;
        }
        for (pane, active) in self.panes.iter_mut().zip(before.active) {
            pane.active = active;
        }
        self.focus = before.focus;
        self.reload_all();
    }
}

/// The list of `dir` in a pane takes files there, below its rows.
pub(crate) fn list(ctx: &egui::Context, rect: Rect, dir: &Path) {
    if !places::is_virtual(dir) {
        here(ctx, Spot { rect, dest: dir.to_path_buf(), opens: Opens::Not });
    }
}

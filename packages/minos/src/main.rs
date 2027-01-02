use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};
use yggdrasil_ui::dnd;

mod cloudside;
#[cfg(test)]
mod disk_tests;
mod diskask;
mod drawer;
#[cfg(test)]
mod drawer_tests;
mod drivetrash;
mod foot;
#[cfg(test)]
mod foot_tests;
#[cfg(test)]
mod gallery_tests;
mod icons;
mod look;
#[cfg(test)]
mod look_tests;
mod menu;
#[cfg(test)]
mod menu_tests;
mod palette;
#[cfg(test)]
mod palette_tests;
mod refused;
mod renames;
#[cfg(test)]
mod scratch;
mod settings_win;
#[cfg(test)]
mod slow_tests;
#[cfg(test)]
mod speed_tests;
#[cfg(test)]
mod spring_tests;
mod springs;
mod statusbar;
mod stop;
#[cfg(test)]
mod stop_tests;
mod tagging;
#[cfg(test)]
mod tagging_tests;
mod thumbs;
mod topbar;
mod transfers;
mod trashask;
#[cfg(test)]
mod undo_tests;
mod undoing;
mod unlock;
mod usedby;
mod views;
#[cfg(test)]
mod views_tests;
mod waitlist;

use diskask::DiskAsk;
use eframe::egui::{self, pos2, vec2, Align, Align2, Color32, CornerRadius, FontId, Layout, Rect, RichText, Sense, UiBuilder};
use egui_extras::{Column, TableBuilder};
use icons::Icon;
use minos_core::archive::{self, ExtractSpec, Format, Put};
use minos_core::cloud::{self, Badge, Link, Report};
use minos_core::columns::{self, ListColumn};
use minos_core::commandbar;
use minos_core::convert;
use minos_core::devices::{self, Device};
use minos_core::fileops::{self, Asked};
use minos_core::fmt;
use minos_core::glob::Glob;
use minos_core::grouping::{self, GroupBy};
use minos_core::hibernated::{self, Doubt};
use minos_core::hidden::Draft;
use minos_core::later;
use minos_core::listing::{self, Entry, Sort, SortKey};
use minos_core::names;
use minos_core::own_actions::{self, OwnAction};
use minos_core::places::{self, CloudPlace, CloudState};
use minos_core::preview::{self, Body, PreviewData};
use minos_core::privacy;
use minos_core::run;
use minos_core::search::{display_relative, Found, Search};
use minos_core::small;
use minos_core::state::{
    preview_width_for, sidebar_width_for, SavedTab, State, ViewMode, GALLERY_SIZES, PREVIEW_MAX, PREVIEW_MIN, SIDEBAR_MAX, SIDEBAR_MIN,
};
use minos_core::tagged;
use minos_core::throwaway;
use minos_core::undo::{self, Deed, Journal, Pair, Side, Step};
use minos_core::{expand_address, trash, History, Tab};
use notify::{RecommendedWatcher, RecursiveMode, Watcher};
use springs::{Opens, Spot};
use theme::{palette_for, Palette};
use unlock::UnlockAsk;
use yggdrasil_ui::sysicon;
use yggdrasil_ui::{chrome, sideways, smallwin, theme};

/// Right-click > Scrub location sounds, running on its own thread (see App::start_scrub): a small window with its progress, then
/// whether it worked, until closed.
struct ScrubJob {
    id: u64,
    /// The original's name, for the window's title.
    name: String,
    /// How far, in thousandths.
    frac: Arc<std::sync::atomic::AtomicU32>,
    pid: u32,
    rx: Receiver<Result<PathBuf, String>>,
    result: Option<Result<PathBuf, String>>,
    stopped: bool,
}

/// A "Compress to" running on a thread of its own: the archive's name and the percentage for the bottom bar, and what to
/// say when it is done.
struct Compressing {
    name: String,
    percent: Arc<std::sync::atomic::AtomicU8>,
    done: Receiver<String>,
}

/// The bottom bar's line for the archives being made: the name, the percentage and a slim bar, as the transfers have.
fn compress_bar(ui: &mut egui::Ui, pal: &Palette, jobs: &[Compressing]) {
    for j in jobs {
        let n = j.percent.load(std::sync::atomic::Ordering::Relaxed);
        ui.add(egui::Label::new(RichText::new(format!("Compressing {} · {n}%", j.name)).color(pal.text)).truncate());
        let (rect, _) = ui.allocate_exact_size(vec2(120.0, 14.0), Sense::hover());
        let bar = Rect::from_center_size(rect.center(), vec2(120.0, 4.0));
        transfers::slim_bar(ui.painter(), bar, f32::from(n) / 100.0, pal.accent, pal);
    }
}

/// Right-click > Remove hidden info, running on its own thread (see App::start_strip): a small window while it works, then
/// what was removed (or that nothing was hidden), until closed.
struct StripJob {
    id: u64,
    name: String,
    pid: u32,
    rx: Receiver<Result<privacy::Stripped, String>>,
    result: Option<Result<privacy::Stripped, String>>,
    stopped: bool,
}

/// What the menu learnt about a file (privacy::has_audio, privacy::can_strip: on a thread when the menu first opens on it): the
/// file's size and change time it was read for, and the answer (None while it is being read).
type Probes = Arc<std::sync::Mutex<HashMap<PathBuf, ((u64, Option<std::time::SystemTime>), Option<bool>)>>>;
const AUDIO_PROBES_ID: &str = "minos-audio-probes";
const STRIP_PROBES_ID: &str = "minos-strip-probes";
const RUN_PROBES_ID: &str = "minos-run-probes";

/// The answer `ask` gave for this file as it is now, or None while it is asked (on a thread, the first time).
fn probe(ui: &egui::Ui, id: &str, path: &Path, stamp: (u64, Option<std::time::SystemTime>), ask: fn(&Path) -> bool) -> Option<bool> {
    let probes = ui.ctx().data_mut(|d| d.get_temp_mut_or_default::<Probes>(egui::Id::unique(id)).clone());
    let known = probes.lock().ok().and_then(|m| m.get(path).filter(|(s, _)| *s == stamp).map(|(_, a)| *a));
    match known {
        Some(a) => a,
        None => {
            if let Ok(mut m) = probes.lock() {
                m.insert(path.to_path_buf(), (stamp, None));
            }
            let (path, ctx) = (path.to_path_buf(), ui.ctx().clone());
            std::thread::spawn(move || {
                let a = ask(&path);
                if let Ok(mut m) = probes.lock() {
                    m.insert(path, (stamp, Some(a)));
                }
                ctx.request_repaint();
            });
            None
        }
    }
}

/// "Convert to" for files of one kind, with what the programs here can make of them (convert.rs).
fn convert_menu(ui: &mut menu::Menu, st: &State, shown: &[Entry], targets: &[PathBuf], actions: &mut Vec<Action>) {
    let files: Vec<&Entry> = shown.iter().filter(|s| targets.contains(&s.path)).collect();
    // (what is only in the cloud would have to come here first)
    let local = |f: &Entry| !matches!(drive_avail(st, f), Some(cloud::Avail::Cloud | cloud::Avail::Partial));
    if files.len() != targets.len() || files.iter().any(|f| f.is_dir || !local(f)) {
        return;
    }
    let names: Vec<&str> = files.iter().map(|f| f.name.as_str()).collect();
    let Some(kind) = convert::kind(names.iter().copied()) else { return };
    let offers = convert::offers(kind, &names);
    if offers.is_empty() {
        return;
    }
    ui.sub("Convert to", |ui| {
        for to in offers {
            if ui.entry(&to.label(kind)) {
                actions.push(Action::Convert(convert::Spec { files: targets.to_vec(), to }));
            }
        }
    });
}

/// The Privacy part of a file's menu (privacy.rs): nothing is read until the menu is open on the file; then its first bytes, and
/// for a video ffprobe (3 s at most), and heimdall-strip --can, on threads. While those run the entries show greyed.
fn privacy_menu(ui: &mut menu::Menu, e: &Entry, actions: &mut Vec<Action>) {
    let scrub = privacy::on_path(privacy::SCRUB_TOOL);
    let strip = privacy::on_path(privacy::STRIP_TOOL) && yggdrasil_ui::privacy_prefs::get(yggdrasil_ui::privacy_prefs::REMOVE_HIDDEN_INFO);
    if !scrub && !strip {
        return;
    }
    let stamp = (e.size, e.modified);
    let has_audio =
        if scrub { probe(ui.ui, AUDIO_PROBES_ID, &e.path, stamp, |p| privacy::has_audio(p, Duration::from_secs(3))) } else { Some(false) };
    let strippable =
        if strip { probe(ui.ui, STRIP_PROBES_ID, &e.path, stamp, |p| privacy::can_strip(p, Duration::from_secs(3))) } else { Some(false) };
    let facts = privacy::Facts {
        scrub_installed: scrub,
        has_audio: has_audio.unwrap_or(false),
        strip_on: strip,
        strippable: strippable.unwrap_or(false),
    };
    let list = privacy::entries(facts);
    let waiting: Vec<(privacy::Entry, &str)> = [
        (has_audio.is_none(), privacy::Entry::ScrubSounds, "Checking for sound…"),
        (strippable.is_none(), privacy::Entry::RemoveHidden, "Checking the file type…"),
    ]
    .into_iter()
    .filter_map(|(w, en, why)| w.then_some((en, why)))
    .collect();
    if list.is_empty() && waiting.is_empty() {
        return;
    }
    ui.line();
    for entry in [privacy::Entry::ScrubSounds, privacy::Entry::RemoveHidden] {
        if list.contains(&entry) {
            if ui.entry_if(true, entry.label(), entry.hint()) {
                actions.push(Action::Privacy(entry, e.path.clone()));
            }
        } else if let Some((_, why)) = waiting.iter().find(|(w, _)| *w == entry) {
            ui.entry_if(false, entry.label(), why);
        }
    }
}

/// Whether `dest` is on the same drive as `src` (a move there is just a rename, not a copy and a delete).
/// Clipboard text as compared: line endings and trailing blank lines do not count.
fn same_text(t: &str) -> String {
    t.replace("\r\n", "\n").trim_end().to_string()
}

/// Files as the system clipboard carries them between file managers: one file:// address per line (text/uri-list form).
fn uri_list(paths: &[PathBuf]) -> String {
    use std::os::unix::ffi::OsStrExt;
    let mut out = String::new();
    for p in paths {
        out.push_str("file://");
        for &b in p.as_os_str().as_bytes() {
            if b.is_ascii_alphanumeric() || b"/-._~".contains(&b) {
                out.push(b as char);
            } else {
                out.push_str(&format!("%{b:02X}"));
            }
        }
        out.push_str("\r\n");
    }
    out
}

/// The files a clipboard's text names (file:// addresses, or plain absolute paths, one per line; GNOME's "copy"/"cut" first
/// line is skipped), those that exist (one on a drive that may stall is not looked for: the copy says when it is gone). Empty
/// when the text is not a list of files.
fn paths_from_clipboard(text: &str) -> Vec<PathBuf> {
    use std::os::unix::ffi::OsStringExt;
    let mounts = places::mountinfo();
    let mut out = Vec::new();
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty() && *l != "copy" && *l != "cut" && !l.starts_with('#')) {
        let path = if let Some(rest) = line.strip_prefix("file://") {
            let rest = rest.strip_prefix("localhost").unwrap_or(rest);
            let b = rest.as_bytes();
            let mut bytes = Vec::with_capacity(b.len());
            let mut i = 0;
            while i < b.len() {
                let hex = |c: u8| (c as char).to_digit(16);
                if b[i] == b'%' && i + 2 < b.len() {
                    if let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2])) {
                        bytes.push((h * 16 + l) as u8);
                        i += 3;
                        continue;
                    }
                }
                bytes.push(b[i]);
                i += 1;
            }
            PathBuf::from(std::ffi::OsString::from_vec(bytes))
        } else if line.starts_with('/') {
            PathBuf::from(line)
        } else {
            return Vec::new(); // text that is not a list of files
        };
        if places::may_stall_in(&mounts, &path) || path.exists() {
            out.push(path);
        }
    }
    out
}

fn same_drive(src: Option<&PathBuf>, dest: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let src = src.and_then(|s| s.parent());
    let (from, to) = (src.and_then(places::drive_of), places::drive_of(dest));
    // a drive that may stall is told by where it is mounted
    if [&from, &to].into_iter().flatten().any(|(_, stalls)| *stalls) {
        return from == to;
    }
    match (src.and_then(|p| std::fs::metadata(p).ok()), std::fs::metadata(dest).ok()) {
        (Some(a), Some(b)) => a.dev() == b.dev(),
        _ => false,
    }
}

/// Drag-and-drop payload: the files being dragged.
struct DragPaths(Vec<PathBuf>);

/// A place dragged files can be let go on (a folder row, a tab, a part of the path bar, a sidebar place), standing for the
/// folder `dest`. Where they may not go (a folder over itself or one of its own subfolders, or over the folder they are
/// already in) the pointer says so and letting go does nothing; where they may, letting go returns them. Held over it for a
/// moment, they open it (springs.rs).
fn drop_on(r: &egui::Response, dest: &Path, opens: Opens) -> Option<Vec<PathBuf>> {
    springs::here(&r.ctx, Spot { rect: r.interact_rect, dest: dest.to_path_buf(), opens });
    if r.dnd_hover_payload::<DragPaths>().is_some_and(|p| !fileops::drop_allowed(&p.0, dest)) {
        r.ctx.set_cursor_icon(egui::CursorIcon::NotAllowed);
        return None;
    }
    let_go_on::<DragPaths>(r).map(|p| p.0.clone())
}

/// What is let go on this widget, when it is a `P`. egui's own `dnd_release_payload` throws anything else away, and a tab or a
/// favorite asks about two kinds, one after the other.
fn let_go_on<P: std::any::Any + Send + Sync>(r: &egui::Response) -> Option<Arc<P>> {
    egui::DragAndDrop::has_payload_of_type::<P>(&r.ctx).then(|| r.dnd_release_payload::<P>())?
}

/// A favorite being dragged in the sidebar to a new place: its index.
#[derive(Clone, Copy, Debug)]
struct DragFav(usize);

/// A tab being dragged: its pane and index. Let go outside the window, it opens in a new Minos window; on another tab,
/// it moves there.
#[derive(Clone, Copy, Debug)]
struct DragTab(usize, usize);

#[derive(Clone, Copy, Debug, PartialEq)]
enum Nav {
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
}

enum Action {
    /// Take back what was done last, or do again what was taken back.
    Step(Side),
    /// Off the list of recent changes.
    Forget(u64),
    /// The list itself.
    RecentChanges,
    Focus(usize),
    Up(usize),
    TogglePreview,
    ExtractHere(Vec<PathBuf>),
    ExtractTo(Vec<PathBuf>),
    Compress(Vec<PathBuf>, Format),
    NewFile(usize),
    EditAddress(usize),
    SelectAll(usize),
    /// The search field under the magnifier.
    Search(usize),
    FullScreen,
    /// The list of all actions, or of the folders to go to (palette.rs).
    Find(palette::What),
    Go(usize, PathBuf),
    OpenTab(usize, PathBuf),
    CloseTab(usize, usize),
    ReopenTab,
    /// The + button and Ctrl+T: Home or the current folder, as set in Settings.
    NewTab(usize),
    /// Arrow, Home, End and Page keys: move the selection (the bool extends it with Shift).
    KeyNav(usize, Nav, bool),
    /// Enter: open what is selected.
    KeyOpen(usize),
    /// Typing a name: jump to the first entry that starts with it.
    TypeFind(usize, String),
    Back(usize),
    Forward(usize),
    FocusOtherPane,
    CloseWindow,
    SelectTab(usize, usize),
    PinTab(usize, usize),
    Reload,
    OpenFile(PathBuf),
    /// Right-click > Run in terminal, for a program or script marked as runnable.
    RunInTerminal(PathBuf),
    /// Right-click > a Privacy entry on a file (privacy.rs).
    Privacy(privacy::Entry, PathBuf),
    Cut(Vec<PathBuf>),
    Copy(Vec<PathBuf>),
    Paste(usize),
    Rename(PathBuf),
    /// Several at once, by a dialog.
    RenameSeveral(Vec<PathBuf>),
    /// A picture in the clipboard, as a file in the open folder.
    PastePicture(usize, Arc<egui::ColorImage>),
    /// Into the drawer (drawer.rs).
    IntoDrawer(Vec<PathBuf>),
    OutOfDrawer(PathBuf),
    EmptyDrawer,
    /// The chosen file large, over the window (look.rs).
    Look,
    /// All of it into the open folder, moved or copied.
    FromDrawer(bool),
    Trash(Vec<PathBuf>),
    /// In the trash: Delete, its toolbar button and menu entry: asks, then deletes the items for good.
    DeleteForGood(Vec<PathBuf>),
    /// In the trash: puts the items back where they were.
    Restore(Vec<PathBuf>),
    /// A trash's Empty button or menu entry (its folder): asks, then deletes everything in it for good.
    EmptyTrash(PathBuf),
    NewFolder(usize),
    /// This tag onto the files, or off them.
    Tag(Vec<PathBuf>, String, bool),
    /// A new tag for these files.
    NewTag(Vec<PathBuf>),
    /// Every file with this tag.
    ShowTag(String),
    ChangeTag(String),
    DeleteTag(String),
    SetColor(PathBuf, Option<[u8; 3]>),
    ToggleFav(PathBuf),
    MoveFav(PathBuf, i32),
    /// A favorite dragged from one place in the list to the gap before another (or the end).
    ReorderFav(usize, usize),
    /// A tab moved to another place in its pane's tab strip (the gap before index `to`).
    MoveTab(usize, usize, usize),
    /// A tab dragged out of the window: it opens in a new Minos window and leaves this one.
    DetachTab(usize, usize),
    ResetFavs,
    Move(Vec<PathBuf>, PathBuf),
    CopyPath(PathBuf),
    Verify(String),
    ToggleSplit,
    SetView(usize, ViewMode),
    ProtonConnect,
    /// Connect goes on: whether rclone has the `proton` remote.
    ProtonStart(bool),
    RetrySync(PathBuf),
    /// Proton Drive: download files and folders to this computer.
    Download(Vec<PathBuf>),
    /// A drive's partition that is not mounted: mount it and open it in the pane.
    Mount(usize, String),
    /// Unmount and power off a removable drive (its device name).
    Eject(String),
    /// Which programs use these files and folders, or this drive (its name).
    UsedBy(Vec<PathBuf>),
    DriveUsedBy(String),
    /// Ask how to format a removable drive.
    FormatAsk(String),
    /// Start a tool for a drive (program, package); a missing one is offered for install.
    Launch(String, String),
    /// Install a package in a terminal (it asks for the password there).
    Install(String),
    /// The command bar's Properties (Alt+Enter): what is selected in the pane, or its folder.
    Properties(usize),
    /// The command bar's Group menu.
    SetGroup(usize, GroupBy),
    SetSort(usize, Sort),
    /// Whether the open folder has a view of its own (views.rs).
    OwnView(usize, views::Own),
    /// A column of the details list shown or hidden (the layout menu's Columns, a right-click on the header).
    ToggleColumn(ListColumn),
    /// The navigation row's sidebar button.
    ToggleSidebar,
    /// A cloud drive under Cloud storage: mount it (and open it once mounted, when the bool says so), or unmount it.
    CloudMount(String, bool),
    CloudUnmount(String),
    /// Lists the files that are not in the cloud drive with this label yet.
    ShowWaiting(String),
    /// Settings > Cloud storage.
    ManageCloud,
    /// To a throwaway guest of Limbo's (throwaway.rs).
    ToGuest(PathBuf, throwaway::Way),
    /// Another format for these files (convert.rs).
    Convert(convert::Spec),
    /// One's own action (own_actions.rs) with these files.
    Own(OwnAction, Vec<PathBuf>),
    /// The left pane's trash (foot.rs).
    OpenTrash {
        in_tab: bool,
    },
    /// Menu > Settings, and the left pane's: Minos's own settings window (settings_win.rs).
    OpenSettings,
    /// Menu > Event Viewer: the system's logs (yggdrasil-events), in a window of its own.
    OpenEventViewer,
}

impl Action {
    /// One by its name in the list, several by the dialog.
    fn rename(mut paths: Vec<PathBuf>) -> Self {
        match paths.len() {
            1 => Action::Rename(paths.remove(0)),
            _ => Action::RenameSeveral(paths),
        }
    }
}

/// The Event Viewer, listed in the menu only when it is installed.
const EVENT_VIEWER: &str = "/usr/bin/yggdrasil-events";

/// Starts the Event Viewer in a process group of its own (it stays open when Minos closes); a thread waits for it, so it never
/// lingers as a zombie.
fn open_event_viewer() -> Result<(), String> {
    start(std::process::Command::new(EVENT_VIEWER)).map_err(|e| format!("Couldn't open Event Viewer: {e}"))
}

fn start(mut program: std::process::Command) -> std::io::Result<()> {
    use std::os::unix::process::CommandExt;
    let mut child = program
        .process_group(0)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

/// Whether a file can be made beside `input`.
fn beside(input: &Path) -> Result<(), String> {
    input.parent().map_or(Ok(()), fileops::refuse_trash).map_err(|e| e.to_string())
}

/// What is asked before something is deleted for good. Only what was there or chosen when asking goes.
enum TrashAsk {
    /// All that the trash at this place holds.
    Empty(PathBuf, Vec<Asked>),
    /// Chosen items of the trash at this place.
    Items(PathBuf, Vec<Asked>),
    /// What no trash takes, and why; and the step (undo.rs) that is over once it is gone.
    NoTrash(String, Vec<Asked>, Option<u64>),
}

/// Said when what is inside an archive is to be deleted.
const IN_ARCHIVE_STAYS: &str = "Items in an archive can't be deleted here";

/// "Delete N items for good?", naming the item when it is a single one.
fn delete_question(n: usize, name: Option<&str>) -> String {
    match (n, name) {
        (1, Some(name)) => format!("Delete \"{name}\" permanently?"),
        (1, None) => "Delete 1 item permanently?".to_string(),
        _ => format!("Delete {n} items permanently?"),
    }
}

/// "Delete the N items in the Trash on DATA for good?": what emptying a trash is about.
fn empty_question(n: usize, trash: &str) -> String {
    match n {
        1 => format!("Delete the item in the {trash} permanently?"),
        _ => format!("Delete the {n} items in the {trash} permanently?"),
    }
}

/// Whether `p` is an item directly in the trash (what Restore works on: each has its own record).
fn in_trash(p: &Path) -> bool {
    p.parent().is_some_and(fileops::is_trash_folder)
}

/// Whether `p` is in the trash at any depth, inside a trashed folder too (what Delete works on, and where Cut and Paste are not).
fn in_trash_tree(p: &Path) -> bool {
    fileops::in_trash_tree(p) && !fileops::is_trash_folder(p)
}

/// What the drive watcher and drive jobs report back.
enum DevEvent {
    /// A drive came, went, or was mounted or unmounted.
    Changed,
    /// A job finished: what to say, and a folder to open.
    Done(String, Option<(usize, PathBuf)>),
    /// A job that was to open a disk stopped: a hibernated system has it open, or may have.
    Held(DiskAsk),
    /// A drive (its name) was not taken out, or formatted: something uses it. What to say.
    InUse(String, String, bool),
    /// The password for an encrypted disk was the wrong one: it is asked for again.
    Locked(UnlockAsk),
    /// A drive that was plugged in (its name) is opened by itself, as far as it may be: what to say. No job of `dev_job` was that.
    Arrived(String, String),
}

/// How a job that opened a disk ended, in pane `p`.
fn opened(p: usize, name: &str, at: Result<PathBuf, String>) -> DevEvent {
    match at {
        Ok(at) => DevEvent::Done(format!("Opened at {}", at.display()), Some((p, at))),
        Err(e) => DevEvent::Done(format!("Couldn't open {name}: {e}"), None),
    }
}

/// Opens `device` for pane `p`, or finds that a hibernated system may have it open.
fn open_device(p: usize, name: String, device: Device) -> DevEvent {
    match device.open() {
        Ok(at) => opened(p, &name, at),
        Err(doubt) => DevEvent::Held(DiskAsk::new(p, name, device, doubt)),
    }
}

/// Opens partitions (what each is called, and its device name) that nobody clicked on, so nobody is asked either: what a
/// hibernated system may have open stays closed. Returns what to say of those that are not open.
fn open_by_itself(parts: &[(String, String)]) -> Vec<String> {
    let open = |(name, part): &(String, String)| {
        let failed = |e| format!("Couldn't open {name}: {e}");
        match Device::quietly(part).map_err(failed)?.open() {
            // (an administrator may, and is asked at a click)
            Ok(Err(e)) if e.contains("Not authorized") => Err(format!("{name} wasn't opened automatically. Click it to open it")),
            Ok(at) => at.map_err(failed),
            Err(Doubt::InUse(_)) => Err(format!("Can't open {name}: a hibernated system is using it")),
            Err(Doubt::Unknown(_)) => Err(format!("{name} wasn't opened automatically. Click it to open it")),
        }
    };
    // some at a time, so that one that takes long does not hold up the others; a drive can have a hundred
    let (next, closed) = (std::sync::Mutex::new(parts.iter()), std::sync::Mutex::new(vec![]));
    std::thread::scope(|s| {
        for _ in 0..parts.len().min(4) {
            s.spawn(|| loop {
                let Some(part) = next.lock().unwrap().next() else { return };
                if let Err(why) = open(part) {
                    closed.lock().unwrap().push(why);
                }
            });
        }
    });
    closed.into_inner().unwrap()
}

/// The Format dialog: the drive, the chosen file system, the label, and whether the erase was confirmed.
struct FormatForm {
    disk: String,
    fs: usize,
    label: String,
    sure: bool,
}

/// Whether a folder watch's event is a change to the folder's entries (made, changed, removed, renamed), not a read of it.
fn folder_changed(kind: &notify::EventKind) -> bool {
    !matches!(kind, notify::EventKind::Access(_) | notify::EventKind::Other)
}

struct Watch {
    path: PathBuf,
    _watcher: RecommendedWatcher,
    rx: Receiver<()>,
}

struct TabView {
    tab: Tab,
    entries: Vec<Entry>,
    error: Option<String>,
    query: String,
    address: String,
    selected: BTreeSet<PathBuf>,
    anchor: Option<usize>,
    /// The keyboard's position in the list (a path, so it survives re-sorting).
    cursor: Option<PathBuf>,
    recursive: bool,
    /// Where the running search started (the folder, or / for the whole computer), for the names shown.
    search_root: PathBuf,
    /// The search box under the magnifier is showing, and should take the keyboard when it opens.
    search_open: bool,
    search_focus: bool,
    /// The command bar's quick filter: only names with these letters in them are shown (cleared on leaving the folder).
    filter: String,
    filter_open: bool,
    filter_focus: bool,
    search: Option<Search>,
    results: Option<Vec<Entry>>,
    /// The address bar is showing an editable path instead of clickable segments.
    editing: bool,
    edit_fresh: bool,
    /// The folder's listing while it is still on its way (a drive slow to answer): the list waits, the window does not.
    pending: Option<Pending>,
    /// The folder `entries` were listed from (None: This PC or a disk).
    listed: Option<PathBuf>,
    late_tags: Option<LateTags>,
    /// Tags that files here have, until the window has taken them up (tagging.rs).
    seen_tags: BTreeSet<String>,
}

/// The tags of the files on a drive that is slow to answer: it is asked for each file, and the list does not wait for that.
struct LateTags {
    rx: Receiver<BTreeMap<PathBuf, Vec<String>>>,
    since: Instant,
}

/// As long as the window looks for them.
const LATE_TAGS: Duration = Duration::from_secs(60);

impl LateTags {
    fn ask(files: Vec<PathBuf>) -> Self {
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let reader = tagged::Reader::default();
            let _ = tx.send(files.into_iter().map(|f| (reader.tags(&f), f)).filter(|(t, _)| !t.is_empty()).map(|(t, f)| (f, t)).collect());
        });
        Self { rx, since: Instant::now() }
    }
}

/// What is in a folder, or why that cannot be told.
type Listing = Result<Vec<Entry>, String>;

/// A folder listing read on its own thread: a folder on a drive that is slow to answer (Proton Drive over a slow line took
/// minutes on 2026-11-22) and an archive that takes 7-Zip long to read (YGG-378) leave the window working, and the list fills in
/// when they are there (poll_listing). When nobody waits for it any more, 7-Zip is stopped.
struct Pending {
    dir: PathBuf,
    /// The order it comes in.
    sort: Sort,
    rx: Receiver<Listing>,
    since: Instant,
    stop: Arc<fileops::Progress>,
}

impl Pending {
    fn start(dir: PathBuf, sort: Sort) -> Self {
        let (tx, rx) = channel();
        let stop = Arc::new(fileops::Progress::default());
        let (d, s) = (dir.clone(), stop.clone());
        std::thread::spawn(move || {
            let _ = tx.send(list_folder(&d, sort, &s));
        });
        Self { dir, sort, rx, since: Instant::now(), stop }
    }
}

impl Drop for Pending {
    fn drop(&mut self) {
        self.stop.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

/// Whether the folder a tab shows, which may be one in an archive, is no longer there.
fn gone(dir: &Path) -> bool {
    !archive::split(dir).map_or(dir.to_path_buf(), |(archive, _)| archive).exists()
}

fn list_folder(dir: &Path, sort: Sort, stop: &fileops::Progress) -> Listing {
    if places::is_this_pc(dir) {
        // without lsblk, the mounted drives in their own order: each is asked how full it is
        return Ok(listing::drive_entries(&places::drives()));
    }
    let mut listed = match archive::split_anew(dir) {
        Some((arc, inner)) => archive::children(&arc, &archive::list_until(&arc, stop)?, &inner),
        None => {
            let mut listed = listing::read_dir(dir).map_err(|e| e.to_string())?;
            let stalls = places::may_stall(dir);
            archive::note_listed(&listed, stalls);
            if !stalls {
                // else they come in later (LateTags)
                tagged::Reader::default().fill(&mut listed);
            }
            listed
        }
    };
    // here, because of very many it takes a while
    listing::sort_entries(&mut listed, sort);
    Ok(listed)
}

/// How long the window waits for a folder's listing before it draws "waiting" and lets the listing come in later. A folder on a
/// local disk is listed well within it, so it shows at once, as before.
const LISTING_WAIT: Duration = Duration::from_millis(150);

impl TabView {
    fn new(path: PathBuf, pinned: bool, sort: Sort, hidden: bool) -> Self {
        let mut t = Self::unlisted(path, pinned);
        t.reload(sort, hidden);
        t
    }

    fn unlisted(path: PathBuf, pinned: bool) -> Self {
        Self {
            tab: Tab { history: History::new(path), pinned },
            entries: vec![],
            error: None,
            query: String::new(),
            address: String::new(),
            selected: BTreeSet::new(),
            anchor: None,
            cursor: None,
            recursive: true,
            search_root: PathBuf::new(),
            search_open: false,
            search_focus: false,
            filter: String::new(),
            filter_open: false,
            filter_focus: false,
            search: None,
            results: None,
            editing: false,
            edit_fresh: false,
            pending: None,
            listed: None,
            late_tags: None,
            seen_tags: BTreeSet::new(),
        }
    }

    /// What the list shows: the search results, or the folder's entries.
    fn shown(&self) -> &[Entry] {
        self.results.as_deref().unwrap_or(&self.entries)
    }

    /// Indices into `shown()` in the order they are drawn: what the search words, the quick filter and the hidden-items setting
    /// let through, in their groups when the list is grouped (Group by). This PC and a disk's partitions are shown as they are.
    fn arranged(&self, hidden: bool, group: GroupBy) -> grouping::Arranged {
        let shown = self.shown();
        if self.results.is_none() && places::is_virtual(&self.dir()) {
            return grouping::Arranged { order: (0..shown.len()).collect(), heads: vec![] };
        }
        let filter = self.filter.to_lowercase();
        let keep = |i: &usize| commandbar::filter_matches(&shown[*i].name, &filter);
        let base: Vec<usize> = if self.results.is_some() {
            (0..shown.len()).filter(keep).collect()
        } else {
            listing::visible(shown, &self.query, hidden).into_iter().filter(|&i| !pick_hides(&shown[i])).filter(keep).collect()
        };
        let offset = if group == GroupBy::Modified { grouping::utc_offset() } else { 0 };
        grouping::arrange(shown, &base, group, std::time::SystemTime::now(), offset)
    }

    fn order(&self, hidden: bool, group: GroupBy) -> Vec<usize> {
        self.arranged(hidden, group).order
    }

    fn dir(&self) -> PathBuf {
        self.tab.history.current().to_path_buf()
    }

    /// The listing takes long enough by now to say so.
    fn waits(&self) -> bool {
        self.pending.as_ref().is_some_and(|p| p.since.elapsed() >= transfers::HUSH)
    }

    fn reload(&mut self, sort: Sort, _hidden: bool) {
        self.reload_within(LISTING_WAIT, sort);
    }

    /// `wait`: how long the window waits for the list; not at all for a tab behind another, whose list comes in later.
    fn reload_within(&mut self, wait: Duration, sort: Sort) {
        let dir = self.dir();
        if self.pending.as_ref().is_some_and(|p| p.dir == dir) && archive::split(&dir).is_some() {
            // the archive is being read; from the start again would only take longer
            return;
        }
        self.address = dir.to_string_lossy().into_owned();
        self.pending = None;
        let before = self.listed.take();
        if places::is_this_pc(&dir) {
            // The physical disks; with no lsblk, the mounted drives as before.
            let disks = places::disks();
            if !disks.is_empty() {
                self.entries = listing::disk_entries(&disks);
                self.error = None;
                self.selected.clear();
                return;
            }
        }
        if let Some(name) = places::disk_name(&dir) {
            // One disk: its partitions.
            self.entries = places::disks().iter().find(|d| d.name == name).map(listing::partition_entries).unwrap_or_default();
            self.error = None;
            self.selected.clear();
            return;
        }
        let pending = Pending::start(dir.clone(), sort);
        match pending.rx.recv_timeout(wait) {
            Ok(listed) => self.take_listing(listed, dir),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                // the same folder again (a refresh) keeps what it showed until the new listing is in
                if before.as_ref() == Some(&dir) {
                    self.listed = before;
                } else {
                    self.entries.clear();
                }
                self.error = None;
                self.pending = Some(pending);
            }
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                self.take_listing(Err("reading the folder stopped unexpectedly".into()), dir)
            }
        }
    }

    fn take_listing(&mut self, listed: Listing, dir: PathBuf) {
        match listed {
            Ok(e) => {
                self.entries = e;
                self.error = None;
            }
            Err(err) => {
                self.entries.clear();
                self.error = Some(format!("{}: {err}", dir.display()));
            }
        }
        self.seen_tags.extend(self.entries.iter().flat_map(|e| &e.tags).cloned());
        let late = self.error.is_none() && !self.entries.is_empty() && archive::split(&dir).is_none() && places::may_stall(&dir);
        self.late_tags = late.then(|| LateTags::ask(self.entries.iter().map(|e| e.path.clone()).collect()));
        self.listed = Some(dir);
        self.selected = self.entries.iter().map(|e| &e.path).filter(|p| self.selected.contains(*p)).cloned().collect();
    }

    /// Takes a listing that came in late. True while one is still on its way (the window then looks again shortly).
    fn poll_listing(&mut self, sort: Sort) -> bool {
        self.poll_late_tags() | self.poll_pending(sort)
    }

    /// True while the tags of the files here are still awaited.
    fn poll_late_tags(&mut self) -> bool {
        if let Some(late) = &self.late_tags {
            match late.rx.try_recv() {
                Ok(mut tags) => {
                    self.late_tags = None;
                    for e in &mut self.entries {
                        e.tags = tags.remove(&e.path).unwrap_or_default();
                    }
                    self.seen_tags.extend(self.entries.iter().flat_map(|e| &e.tags).cloned());
                }
                Err(std::sync::mpsc::TryRecvError::Empty) if late.since.elapsed() < LATE_TAGS => return true,
                Err(_) => self.late_tags = None,
            }
        }
        false
    }

    fn poll_pending(&mut self, sort: Sort) -> bool {
        let Some(p) = &self.pending else { return false };
        let mut got = match p.rx.try_recv() {
            Ok(listed) => listed,
            Err(std::sync::mpsc::TryRecvError::Empty) => return true,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => Err("reading the folder stopped unexpectedly".into()),
        };
        let Some(p) = self.pending.take() else { return false };
        if p.dir == self.dir() {
            if let Some(e) = got.as_mut().ok().filter(|_| p.sort != sort && !places::is_virtual(&p.dir)) {
                // another order was asked for while the archive was read
                listing::sort_entries(e, sort);
            }
            self.take_listing(got, p.dir.clone());
        }
        false
    }

    fn navigate(&mut self, path: PathBuf, sort: Sort, hidden: bool) {
        self.tab.history.visit(path);
        self.query.clear();
        self.filter.clear();
        self.filter_open = false;
        self.selected.clear();
        self.anchor = None;
        self.search = None;
        self.results = None;
        self.reload(sort, hidden);
    }

    fn restart_search(&mut self, ctx: &egui::Context, hidden: bool) {
        self.search_from(ctx, hidden, self.dir());
    }

    /// Search from `root`: this folder, or `/` for the whole computer. Whether it goes into the
    /// folders below is the Settings choice (Apps, Minos).
    fn search_from(&mut self, ctx: &egui::Context, hidden: bool, root: PathBuf) {
        self.search = None;
        self.results = None;
        self.recursive = root == Path::new("/") || yggdrasil_conf::PanelConf::load().search_subfolders;
        self.walk_from(ctx, hidden, root);
    }

    fn walk_from(&mut self, ctx: &egui::Context, hidden: bool, root: PathBuf) {
        if self.recursive && !self.query.trim().is_empty() {
            let ctx = ctx.clone();
            self.results = Some(vec![]);
            self.search_root = root.clone();
            self.search = Some(Search::start(root, self.query.clone(), hidden, 5000, move || ctx.request_repaint()));
        }
    }

    fn poll_search(&mut self) {
        let (Some(s), Some(res)) = (&self.search, &mut self.results) else { return };
        let root = self.search_root.clone();
        while let Ok(Found { path: p, meta: m, tags }) = s.rx.try_recv() {
            self.seen_tags.extend(tags.iter().cloned());
            res.push(Entry {
                name: display_relative(&root, &p),
                hidden: false,
                is_dir: m.is_dir(),
                size: if m.is_dir() { 0 } else { m.len() },
                modified: m.modified().ok(),
                created: m.created().ok(),
                path: p,
                usage: None,
                tags,
            });
        }
    }
}

struct Pane {
    tabs: Vec<TabView>,
    active: usize,
    /// The order of the folder that is open, and the one of folders without an order of their own (views.rs).
    sort: Sort,
    usual: Sort,
    watch: Option<Watch>,
    /// The folder left without a watch: it is on a drive that may stall (places::may_stall), or in an archive.
    unwatched: Option<PathBuf>,
}

impl Pane {
    fn from_saved(saved: &[SavedTab], active: usize, fallback: PathBuf, hidden: bool) -> Self {
        let sort = Sort::default();
        let mut tabs: Vec<TabView> = saved
            .iter()
            // a tab on a drive that may stall is kept unasked: looking whether it is still a folder waited on the drive
            .filter(|t| places::may_stall(&t.path) || t.path.is_dir() || places::is_virtual(&t.path))
            .map(|t| TabView::unlisted(t.path.clone(), t.pinned))
            .collect();
        if tabs.is_empty() {
            tabs.push(TabView::unlisted(fallback, false));
        }
        let active = active.min(tabs.len() - 1);
        let mut pane = Self { tabs, active, sort, usual: sort, watch: None, unwatched: None };
        pane.reload(hidden, |_| true);
        pane
    }

    /// Lists the folders again that `which` says. Only the one shown is waited for, or the waits for a slow drive added up.
    fn reload(&mut self, hidden: bool, which: impl Fn(&Path) -> bool) {
        for (i, t) in self.tabs.iter_mut().enumerate().filter(|(_, t)| which(t.tab.history.current())) {
            if i == self.active {
                t.reload(self.sort, hidden);
            } else {
                t.reload_within(Duration::ZERO, self.sort);
            }
        }
    }

    fn cur(&mut self) -> &mut TabView {
        &mut self.tabs[self.active]
    }

    fn ensure_watch(&mut self, ctx: &egui::Context) {
        let dir = self.tabs[self.active].dir();
        if self.watch.as_ref().is_some_and(|w| w.path == dir) || self.unwatched.as_ref() == Some(&dir) {
            return;
        }
        self.watch = None;
        if places::may_stall(&dir) || archive::split(&dir).is_some() {
            // setting the watch waits on the drive, and FUSE and network drives do not report others' changes to it anyway
            self.unwatched = Some(dir);
            return;
        }
        self.unwatched = None;
        let (tx, rx) = channel();
        let c = ctx.clone();
        let Ok(mut w) = notify::recommended_watcher(move |r: notify::Result<notify::Event>| {
            // a change only: reading the folder (which every reload does) reports an access, and reacting to that read it
            // again and again (28 frames a second for as long as Minos was open)
            if r.is_ok_and(|e| folder_changed(&e.kind)) {
                let _ = tx.send(());
                c.request_repaint();
            }
        }) else {
            return;
        };
        if w.watch(&dir, RecursiveMode::NonRecursive).is_ok() {
            self.watch = Some(Watch { path: dir, _watcher: w, rx });
        }
    }

    /// Reload when the filesystem changed under us, and take listings that came in late. True while a listing is still on
    /// its way.
    fn poll_watch(&mut self, hidden: bool) -> bool {
        let mut dirty = false;
        if let Some(w) = &self.watch {
            while w.rx.try_recv().is_ok() {
                dirty = true;
            }
        }
        let sort = self.sort;
        let t = &mut self.tabs[self.active];
        t.poll_search();
        if dirty && t.results.is_none() {
            t.reload(sort, hidden);
        }
        let mut waiting = false;
        for t in &mut self.tabs {
            waiting |= t.poll_listing(sort);
        }
        waiting
    }

    fn saved(&self) -> Vec<SavedTab> {
        self.tabs.iter().map(|t| SavedTab { path: t.dir(), pinned: t.tab.pinned }).collect()
    }
}

fn is_image(p: &Path) -> bool {
    matches!(p.extension().map(|e| e.to_string_lossy().to_lowercase()).as_deref(), Some("png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp"))
}

/// Opens a file with its default app, through the operating system's app launcher where it has one (opener.rs).
fn open_with_system(path: &Path) {
    // a test only notes what would open
    #[cfg(test)]
    out_of_archive_tests::OPENED.lock().unwrap().push(path.to_path_buf());
    #[cfg(not(test))]
    minos_core::opener::open(path);
}

fn rgb(c: [u8; 3]) -> Color32 {
    Color32::from_rgb(c[0], c[1], c[2])
}

struct Ctx<'a> {
    st: &'a State,
    links: &'a [Link],
    reports: &'a BTreeMap<String, Report>,
    drives: &'a cloudside::CloudDrives,
    clip_has: bool,
    pi: usize,
}

const RENAME_ID: &str = "minos-rename";
const CUT_ID: &str = "minos-cut";
/// How opaque a cut item's icon is drawn.
const CUT_OPACITY: f32 = 0.4;

/// Whether `p` is cut (waiting to be pasted somewhere).
fn is_cut(ctx: &egui::Context, p: &Path) -> bool {
    ctx.data(|d| d.get_temp::<Arc<std::collections::HashSet<PathBuf>>>(egui::Id::unique(CUT_ID))).is_some_and(|s| s.contains(p))
}
const RENAME_RESULT_ID: &str = "minos-rename-result";

/// If `e` is being renamed, shows the editor in place of its name and returns true. Enter keeps
/// the new name, Esc, a click elsewhere or another window drops it (the outcome goes to the App through the egui data, see `ui`).
fn inline_rename(ui: &mut egui::Ui, pal: &Palette, e: &Entry) -> bool {
    let ctx = ui.ctx().clone();
    let Some(mut d) = ctx.data(|d| d.get_temp::<Option<RenameDlg>>(egui::Id::unique(RENAME_ID))).flatten().filter(|d| d.path == e.path)
    else {
        return false;
    };
    ctx.data_mut(|d| d.insert_temp(egui::Id::unique("minos-rename-seen"), true));
    let id = egui::Id::unique(("minos-rename-edit", e.path.clone()));
    if d.fresh {
        // select the name without its extension, like other file managers
        let stem = if e.is_dir {
            d.text.chars().count()
        } else {
            std::path::Path::new(&d.text).file_stem().map(|s| s.to_string_lossy().chars().count()).unwrap_or(0).max(1)
        };
        let mut state = egui::TextEdit::load_state(&ctx, id).unwrap_or_default();
        state.cursor.set_char_range(Some(egui::text::CCursorRange::two(egui::text::CCursor::new(0), egui::text::CCursor::new(stem))));
        state.store(&ctx, id);
        // Focus before the field is drawn: egui collapses a selection in a field that does not have focus (it owns the
        // keyboard's text input only while focused), so focusing it afterwards left the cursor at the end of "New Folder" and
        // typing was added to the name instead of replacing it (2026-11-08).
        ctx.memory_mut(|m| m.request_focus(id));
    }
    let r = ui.add(egui::TextEdit::singleline(&mut d.text).id(id).desired_width(ui.available_width().max(80.0)).text_color(pal.text));
    if d.fresh {
        d.fresh = false;
    }
    let (esc, enter, window_unfocused) =
        ui.input(|i| (i.key_pressed(egui::Key::Escape), i.key_pressed(egui::Key::Enter), i.viewport().focused == Some(false)));
    // Only Enter keeps the new name. Esc, a click anywhere else, or switching to another window drops it,
    // so a stray keypress can never rename something by accident.
    let result = if enter && r.lost_focus() {
        Some(Some((d.path.clone(), d.text.clone())))
    } else if esc || r.lost_focus() || window_unfocused {
        Some(None)
    } else {
        None
    };
    if let Some(res) = result {
        ctx.data_mut(|data| data.insert_temp(egui::Id::unique(RENAME_RESULT_ID), res));
    }
    ctx.data_mut(|data| data.insert_temp(egui::Id::unique(RENAME_ID), Some(d)));
    true
}

/// Selection, drag source, drop target and context menu shared by both views.
#[allow(clippy::too_many_arguments)]
fn entry_interact(
    ctx: &egui::Context,
    r: &egui::Response,
    e: &Entry,
    pos: usize,
    order: &[usize],
    shown: &[Entry],
    selected: &mut BTreeSet<PathBuf>,
    anchor: &mut Option<usize>,
    cx: &Ctx,
    actions: &mut Vec<Action>,
) {
    if r.clicked() || r.secondary_clicked() {
        actions.push(Action::Focus(cx.pi));
        let m = ctx.input(|i| i.modifiers);
        // A click on the name of an item that was already selected renames it, as in Windows and macOS, unless
        // a second click follows quickly (that is a double click, and opens it). So the rename waits a moment.
        let was_only_selected = selected.len() == 1 && selected.contains(&e.path);
        let now = ctx.input(|i| i.time);
        let pending_id = egui::Id::unique("minos-rename-pending");
        if r.clicked() {
            ctx.data_mut(|d| d.remove::<(PathBuf, f64)>(pending_id));
            if !m.shift && !m.command && was_only_selected && e.usage.is_none() {
                let on_name = ctx
                    .data(|d| d.get_temp::<Rect>(egui::Id::unique(("minos-name-rect", e.path.clone()))))
                    .zip(r.interact_pointer_pos())
                    .map(|(rect, p)| rect.contains(p))
                    .unwrap_or(false);
                if on_name {
                    ctx.data_mut(|d| d.insert_temp(pending_id, (e.path.clone(), now)));
                }
            }
        }
        if r.secondary_clicked() && selected.contains(&e.path) {
            // keep the existing multi-selection for the context menu
        } else if m.shift && anchor.is_some() {
            let a = anchor.unwrap().min(order.len().saturating_sub(1));
            let (lo, hi) = (a.min(pos), a.max(pos));
            selected.clear();
            for &i in &order[lo..=hi] {
                selected.insert(shown[i].path.clone());
            }
        } else if m.command && r.clicked() {
            if !selected.remove(&e.path) {
                selected.insert(e.path.clone());
            }
            *anchor = Some(pos);
        } else {
            selected.clear();
            selected.insert(e.path.clone());
            *anchor = Some(pos);
        }
    }
    if r.double_clicked() {
        ctx.data_mut(|d| d.remove::<(PathBuf, f64)>(egui::Id::unique("minos-rename-pending")));
        if e.is_dir || archive::opens(&e.path) {
            actions.push(Action::Go(cx.pi, e.path.clone()));
        } else {
            actions.push(Action::OpenFile(e.path.clone()));
        }
    }
    if r.middle_clicked() && e.is_dir {
        actions.push(Action::OpenTab(cx.pi, e.path.clone()));
    }
    if r.drag_started() && e.usage.is_none() {
        if !selected.contains(&e.path) {
            selected.clear();
            selected.insert(e.path.clone());
        }
        egui::DragAndDrop::set_payload(ctx, DragPaths(selected.iter().cloned().collect()));
    }
    if e.is_dir {
        if r.dnd_hover_payload::<DragPaths>().is_some_and(|p| fileops::drop_allowed(&p.0, &e.path)) {
            ctx.layer_painter(r.layer_id).rect_stroke(
                r.interact_rect,
                6,
                egui::Stroke::new(2.0, accent_colour()),
                egui::StrokeKind::Inside,
            );
        }
        if let Some(p) = drop_on(r, &e.path, Opens::In(cx.pi)) {
            actions.push(Action::Move(p, e.path.clone()));
        }
    }

    let targets: Vec<PathBuf> = if selected.contains(&e.path) { selected.iter().cloned().collect() } else { vec![e.path.clone()] };
    r.context_menu(|ui| menu::show(ui, r.id, |ui| file_entries(ui, e, &targets, shown, selected, cx, actions)));
}

/// What can be done with `targets`, of which `e` is the one that was clicked: the right-click menu's entries, and those of the list of
/// all actions (palette.rs).
pub(crate) fn file_entries(
    ui: &mut menu::Menu,
    e: &Entry,
    targets: &[PathBuf],
    shown: &[Entry],
    selected: &BTreeSet<PathBuf>,
    cx: &Ctx,
    actions: &mut Vec<Action>,
) {
    // nothing is cut out of the trash, and nothing pasted or made in it; what is in it keeps its name: its record is found by that
    let in_bin = in_trash_tree(&e.path);
    if e.is_dir {
        if ui.entry("Open") {
            actions.push(Action::Go(cx.pi, e.path.clone()));
        }
        if ui.entry("Open in new tab") {
            actions.push(Action::OpenTab(cx.pi, e.path.clone()));
        }
    } else {
        if ui.entry("Open") {
            actions.push(Action::OpenFile(e.path.clone()));
        }
        // only for a file you have marked as runnable (double-click never runs anything)
        let runnable = || match places::may_stall(&e.path) {
            true => probe(ui.ui, RUN_PROBES_ID, &e.path, (e.size, e.modified), run::runnable).unwrap_or(false),
            false => run::runnable(&e.path),
        };
        if e.usage.is_none() && !archive::inside(&e.path) && runnable() && ui.entry("Run in terminal") {
            actions.push(Action::RunInTerminal(e.path.clone()));
        }
        // one file at a time, on this computer (not inside an archive, not a cloud file not downloaded yet)
        let local = !matches!(drive_avail(cx.st, e), Some(cloud::Avail::Cloud | cloud::Avail::Partial));
        let one = targets.len() == 1 && e.usage.is_none() && !archive::inside(&e.path) && local;
        for (way, name, what) in [
            (
                throwaway::Way::Open,
                "Open in a throwaway guest",
                "For files you don't trust. Opens in a sealed guest that's deleted when you close it.",
            ),
            (
                throwaway::Way::OpenWithInternet,
                "Open in a throwaway guest with internet",
                "The same, but the file can load anything from the internet. Asks for your password.",
            ),
            (
                throwaway::Way::HarmlessCopy,
                "Make a harmless copy",
                "For files you don't trust. Saves a copy next to it with only pictures of its pages, safe to keep and share.",
            ),
            (
                throwaway::Way::HarmlessCopyWithText,
                "Make a harmless copy with text",
                "The same, but searchable. The text is recognized from the pictures and can have mistakes, so rely on the pictures.",
            ),
        ] {
            // (in the Trash there is no room for a copy)
            let fits = one && !(in_bin && way.copies());
            if fits && throwaway::offers(&e.name, way) && ui.entry_if(true, name, what) {
                actions.push(Action::ToGuest(e.path.clone(), way));
            }
        }
        if one && !in_bin {
            privacy_menu(ui, e, actions);
        }
    }
    if ui.entry_if(true, "Quick look", "Space") {
        actions.push(Action::Look);
    }
    ui.line();
    if !in_bin && ui.entry("Cut") {
        actions.push(Action::Cut(targets.to_vec()));
    }
    if ui.entry("Copy") {
        actions.push(Action::Copy(targets.to_vec()));
    }
    if !in_bin && ui.entry_if(cx.clip_has, "Paste", "") {
        actions.push(Action::Paste(cx.pi));
    }
    if !in_bin && ui.entry(if targets.len() == 1 { "Rename" } else { "Rename…" }) {
        actions.push(Action::rename(targets.to_vec()));
    }
    if in_bin {
        if in_trash(&e.path) && ui.entry("Restore") {
            actions.push(Action::Restore(targets.to_vec()));
        }
        if ui.entry("Delete") {
            actions.push(Action::DeleteForGood(targets.to_vec()));
        }
    } else if ui.entry("Move to trash") {
        actions.push(Action::Trash(targets.to_vec()));
    }
    if !in_bin && e.usage.is_none() && ui.entry_if(true, "Add to drawer", "Ctrl+D") {
        actions.push(Action::IntoDrawer(targets.to_vec()));
    }
    if ui.entry("Copy path") {
        actions.push(Action::CopyPath(e.path.clone()));
    }
    if !in_bin && e.usage.is_none() && !archive::inside(&e.path) && ui.entry("Apps using it") {
        actions.push(Action::UsedBy(targets.to_vec()));
    }
    if e.usage.is_none() && !archive::inside(&e.path) && ui.entry("Properties") {
        actions.push(Action::Properties(cx.pi));
    }
    let avail = drive_avail(cx.st, e);
    if matches!(avail, Some(cloud::Avail::Failed)) && ui.entry("Retry sync") {
        actions.push(Action::RetrySync(e.path.clone()));
    }
    if matches!(avail, Some(cloud::Avail::Cloud | cloud::Avail::Partial))
        && ui.entry_if(true, "Download to your computer", "Keeps a copy here so it opens right away and works offline")
    {
        actions.push(Action::Download(targets.to_vec()));
    }
    // Archives (7-Zip): extract from one, or compress the selection into one.
    if e.usage.is_none() && !places::is_this_pc(&e.path) && !in_bin {
        let inside = archive::inside(&e.path);
        if !e.is_dir && archive::opens(&e.path) {
            ui.line();
            if ui.entry("Extract here") {
                actions.push(Action::ExtractHere(targets.to_vec()));
            }
            if ui.entry("Extract to a new folder") {
                actions.push(Action::ExtractTo(targets.to_vec()));
            }
        } else if inside {
            ui.line();
            if ui.entry("Extract to a new folder") {
                actions.push(Action::ExtractTo(targets.to_vec()));
            }
        } else {
            ui.line();
            ui.sub("Compress to", |ui| {
                if ui.entry("ZIP") {
                    actions.push(Action::Compress(targets.to_vec(), Format::Zip));
                }
                if ui.entry("7z") {
                    actions.push(Action::Compress(targets.to_vec(), Format::SevenZ));
                }
            });
            convert_menu(ui, cx.st, shown, targets, actions);
        }
    }
    // one's own actions (Menu > Settings)
    if e.usage.is_none() && !in_bin && !targets.iter().any(|t| archive::inside(t)) {
        let chosen = || shown.iter().filter(|s| targets.contains(&s.path)).map(|s| (s.name.as_str(), s.is_dir));
        let fit: Vec<&OwnAction> = cx.st.own_actions.iter().filter(|a| a.is_for(chosen())).collect();
        if !fit.is_empty() {
            ui.line();
        }
        for a in fit {
            if ui.entry_if(true, a.name.trim(), &a.command) {
                actions.push(Action::Own(a.clone(), targets.to_vec()));
            }
        }
    }
    ui.line();
    if tagging::takes_tags(e, in_bin) {
        let files: Vec<&Entry> =
            if selected.contains(&e.path) { shown.iter().filter(|s| selected.contains(&s.path)).collect() } else { vec![e] };
        tagging::submenu(ui, &files, &cx.st.known_tags, actions);
    }
    if e.is_dir {
        ui.sub("Folder color", |ui| {
            for c in yggdrasil_tags::Colour::ALL {
                if ui.colored(c.default_name(), rgb(c.rgb())) {
                    actions.push(Action::SetColor(e.path.clone(), Some(c.rgb())));
                }
            }
            if ui.entry("Clear") {
                actions.push(Action::SetColor(e.path.clone(), None));
            }
        });
        let fav = cx.st.favorites.contains(&e.path);
        if ui.entry(if fav { "Remove from favorites" } else { "Add to favorites" }) {
            actions.push(Action::ToggleFav(e.path.clone()));
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Look and feel, after EdenExplorer: icon toolbar, breadcrumb address bar, purple tabs,
// a sidebar of Places / Favorites / Storage (with usage bars), and a "This PC" view.
// ---------------------------------------------------------------------------------------------

fn png(picture: &egui::ColorImage) -> std::io::Result<Vec<u8>> {
    let [w, h] = picture.resolution().map(|n| n as u32);
    let px = picture.pixels().iter().flat_map(|p| p.to_srgba_unmultiplied()).collect();
    let mut out = std::io::Cursor::new(vec![]);
    let img = image::RgbaImage::from_raw(w, h, px).ok_or(std::io::ErrorKind::InvalidData)?;
    img.write_to(&mut out, image::ImageFormat::Png).map_err(std::io::Error::other)?;
    Ok(out.into_inner())
}

fn icon_button(ui: &mut egui::Ui, pal: &Palette, icon: Icon, tip: &str, enabled: bool, active: bool) -> egui::Response {
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, resp) = ui.allocate_exact_size(vec2(30.0, 30.0), sense);
    let r = CornerRadius::same(8);
    if active {
        ui.painter().rect_filled(rect, r, pal.select);
    } else if enabled && resp.hovered() {
        ui.painter().rect_filled(rect, r, pal.hover);
    }
    let col = if enabled { pal.text } else { pal.dim.gamma_multiply(0.45) };
    icons::paint(ui.painter(), rect.shrink(7.0), icon, col);
    // a button to screen readers, named as its tooltip
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, tip));
    resp.on_hover_text(tip)
}

/// A file or folder of the list or the gallery to screen readers: an item named after it, selected or not, what kind it is (and
/// its size) the description. Nothing is done while no screen reader listens.
fn item_for_readers(r: &egui::Response, e: &Entry, selected: bool) {
    r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::ListBoxOption, true, &e.name));
    r.ctx.accesskit_node_builder(r.id, |node| {
        node.set_selected(selected);
        let mut about = listing::type_name(e);
        if !e.is_dir {
            about = format!("{about}, {}", listing::human_size(e.size));
        }
        if !e.tags.is_empty() {
            about = format!("{about}, tagged {}", e.tags.join(", "));
        }
        node.set_description(about);
    });
}

/// The list or gallery's place to screen readers: a list of the folder's items, more than one of which can be selected.
fn files_for_readers(ui: &egui::Ui) {
    ui.ctx().accesskit_node_builder(ui.unique_id(), |node| {
        node.set_role(egui::Role::ListBox);
        node.set_label("Files");
        node.set_multiselectable();
    });
}

/// Where a table begins, and how much was drawn before it (the edges of the side bar and the preview pane have the same shape).
fn before_table(ui: &egui::Ui) -> (egui::Pos2, usize) {
    (ui.cursor().min, ui.ctx().viewport(|v| v.this_pass.widgets.get_layer(ui.layer_id()).count()))
}

/// The edges to drag between the columns of an egui_extras table, which gives them no name of its own. `before`: what `before_table` said,
/// `columns` the ones that have an edge at their right. (Their ids are the table's own: they are known by their shape, as narrow as
/// the mouse needs and as high as the table, heading and all.)
fn edges_for_readers<'a>(ui: &egui::Ui, pi: usize, before: (egui::Pos2, usize), columns: impl Iterator<Item = &'a str>) {
    let (layer, wide) = (ui.layer_id(), 2.0 * ui.style().interaction.resize_grab_radius_side + 1.0);
    let (at, drawn) = before;
    let edge =
        |w: &egui::WidgetRect| w.sense == Sense::click_and_drag() && w.rect.width() <= wide && w.rect.top() <= at.y && w.rect.left() > at.x;
    let mut edges: Vec<(f32, egui::Id)> = ui
        .ctx()
        .viewport(|v| v.this_pass.widgets.get_layer(layer).skip(drawn).filter(|w| edge(w)).map(|w| (w.rect.left(), w.id)).collect());
    edges.sort_by(|a, b| a.0.total_cmp(&b.0));
    edges.dedup_by_key(|e| e.1);
    stop::past(ui, pi, &edges.iter().map(|e| e.1).collect::<Vec<_>>());
    for ((_, id), name) in edges.into_iter().zip(columns) {
        ui.ctx().accesskit_node_builder(id, |node| {
            node.set_role(egui::Role::Splitter);
            node.set_label(format!("Right edge of {name}"));
            node.set_description("Double-click to fit the column to its contents");
        });
    }
}

/// A folder by its place alone, as the tabs show it: the icon theme's, or drawn without one.
pub(crate) fn folder_icon(p: &egui::Painter, pal: &Palette, dir: &Path, rect: Rect) {
    let name = dir.file_name().map(|n| n.to_string_lossy()).unwrap_or_default();
    if !sysicon::paint(p, rect, &sysicon::folder_names(&name)) {
        icons::paint(p, rect, Icon::Folder, pal.folder);
    }
}

fn entry_icon(ui: &mut egui::Ui, pal: &Palette, st: &State, e: &Entry, size: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
    paint_entry_icon(ui.painter(), pal, st, e, rect);
}

/// A listing entry's icon. Only folders take a colour (the accent, or their own); a file always shows its own type's icon. Large
/// icons carry the file's extension.
fn paint_entry_icon(p: &egui::Painter, pal: &Palette, st: &State, e: &Entry, rect: Rect) {
    let tint = st.color_for(&e.path).map(rgb);
    if e.usage.is_some() {
        icons::paint(p, rect, Icon::Drive, pal.drive);
        return;
    }
    if e.is_dir {
        if !(tint.is_none() && sys_entry_icon(p, rect, e)) {
            icons::paint(p, rect, Icon::Folder, tint.unwrap_or(pal.folder));
        }
        return;
    }
    if !sys_entry_icon(p, rect, e) {
        let icon = if archive::is_archive_name(&e.path) { Icon::Archive } else { Icon::File };
        icons::paint(p, rect, icon, if icon == Icon::Archive { pal.amber } else { pal.file });
    }
    if rect.width() >= 40.0 {
        if let Some(ext) =
            e.path.extension().map(|x| x.to_string_lossy().to_uppercase()).filter(|x| !x.is_empty() && x.chars().count() <= 5)
        {
            let font = egui::FontId::proportional((rect.width() * 0.16).clamp(8.0, 13.0));
            let g = p.layout_no_wrap(ext, font, Color32::WHITE);
            let pad = vec2(4.0, 1.5);
            let at = pos2(rect.center().x, rect.top() + rect.height() * 0.3);
            let bg = Rect::from_center_size(at, g.size() + pad * 2.0);
            p.rect_filled(bg, CornerRadius::same(4), Color32::from_black_alpha(150));
            p.galley(bg.min + pad, g, Color32::WHITE);
        }
    }
}

/// The system theme's icon for a listing entry (a tinted folder keeps the drawn one, so its colour still shows).
fn sys_entry_icon(p: &egui::Painter, rect: Rect, e: &Entry) -> bool {
    let name = e.path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    if e.usage.is_some() {
        false // drives keep the drawn drive icon
    } else if e.is_dir {
        sysicon::paint(p, rect, &sysicon::folder_names(&name))
    } else if archive::is_archive_name(&e.path) {
        sysicon::paint(p, rect, &["application-zip", "package-x-generic"])
    } else {
        sysicon::paint(p, rect, &sysicon::file_names(&name))
    }
}

/// Sync-status badge, drawn as shapes (no font needed).
fn paint_badge(p: &egui::Painter, center: egui::Pos2, b: Badge, pal: &Palette) {
    let center = egui::pos2(p.round_to_pixel_center(center.x), p.round_to_pixel_center(center.y));
    let (fill, kind) = match b {
        Badge::Synced => (pal.green, 0),
        Badge::SizeOnly => (pal.amber, 1),
        Badge::Problem => (pal.red, 2),
        Badge::Unverified => (pal.dim, 3),
        Badge::ContainsLink => (Color32::from_rgb(110, 150, 220), 3),
    };
    p.circle_filled(center, 6.5, fill);
    let w = egui::Stroke::new(1.6, Color32::WHITE);
    match kind {
        0 => {
            p.add(egui::Shape::line(vec![center + vec2(-3.0, 0.2), center + vec2(-0.8, 2.6), center + vec2(3.2, -2.4)], w));
        }
        1 => {
            p.line_segment([center + vec2(0.0, -3.4), center + vec2(0.0, 0.6)], w);
            p.circle_filled(center + vec2(0.0, 3.0), 1.0, Color32::WHITE);
        }
        2 => {
            p.line_segment([center + vec2(-2.6, -2.6), center + vec2(2.6, 2.6)], w);
            p.line_segment([center + vec2(2.6, -2.6), center + vec2(-2.6, 2.6)], w);
        }
        _ => {
            p.circle_filled(center, 1.6, Color32::WHITE);
        }
    }
}

/// Proton Drive file status: only for files under rclone's mount (a file in the folder of a drive that is off is on this computer
/// only), and only when Settings has it on.
fn drive_avail(st: &State, e: &Entry) -> Option<cloud::Avail> {
    if !st.drive_status || e.usage.is_some() {
        return None;
    }
    let root = st.proton_mount.as_ref().filter(|r| e.path.starts_with(r))?;
    if e.is_dir {
        cloud::folder_availability(root, &e.path)
    } else {
        cloud::availability(root, &e.path, e.size)
    }
}

/// Whether all of a file is on this computer. What is only in a cloud drive is downloaded by being read.
fn is_here(cx: &Ctx, e: &Entry) -> bool {
    let avail = match cx.st.proton_mount.as_ref().filter(|root| e.path.starts_with(root)) {
        Some(root) => cloud::availability(root, &e.path, e.size),
        None => cx.drives.avail(&e.path, e.size),
    };
    !matches!(avail, Some(cloud::Avail::Cloud | cloud::Avail::Partial))
}

/// The Status column's marks, like Windows: a green ring with a check = on this computer; a blue cloud outline = in Proton Drive
/// (a partly downloaded file counts as in the cloud until it is whole).
fn paint_avail(p: &egui::Painter, center: egui::Pos2, a: cloud::Avail, pal: &Palette) {
    // on a pixel's centre, so the marks inside a circle sit in its middle (a centre between pixels shifted them half a pixel)
    let center = egui::pos2(p.round_to_pixel_center(center.x), p.round_to_pixel_center(center.y));
    let w = |c: Color32| egui::Stroke::new(1.6, c);
    match a {
        cloud::Avail::Local => {
            p.circle_stroke(center, 7.0, w(pal.green));
            p.add(egui::Shape::line(vec![center + vec2(-3.2, 0.2), center + vec2(-0.9, 2.8), center + vec2(3.4, -2.6)], w(pal.green)));
        }
        cloud::Avail::Syncing => {
            // two half circles chasing each other, each ending in an arrow head
            let blue = Color32::from_rgb(70, 130, 220);
            for sign in [1.0f32, -1.0] {
                let pt = |deg: f32| {
                    let t = deg.to_radians();
                    center + vec2(t.cos(), -t.sin()) * 5.6 * sign
                };
                let arc: Vec<egui::Pos2> = (0..=12).map(|k| pt(160.0 - 125.0 * k as f32 / 12.0)).collect();
                let tip = pt(28.0);
                let back = pt(46.0);
                let dir = (tip - back).normalized();
                let side = vec2(-dir.y, dir.x);
                p.add(egui::Shape::line(arc, w(blue)));
                p.add(egui::Shape::line(vec![tip - dir * 3.2 + side * 2.6, tip + dir * 0.6, tip - dir * 3.2 - side * 2.6], w(blue)));
            }
        }
        cloud::Avail::Failed => {
            let red = Color32::from_rgb(205, 60, 50);
            p.circle_filled(center, 7.0, red);
            p.line_segment([center + vec2(-2.8, -2.8), center + vec2(2.8, 2.8)], w(Color32::WHITE));
            p.line_segment([center + vec2(2.8, -2.8), center + vec2(-2.8, 2.8)], w(Color32::WHITE));
        }
        cloud::Avail::Partial | cloud::Avail::Cloud => {
            let blue = Color32::from_rgb(70, 130, 220);
            const CLOUD: &[(f32, f32)] = &[
                (6.8, 1.0),
                (6.9, 1.3),
                (6.9, 1.6),
                (6.9, 2.0),
                (6.8, 2.3),
                (6.7, 2.6),
                (6.6, 2.9),
                (6.5, 3.1),
                (6.3, 3.4),
                (6.1, 3.6),
                (5.9, 3.9),
                (5.6, 4.1),
                (5.3, 4.2),
                (5.1, 4.4),
                (4.8, 4.5),
                (4.5, 4.5),
                (4.2, 4.6),
                (-3.8, 4.6),
                (-4.1, 4.6),
                (-4.4, 4.5),
                (-4.7, 4.5),
                (-5.0, 4.3),
                (-5.3, 4.2),
                (-5.6, 4.0),
                (-5.8, 3.8),
                (-6.0, 3.6),
                (-6.2, 3.4),
                (-6.4, 3.1),
                (-6.5, 2.8),
                (-6.7, 2.5),
                (-6.7, 2.2),
                (-6.8, 1.9),
                (-6.8, 1.6),
                (-6.8, 1.3),
                (-6.7, 1.0),
                (-6.7, 0.7),
                (-6.5, 0.4),
                (-6.4, 0.1),
                (-6.2, -0.2),
                (-6.0, -0.4),
                (-5.8, -0.6),
                (-5.6, -0.8),
                (-5.3, -1.0),
                (-5.0, -1.1),
                (-4.7, -1.2),
                (-4.4, -1.3),
                (-4.3, -1.7),
                (-4.2, -2.1),
                (-4.0, -2.5),
                (-3.9, -2.9),
                (-3.6, -3.2),
                (-3.4, -3.6),
                (-3.1, -3.9),
                (-2.8, -4.1),
                (-2.4, -4.4),
                (-2.0, -4.5),
                (-1.6, -4.7),
                (-1.2, -4.8),
                (-0.8, -4.9),
                (-0.4, -4.9),
                (0.0, -4.9),
                (0.4, -4.8),
                (0.8, -4.7),
                (1.2, -4.5),
                (1.6, -4.4),
                (1.9, -4.1),
                (2.3, -3.9),
                (2.6, -3.6),
                (2.8, -3.2),
                (3.1, -2.9),
                (3.2, -2.5),
                (3.4, -2.1),
                (3.5, -1.7),
                (3.9, -1.4),
                (4.2, -1.4),
                (4.5, -1.3),
                (4.8, -1.2),
                (5.1, -1.1),
                (5.4, -1.0),
                (5.7, -0.8),
                (5.9, -0.6),
                (6.1, -0.4),
                (6.3, -0.2),
                (6.5, 0.1),
                (6.6, 0.4),
                (6.8, 0.7),
                (6.8, 1.0),
            ];
            let path: Vec<egui::Pos2> = CLOUD.iter().map(|&(x, y)| center + vec2(x, y) * 0.95 - vec2(0.0, 1.2)).collect();
            p.add(egui::Shape::closed_line(path, w(blue)));
        }
    }
}

fn avail_tip(a: cloud::Avail) -> &'static str {
    match a {
        cloud::Avail::Local => "On your computer and in Proton Drive",
        cloud::Avail::Partial => "Partly downloaded. The rest downloads when you open it.",
        cloud::Avail::Cloud => "Only in Proton Drive. Downloads when you open it.",
        cloud::Avail::Syncing => "Syncing to Proton Drive",
        cloud::Avail::Failed => "Couldn't sync to Proton Drive (for a folder, something inside it). Right-click it and choose Retry sync.",
    }
}

fn badge_tip(b: Badge) -> &'static str {
    match b {
        Badge::Synced => "Synced with Proton Drive (contents verified)",
        Badge::SizeOnly => "Same size as in Proton Drive, but the contents couldn't be verified",
        Badge::Problem => "Doesn't match Proton Drive (see Verify now)",
        Badge::Unverified => "Linked to Proton Drive, not verified yet",
        Badge::ContainsLink => "Contains a folder linked to Proton Drive",
    }
}

fn name_text(e: &Entry, st: &State, pal: &Palette) -> RichText {
    let mut t = RichText::new(&e.name).color(pal.text);
    if let Some(c) = st.color_for(&e.path) {
        t = t.color(rgb(c));
    }
    t
}

fn tab_title(dir: &Path, layout: yggdrasil_conf::DesktopLayout) -> String {
    if places::is_this_pc(dir) {
        return places::pc_name();
    }
    if let Some(name) = places::disk_name(dir) {
        return name;
    }
    // The dock's Trash opens the home trash's folder, a line in it that of another drive.
    if let Some(root) = fileops::trash_of(dir).filter(|_| fileops::is_trash_folder(dir)) {
        return trash::name(&root, layout.trash_name());
    }
    dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| dir.to_string_lossy().into_owned())
}

/// How high a tab is, and the row of the title bar they stand in.
const TAB: f32 = 32.0;

/// The widest a tab is, and the narrowest, in a strip that is full.
const TAB_MOST: f32 = 230.0;
const TAB_LEAST: f32 = 88.0;

/// `words` in one line of `room`, its end cut off with an ellipsis when it is longer.
fn one_line(ui: &egui::Ui, words: String, size: f32, color: Color32, room: f32) -> Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::simple_singleline(words, FontId::proportional(size), color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(room.max(0.0));
    ui.painter().layout_job(job)
}

/// A pane's tabs. `beside`: what stays free at the strip's end.
fn tab_strip(
    ui: &mut egui::Ui,
    (pi, pane): (usize, &Pane),
    beside: f32,
    pal: &Palette,
    layout: yggdrasil_conf::DesktopLayout,
    actions: &mut Vec<Action>,
) {
    // (as high as the tabs from the start: in a lower one, which the title bar centers, they would hang below its middle)
    ui.allocate_ui_with_layout(vec2(ui.available_width(), TAB), Layout::left_to_right(Align::Center), |ui| {
        ui.spacing_mut().item_spacing = vec2(3.0, 0.0);
        // what a tab has beside its name; and its name, cut off where the tabs do not all fit (the New tab button is behind them)
        let around = |t: &TabView| 10.0 + 18.0 + 6.0 + if t.tab.pinned { 14.0 } else { 0.0 } + 8.0 + 20.0 + 6.0;
        let name = |t: &TabView, most: f32| one_line(ui, tab_title(&t.dir(), layout), 13.5, pal.text, most - around(t));
        let all: f32 = pane.tabs.iter().map(|t| around(t) + name(t, TAB_MOST).size().x + 3.0).sum();
        let room = ui.available_width() - 30.0 - beside;
        let most = if all <= room { TAB_MOST } else { (room / pane.tabs.len() as f32 - 3.0).clamp(TAB_LEAST, TAB_MOST) };
        let names: Vec<_> = pane.tabs.iter().map(|t| name(t, most)).collect();
        for i in 0..pane.tabs.len() {
            let t = &pane.tabs[i];
            let dir = t.dir();
            let galley = names[i].clone();
            let w = around(t) + galley.size().x;
            let (rect, resp) = ui.allocate_exact_size(vec2(w, TAB), Sense::click_and_drag());
            let active = i == pane.active;
            // a tab to screen readers, named after its folder, selected while shown
            resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Tab, true, tab_title(&dir, layout)));
            resp.ctx.accesskit_node_builder(resp.id, |node| node.set_selected(active));
            // tabs can be dragged: along the strip to a new place, or out of the window into a window of their own
            resp.dnd_set_drag_payload(DragTab(pi, i));
            let after = ui.input(|inp| inp.pointer.hover_pos()).is_some_and(|p| p.x > rect.center().x);
            if resp.dnd_hover_payload::<DragTab>().is_some_and(|d| d.0 == pi && d.1 != i) {
                let x = if after { rect.right() + 1.0 } else { rect.left() - 2.0 };
                ui.painter().line_segment([pos2(x, rect.top() + 4.0), pos2(x, rect.bottom() - 4.0)], egui::Stroke::new(2.0, pal.accent));
            }
            if let Some(d) = let_go_on::<DragTab>(&resp) {
                if d.0 == pi {
                    actions.push(Action::MoveTab(pi, d.1, if after { i + 1 } else { i }));
                }
            }
            let fill = if active {
                pal.tab_active
            } else if resp.hovered() {
                pal.hover
            } else {
                Color32::TRANSPARENT
            };
            ui.painter().rect_filled(rect, CornerRadius { nw: 10, ne: 10, sw: 0, se: 0 }, fill);
            let icon = if places::is_this_pc(&dir) {
                Icon::Computer
            } else if places::is_virtual(&dir) {
                Icon::Drive
            } else {
                Icon::Folder
            };
            let icon_col = if active {
                pal.text
            } else if places::is_virtual(&dir) {
                pal.dim
            } else {
                pal.folder
            };
            let tab_rect = Rect::from_min_size(rect.min + vec2(10.0, 7.0), vec2(18.0, 18.0));
            let dir_name = dir.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            let sys_names = if places::is_virtual(&dir) { vec![] } else { sysicon::folder_names(&dir_name) };
            if sys_names.is_empty() || !sysicon::paint(ui.painter(), tab_rect, &sys_names) {
                icons::paint(ui.painter(), tab_rect, icon, icon_col);
            }
            let mut x = rect.left() + 10.0 + 18.0 + 6.0;
            if t.tab.pinned {
                icons::paint(ui.painter(), Rect::from_min_size(pos2(x - 2.0, rect.top() + 9.0), vec2(14.0, 14.0)), Icon::Pin, pal.accent);
                x += 14.0;
            }
            ui.painter().galley(pos2(x, rect.center().y - galley.size().y / 2.0), galley, pal.text);
            // close button
            let cr = Rect::from_center_size(pos2(rect.right() - 15.0, rect.center().y), vec2(18.0, 18.0));
            let cresp = ui.interact(cr, resp.id.with("close"), Sense::click());
            cresp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, "Close tab"));
            if cresp.hovered() {
                ui.painter().circle_filled(cr.center(), 9.0, pal.hover.gamma_multiply(1.6));
            }
            icons::paint(ui.painter(), cr.shrink(3.0), Icon::Close, if active { pal.text } else { pal.dim });

            if cresp.clicked() || resp.middle_clicked() {
                actions.push(Action::CloseTab(pi, i));
            } else if resp.clicked() {
                actions.push(Action::SelectTab(pi, i));
            }
            if let Some(p) = drop_on(&resp, &dir, Opens::Tab(pi, i)) {
                actions.push(Action::Move(p, dir.clone()));
            }
            let pinned = t.tab.pinned;
            resp.context_menu(|ui| {
                if ui.button(if pinned { "Unpin tab" } else { "Pin tab" }).clicked() {
                    actions.push(Action::PinTab(pi, i));
                    ui.close();
                }
                if ui.button("Close tab").clicked() {
                    actions.push(Action::CloseTab(pi, i));
                    ui.close();
                }
            });
        }
        if icon_button(ui, pal, Icon::Plus, "New tab (Ctrl+T)", true, false).clicked() {
            actions.push(Action::NewTab(pi));
        }
    });
    // a tab being dragged from this strip: its name follows the pointer, and let go outside the window it opens in a
    // window of its own (as browsers do)
    let ctx = ui.ctx().clone();
    if let Some(d) = egui::DragAndDrop::payload::<DragTab>(&ctx).filter(|d| d.0 == pi) {
        let window = ctx.viewport_rect();
        let at = ctx.input(|inp| inp.pointer.latest_pos());
        let outside = at.is_none_or(|p| !window.shrink(2.0).contains(p));
        if let (Some(at), Some(t)) = (at, pane.tabs.get(d.1)) {
            let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique("minos-tab-drag")));
            let text = if outside && pane.tabs.len() > 1 {
                format!("{}  (new window)", tab_title(&t.dir(), layout))
            } else {
                tab_title(&t.dir(), layout)
            };
            let galley = painter.layout_no_wrap(text, FontId::proportional(13.5), pal.text);
            let r = Rect::from_min_size(at + vec2(12.0, 8.0), galley.size() + vec2(16.0, 8.0));
            painter.rect_filled(r, CornerRadius::same(6), pal.tab_active);
            painter.galley(r.min + vec2(8.0, 4.0), galley, pal.text);
            ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
        }
        if ctx.input(|inp| inp.pointer.any_released()) && outside {
            actions.push(Action::DetachTab(pi, d.1));
            egui::DragAndDrop::clear_payload(&ctx);
        }
    }
}

fn crumbs(dir: &Path) -> Vec<(String, PathBuf)> {
    let mut v = vec![(places::pc_name(), places::this_pc())];
    if places::is_this_pc(dir) {
        return v;
    }
    if let Some(name) = places::disk_name(dir) {
        v.push((name, dir.to_path_buf()));
        return v;
    }
    let mut chain: Vec<PathBuf> = dir.ancestors().map(Path::to_path_buf).collect();
    chain.reverse();
    for p in chain {
        if p.as_os_str().is_empty() {
            continue;
        }
        let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| p.to_string_lossy().into_owned());
        v.push((name, p));
    }
    v
}

/// The room around a table's cells: half the item spacing on each side, so neighbouring cells are the item spacing apart as
/// the columns are fitted (`columns::fit`), and the first column's text lines up with the pane (`edge_margin(false)`). egui
/// laid tables out this way until 0.37, which gave them a margin of their own.
fn cell_margin(ui: &egui::Ui) -> egui::Margin {
    let half = ui.spacing().item_spacing / 2.0;
    egui::Margin::symmetric(half.x as i8, half.y as i8)
}

/// The address bar: clickable path segments (also drop targets); click the empty part to type a path.
fn breadcrumb(ui: &mut egui::Ui, pal: &Palette, t: &mut TabView, pi: usize, width: f32, actions: &mut Vec<Action>) {
    let (rect, bg) = ui.allocate_exact_size(vec2(width, 30.0), Sense::click());
    ui.painter().rect_filled(rect, CornerRadius::same(9), pal.field);
    ui.painter().rect_stroke(rect, CornerRadius::same(9), egui::Stroke::new(1.0, pal.border), egui::StrokeKind::Inside);

    if t.editing {
        let inner = rect.shrink2(vec2(8.0, 3.0));
        let mut child = ui.new_child(UiBuilder::new().max_rect(inner).layout(Layout::left_to_right(Align::Center)));
        // the field as tall as its text, centred in the bar (egui gives a text field a button's height at least since 0.37)
        child.spacing_mut().interact_size.y = 0.0;
        let id = egui::Id::unique(("minos-address", pi));
        if t.edit_fresh {
            // the whole path selected, ready to copy or type over; focus first, or egui drops the selection (see inline_rename)
            let mut state = egui::TextEdit::load_state(child.ctx(), id).unwrap_or_default();
            let all = egui::text::CCursorRange::two(egui::text::CCursor::new(0), egui::text::CCursor::new(t.address.chars().count()));
            state.cursor.set_char_range(Some(all));
            state.store(child.ctx(), id);
            child.ctx().memory_mut(|m| m.request_focus(id));
            t.edit_fresh = false;
        }
        let r = child.add(egui::TextEdit::singleline(&mut t.address).id(id).frame(egui::Frame::NONE).desired_width(inner.width()));
        let (enter, esc) = ui.input(|i| (i.key_pressed(egui::Key::Enter), i.key_pressed(egui::Key::Escape)));
        if r.lost_focus() || esc {
            if enter && !esc {
                let expanded = expand_address(&t.address, |k| std::env::var(k).ok());
                actions.push(Action::Go(pi, PathBuf::from(expanded)));
            }
            t.editing = false;
        }
        return;
    }

    let dir = t.dir();
    let segs = crumbs(&dir);
    let font = FontId::proportional(14.0);
    let mut galleys: Vec<_> = segs.iter().map(|(n, _)| ui.painter().layout_no_wrap(n.clone(), font.clone(), pal.text)).collect();
    let seg_w = |i: usize, name: &egui::Galley| name.size().x + 14.0 + if i == 0 { 22.0 } else { 0.0 };
    let avail = rect.width() - 20.0;
    let total =
        |from: usize| -> f32 { (from..segs.len()).map(|i| seg_w(i, &galleys[i]) + 14.0).sum::<f32>() + if from > 0 { 20.0 } else { 0.0 } };
    let mut start = 0;
    while start + 1 < segs.len() && total(start) > avail {
        start += 1;
    }
    // the folder itself is there always: as much of its name as fits
    if let (Some(last), true) = (segs.last(), start + 1 == segs.len()) {
        let room = avail - 14.0 - if start > 0 { 20.0 } else { 22.0 };
        galleys[start] = one_line(ui, last.0.clone(), 14.0, pal.text, room);
    }

    let mut x = rect.left() + 10.0;
    let cy = rect.center().y;
    if start > 0 {
        ui.painter().text(pos2(x, cy), Align2::LEFT_CENTER, "…", font.clone(), pal.dim);
        x += 20.0;
    }
    for i in start..segs.len() {
        let w = seg_w(i, &galleys[i]);
        let srect = Rect::from_min_size(pos2(x, rect.top() + 3.0), vec2(w, 24.0));
        let r = ui.interact(srect, bg.id.with(("crumb", i)), Sense::click());
        // a button to screen readers, named after the folder it goes to
        r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &segs[i].0));
        if r.hovered() {
            ui.painter().rect_filled(srect, CornerRadius::same(6), pal.hover);
        }
        let mut tx = srect.left() + 7.0;
        if i == 0 {
            icons::paint(ui.painter(), Rect::from_min_size(pos2(tx, cy - 8.0), vec2(16.0, 16.0)), Icon::Computer, pal.dim);
            tx += 22.0;
        }
        ui.painter().galley(pos2(tx, cy - galleys[i].size().y / 2.0), galleys[i].clone(), pal.text);
        if r.clicked() {
            actions.push(Action::Go(pi, segs[i].1.clone()));
        }
        if let Some(p) = drop_on(&r, &segs[i].1, Opens::In(pi)) {
            actions.push(Action::Move(p, segs[i].1.clone()));
        }
        x += w;
        if i + 1 < segs.len() {
            icons::paint(ui.painter(), Rect::from_min_size(pos2(x - 2.0, cy - 7.0), vec2(14.0, 14.0)), Icon::Chevron, pal.dim);
            x += 14.0;
        }
    }
    // the empty part of the bar to screen readers: a button that turns it into a field to type a location in, the folder shown
    // its description
    bg.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, "Type a location"));
    bg.ctx.accesskit_node_builder(bg.id, |node| node.set_description(dir.to_string_lossy()));
    if bg.clicked() {
        t.editing = true;
        t.edit_fresh = true;
        t.address = if places::is_this_pc(&dir) { String::new() } else { dir.to_string_lossy().into_owned() };
    }
}

/// The lines of the gallery: the items of each, `per_row` at most. A group begins with the empty one of its heading.
fn gallery_lines(items: usize, heads: &[usize], per_row: usize) -> Vec<std::ops::Range<usize>> {
    let mut out = vec![];
    let mut starts: Vec<usize> = heads.to_vec();
    if starts.first() != Some(&0) {
        starts.insert(0, 0);
    }
    for (n, &from) in starts.iter().enumerate() {
        if heads.contains(&from) {
            out.push(from..from);
        }
        let end = starts.get(n + 1).copied().unwrap_or(items);
        out.extend((from..end).step_by(per_row).map(|a| a..(a + per_row).min(end)));
    }
    out
}

/// Where a photo of this size is drawn in its place: in the middle, with its own shape, and not blown up.
fn photo_place(place: Rect, photo: egui::Vec2) -> Rect {
    let scale = (place.size() / photo).min_elem().min(1.0);
    Rect::from_center_size(place.center(), photo * scale)
}

/// A group's heading in the list (Group by): its name, and a line to the right.
fn group_heading(ui: &mut egui::Ui, pal: &Palette, title: &str) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 26.0), Sense::hover());
    let g = ui.painter().layout_no_wrap(title.to_string(), FontId::proportional(13.0), pal.accent);
    let y = rect.center().y;
    let end = rect.left() + 4.0 + g.size().x;
    ui.painter().galley(pos2(rect.left() + 4.0, y - g.size().y / 2.0), g, pal.accent);
    if end + 10.0 < rect.right() {
        ui.painter().hline(end + 10.0..=rect.right() - 4.0, y, egui::Stroke::new(1.0, pal.border));
    }
}

/// How wide `s` is in `font`.
fn text_width(ui: &egui::Ui, s: &str, font: &FontId) -> f32 {
    ui.painter().layout_no_wrap(s.to_string(), font.clone(), Color32::WHITE).size().x
}

/// The font's widest digit.
fn widest_digit(ui: &egui::Ui, font: &FontId) -> char {
    let w = |c: char| text_width(ui, &c.to_string(), font);
    ('0'..='9').max_by(|a, b| w(*a).total_cmp(&w(*b))).unwrap_or('0')
}

/// `s` with every digit made the `widest`: measured, it is as wide as any number of that shape can be.
fn widest_digits(s: &str, widest: char) -> String {
    s.chars().map(|c| if c.is_ascii_digit() { widest } else { c }).collect()
}

/// How wide a date with its time can be in `font`.
fn date_width(ui: &egui::Ui, font: &FontId) -> f32 {
    let digit = widest_digit(ui, font);
    fmt::widest().map(|d| text_width(ui, &widest_digits(&d, digit), font)).fold(0.0, f32::max)
}

/// A side pane's width this frame, through its `PaneDrag` kept in egui's memory under `key`: the width to save once a drag of
/// its edge has ended, else None.
fn pane_dragged(ctx: &egui::Context, key: &str, width: f32) -> Option<f32> {
    let down = ctx.input(|i| i.pointer.any_down());
    ctx.data_mut(|d| d.get_temp_mut_or_default::<minos_core::state::PaneDrag>(egui::Id::unique(key)).frame(width, down))
}

/// The preview pane's narrowest: room for the details' usual labels and a date on one line in the font in use (a larger text
/// size widens it), never under PREVIEW_MIN.
fn preview_min(ui: &egui::Ui) -> f32 {
    let font = FontId::proportional(12.5);
    let label = ["Type", "Size", "Modified", "Location", "Contains"].map(|l| text_width(ui, l, &font)).into_iter().fold(0.0, f32::max);
    let date = date_width(ui, &font);
    // the frame's margins (14 a side), the grid's gap (10), and a few points so nothing touches the edge
    (28.0 + label + 10.0 + date + 6.0).ceil().clamp(PREVIEW_MIN, PREVIEW_MAX)
}

/// The widths Date modified, Type and Size need to show the listed entries (`order` into `shown`) in full, their headings (with
/// the sort arrow) included. Measured
/// once per listing for pane `pi` and kept in egui's memory: only the distinct shapes are measured (a digit counts as the widest
/// digit, so a later "8" never gets cut), never every row on every frame.
fn fitted_widths(ui: &egui::Ui, pi: usize, shown: &[Entry], order: &[usize]) -> [f32; 3] {
    let listed = || order.iter().filter_map(|&i| shown.get(i));
    // what the listing is, cheaply: a change in it (another folder, a file added or grown, hidden items shown) measures again
    // (and so does the other clock)
    let print = listed().fold(order.len() as u64 ^ (theme::clock().len() as u64) << 32, |h, e| {
        h.rotate_left(7) ^ e.size ^ ((e.name.len() as u64) << 32) ^ u64::from(e.is_dir) ^ u64::from(e.usage.is_some()) << 1
    });
    let id = egui::Id::unique(("minos-fit", pi));
    if let Some((p, w)) = ui.ctx().data(|d| d.get_temp::<(u64, [f32; 3])>(id)) {
        if p == print {
            return w;
        }
    }
    let font = egui::TextStyle::Body.resolve(ui.style());
    let width = |s: &str| text_width(ui, s, &font);
    let digit = widest_digit(ui, &font);
    let shape = |s: &str| widest_digits(s, digit);
    // a heading: its words, and room for the sort arrow (12 px and a gap) where it sorts
    let head = |s: &str, sorts: bool| width(s) + if sorts { 12.0 + ui.spacing().item_spacing.x } else { 0.0 };
    let mut types = BTreeSet::new();
    let mut sizes = BTreeSet::new();
    for e in listed() {
        types.insert(listing::type_name(e));
        if !e.is_dir {
            sizes.insert(shape(&listing::human_size(e.size)));
        }
    }
    let date = date_width(ui, &font).max(head("Date modified", true));
    let kind = types.iter().map(|t| width(t)).fold(head("Type", false), f32::max).min(320.0);
    let size = sizes.iter().map(|s| width(s)).fold(head("Size", true), f32::max);
    // a little air after the longest text, so it never touches the next column
    let w = [date, kind, size].map(|x| (x + 12.0).ceil());
    ui.ctx().data_mut(|d| d.insert_temp(id, (print, w)));
    w
}

/// A heading of the list: a click sorts by it (where it sorts); `menu`, when given, opens on a right-click (the columns).
fn header_cell(
    ui: &mut egui::Ui,
    pal: &Palette,
    label: &str,
    key: Option<SortKey>,
    sort: Sort,
    new_sort: &mut Sort,
    menu: Option<&dyn Fn(&mut egui::Ui)>,
) {
    ui.horizontal(|ui| {
        let arrow = key.is_some_and(|k| sort.key == k);
        // the words give way to the sort arrow in a narrow column, shortened with "…"
        let room = (ui.available_width() - if arrow { 12.0 + ui.spacing().item_spacing.x } else { 0.0 }).max(0.0);
        let r = ui
            .allocate_ui(vec2(room, ui.available_height()), |ui| {
                // (one that sorts by nothing only has the menu of the right button: no stop for Tab)
                let sense = if key.is_some() { Sense::click() } else { Sense::CLICK };
                ui.add(egui::Label::new(RichText::new(label).strong().color(pal.text)).truncate().sense(sense))
            })
            .inner;
        r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::ColumnHeader, true, label));
        r.ctx.accesskit_node_builder(r.id, |node| {
            use egui::accesskit::SortDirection::{Ascending, Descending};
            node.clear_value();
            if arrow {
                node.set_sort_direction(if sort.descending { Descending } else { Ascending });
            }
        });
        if let Some(k) = key {
            if arrow {
                let (rect, _) = ui.allocate_exact_size(vec2(12.0, 12.0), Sense::hover());
                icons::paint(ui.painter(), rect, if sort.descending { Icon::SortDown } else { Icon::SortUp }, pal.text);
            }
            if r.clicked() {
                *new_sort = Sort { key: k, descending: sort.key == k && !sort.descending };
            }
        }
        if let Some(menu) = menu {
            r.context_menu(|ui| menu(ui));
        }
    });
}

/// The details list's columns, ticked where shown: the layout menu's Columns and a right-click on the list's header. Name is
/// always there (Status too, in Proton Drive folders: not a choice).
pub(crate) fn columns_menu(ui: &mut egui::Ui, st: &State, toggle: &mut dyn FnMut(ListColumn)) {
    theme::in_menu(ui, |ui| ui.label(RichText::new("Columns").small()));
    ui.add_enabled(false, egui::Checkbox::new(&mut true, "Name"));
    for c in ListColumn::CHOOSABLE {
        let mut on = st.columns.shows(c);
        if ui.checkbox(&mut on, c.label()).clicked() {
            toggle(c);
        }
    }
}

fn usage_bar(ui: &mut egui::Ui, pal: &Palette, total: u64, free: u64, width: f32) {
    let frac = listing::used_fraction(total, free);
    let (rect, _) = ui.allocate_exact_size(vec2(width, 16.0), Sense::hover());
    ui.painter().rect_filled(rect, CornerRadius::same(3), pal.border.gamma_multiply(0.5));
    let mut fill = rect;
    fill.set_width(rect.width() * frac);
    ui.painter().rect_filled(fill, CornerRadius::same(3), theme::usage_color(pal, frac));
    ui.painter().text(rect.center(), Align2::CENTER_CENTER, format!("{:.0}%", frac * 100.0), FontId::proportional(11.0), Color32::WHITE);
}

#[allow(clippy::too_many_arguments)]
fn draw_pane(
    ui: &mut egui::Ui,
    pane: &mut Pane,
    pi: usize,
    focused: bool,
    st: &State,
    cloud_ctx: (&[Link], &BTreeMap<String, Report>, &cloudside::CloudDrives),
    clip_has: bool,
    actions: &mut Vec<Action>,
) {
    // Whatever does not fit stays inside this pane instead of painting over its neighbour.
    ui.shrink_clip_rect(ui.max_rect());
    if ui.input(|i| i.pointer.any_pressed()) && ui.rect_contains_pointer(ui.max_rect()) {
        actions.push(Action::Focus(pi));
    }
    let hidden = st.show_hidden;
    let pal = palette_for(st.dark, st.accent()).translucent(st.opacity);
    let cx = Ctx { st, links: cloud_ctx.0, reports: cloud_ctx.1, drives: cloud_ctx.2, clip_has, pi };

    // with one pane the tabs are in the title strip and the navigation row runs across the window (App::ui); in split view
    // each pane has its own
    if st.split {
        // (tabs that do not fit end at the pane's edge: what is below them has the pane's width)
        let (place, _) = ui.allocate_exact_size(vec2(ui.available_width(), TAB), Sense::hover());
        tab_strip(&mut ui.new_child(UiBuilder::new().max_rect(place)), (pi, pane), 0.0, &pal, st.layout, actions);
        ui.add_space(2.0);
        topbar::nav_bar(ui, pane, pi, &pal, st, pi == 0, actions);
        ui.add_space(4.0);
    }
    topbar::command_bar(ui, pane, pi, &pal, st, clip_has, actions);
    ui.add_space(4.0);
    if drivetrash::is_home(&pane.cur().dir()) {
        drivetrash::lines(ui, &pal, st.layout.trash_name(), pi, actions);
    }

    let sort = pane.sort;
    let active = pane.active;
    let t = &mut pane.tabs[active];
    if let Some(err) = &t.error {
        ui.colored_label(pal.red, err);
        return;
    }
    if t.pending.is_some() && t.entries.is_empty() {
        // nothing flashes up for a listing that is soon in
        if t.waits() {
            let dir = t.dir();
            let what = if archive::split(&dir).is_some() { "Reading the archive" } else { "Waiting for the drive to respond" };
            ui.colored_label(pal.dim, format!("{what}: {}", dir.display()));
            ui.add_space(6.0);
            if ui.button("Cancel").clicked() {
                actions.push(if t.tab.history.can_back() { Action::Back(pi) } else { Action::Up(pi) });
            }
        }
        return;
    }

    let searching = t.results.is_some();
    let in_pc = places::is_virtual(&t.dir());
    let in_archive = archive::split(&t.dir()).is_some();
    let dir = t.dir();
    let grouping::Arranged { order, heads } = t.arranged(hidden, st.group_in(&dir));
    let TabView { entries, results, selected, anchor, cursor, .. } = t;
    // the file the arrow keys go on from (KeyNav), and where it is once it is drawn
    let on = cursor.clone().filter(|c| selected.contains(c)).or_else(|| selected.iter().next().cloned());
    let mut on_at: Option<(Rect, egui::Id)> = None;
    let shown: &[Entry] = results.as_deref().unwrap_or(entries);
    let mut new_sort = sort;
    // a keyboard move asks for its row to be scrolled into view
    let want_row: Option<usize> = ui.ctx().data_mut(|d| {
        let id = egui::Id::unique("minos-scroll-row");
        match d.get_temp::<(usize, usize)>(id) {
            Some((p, r)) if p == cx.pi => {
                d.remove::<(usize, usize)>(id);
                Some(r)
            }
            _ => None,
        }
    });

    // The list's empty space (all of it in an empty folder): registered before the rows, so a row takes its own clicks and
    // this only the clicks between and below them. Right-click opens the folder's menu (2026-11-08: there was none, so an
    // empty folder could not be pasted into with the mouse).
    let mut bg_area = ui.available_rect_before_wrap();
    bg_area.max.y -= 26.0; // the item count below the list
                           // a drag on it draws a box that selects what it covers (YGG-77)
                           // for the pointer only: no stop for Tab, nothing to screen readers (the items are the list)
    let bg = ui.interact(bg_area, ui.scope_id().with(("minos-list-bg", cx.pi)), Sense::CLICK | Sense::DRAG);
    if !searching {
        springs::list(ui.ctx(), bg_area, &dir);
    }
    let drag_scroll = drag_scrolls(ui.ctx());
    ui.ctx().data_mut(|d| d.remove::<Vec<(Rect, PathBuf)>>(egui::Id::unique(("minos-item-rects", cx.pi))));
    let read_only = in_pc || in_archive;
    let in_trash = fileops::in_trash_tree(&dir);
    let trash_full = !entries.is_empty();
    bg.context_menu(|ui| {
        if in_trash {
            // the trash: nothing is pasted or made in it; what it holds can be emptied
            if trash_full && fileops::is_trash_folder(&dir) && ui.button(st.layout.empty_trash_label()).clicked() {
                actions.push(Action::EmptyTrash(dir.clone()));
                ui.close();
            }
            undoing::menu(ui, st, actions);
            if ui.button("Refresh (F5)").clicked() {
                actions.push(Action::Reload);
                ui.close();
            }
            return;
        }
        if ui.add_enabled(clip_has && !read_only, egui::Button::new("Paste")).clicked() {
            actions.push(Action::Paste(cx.pi));
            ui.close();
        }
        undoing::menu(ui, st, actions);
        ui.separator();
        if ui.add_enabled(!read_only, egui::Button::new("New folder")).clicked() {
            actions.push(Action::NewFolder(cx.pi));
            ui.close();
        }
        if ui.add_enabled(!read_only, egui::Button::new("New file")).clicked() {
            actions.push(Action::NewFile(cx.pi));
            ui.close();
        }
        ui.separator();
        let view = st.view_in(&dir);
        if ui.selectable_label(view == ViewMode::Details, "Details view").clicked() {
            actions.push(Action::SetView(cx.pi, ViewMode::Details));
            ui.close();
        }
        if ui.selectable_label(view == ViewMode::Gallery, "Gallery view").clicked() {
            actions.push(Action::SetView(cx.pi, ViewMode::Gallery));
            ui.close();
        }
        if ui.button("Refresh (F5)").clicked() {
            actions.push(Action::Reload);
            ui.close();
        }
    });

    match st.view_in(&dir) {
        ViewMode::Details => {
            // The row, not the name, takes the clicks and drags (see entry_interact below).
            let ectx = ui.ctx().clone();
            // A Status column (like Windows) in Proton Drive folders, while Settings shows Proton Drive's marks.
            let status_col = st.drive_status && !in_archive && st.proton_mount.as_ref().is_some_and(|r| dir.starts_with(r));
            let name_cell = |ui: &mut egui::Ui, e: &Entry| {
                // (in the middle of the row, as the other columns)
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    let cut = is_cut(ui.ctx(), &e.path);
                    ui.scope(|ui| {
                        if cut {
                            ui.multiply_opacity(CUT_OPACITY);
                        }
                        entry_icon(ui, &pal, st, e, 18.0);
                    });
                    if let Some(b) = cloud::badge_for(&e.path, cx.links, cx.reports) {
                        let (rect, r) = ui.allocate_exact_size(vec2(14.0, 14.0), Sense::hover());
                        paint_badge(ui.painter(), rect.center(), b, &pal);
                        r.on_hover_text(badge_tip(b));
                    }
                    if !status_col {
                        if let Some(a) = drive_avail(cx.st, e) {
                            let (rect, r) = ui.allocate_exact_size(vec2(14.0, 14.0), Sense::hover());
                            paint_avail(ui.painter(), rect.center(), a, &pal);
                            r.on_hover_text(avail_tip(a));
                        }
                    }
                    if !inline_rename(ui, &pal, e) {
                        let name = egui::Label::new(name_text(e, st, &pal)).selectable(false);
                        let lr = if e.tags.is_empty() {
                            ui.add(name)
                        } else {
                            // a long name gives way to the dots
                            let room = ui.available_width() - tagging::dots_width(&e.tags) - ui.spacing().item_spacing.x;
                            let lr = ui.scope(|ui| {
                                ui.set_max_width(room.max(20.0));
                                ui.add(name.truncate())
                            });
                            tagging::dots_cell(ui, e, &st.known_tags, &pal);
                            lr.inner
                        };
                        ui.ctx().data_mut(|d| {
                            d.insert_temp(egui::Id::unique(("minos-name-rect", e.path.clone())), lr.rect.expand2(vec2(6.0, 4.0)))
                        });
                    }
                });
            };
            if in_pc {
                let margin = cell_margin(ui);
                let before = before_table(ui);
                let mut tb = TableBuilder::new(ui).cell_margin(margin).edge_margin(false);
                if let Some(r) = want_row {
                    tb = tb.scroll_to_row(r, None);
                }
                tb.striped(true)
                    .resizable(true)
                    .sense(Sense::CLICK | Sense::DRAG)
                    .column(Column::initial(340.0).at_least(160.0).clip(true))
                    .column(Column::initial(90.0).at_least(60.0))
                    .column(Column::initial(210.0).at_least(120.0))
                    .column(Column::remainder().at_least(110.0))
                    .header(26.0, |mut h| {
                        h.col(|ui| header_cell(ui, &pal, "Name", None, sort, &mut new_sort, None));
                        h.col(|ui| header_cell(ui, &pal, "Type", None, sort, &mut new_sort, None));
                        h.col(|ui| header_cell(ui, &pal, "Size", None, sort, &mut new_sort, None));
                        h.col(|ui| header_cell(ui, &pal, "Usage", None, sort, &mut new_sort, None));
                    })
                    .body(|mut body| {
                        files_for_readers(body.ui_mut());
                        body.rows(30.0, order.len(), |mut row| {
                            let pos = row.index();
                            let e = &shown[order[pos]];
                            row.set_selected(selected.contains(&e.path));
                            row.col(|ui| name_cell(ui, e));
                            row.col(|ui| {
                                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                    ui.label(RichText::new("Folder").color(pal.dim));
                                });
                            });
                            row.col(|ui| {
                                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                    if let Some((total, free)) = e.usage {
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(format!("{} / {}", listing::human_size(free), listing::human_size(total)))
                                                    .color(pal.dim),
                                            )
                                            .truncate(),
                                        );
                                    }
                                });
                            });
                            row.col(|ui| {
                                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                    if let Some((total, free)) = e.usage {
                                        usage_bar(ui, &pal, total, free, (ui.available_width() - 14.0).clamp(80.0, 220.0));
                                    }
                                });
                            });
                            let r = row.response();
                            item_for_readers(&r, e, selected.contains(&e.path));
                            let place = Rect::from_min_size(r.rect.min, vec2(r.rect.width(), 30.0));
                            if on.as_ref() == Some(&e.path) {
                                on_at = Some((place.expand2(vec2(0.0, 0.5 * ectx.global_style().spacing.item_spacing.y)), r.id));
                            }
                            record_item(&ectx, cx.pi, place, &e.path);
                            entry_interact(&ectx, &r, e, pos, &order, shown, selected, anchor, &cx, actions);
                        });
                    });
                edges_for_readers(ui, pi, before, ["Name", "Type", "Size"].into_iter());
            } else {
                // The chosen columns, all of them and in their order after Name, at any width: in a narrow pane (the preview
                // pane open, split view) they all give up room alike rather than some going. Until 2026-11-26 a pane under
                // 560 points kept only Name and Size, and a wider one could push Size past its right edge.
                let cols = st.columns.shown(status_col);
                // the table's rows: each item (its place in `order`), with a group's heading before its first item (Group by)
                let rows: Vec<(usize, bool)> = (0..order.len())
                    .flat_map(|pos| heads.iter().any(|(p, _)| *p == pos).then_some((pos, true)).into_iter().chain([(pos, false)]))
                    .collect();
                // Date modified, Type and Size want just the width of what this folder shows in full; Name takes the rest
                let [date_w, type_w, size_w] = fitted_widths(ui, pi, shown, &order);
                let wants: Vec<(f32, f32)> = cols
                    .iter()
                    .map(|c| match c {
                        ListColumn::Status => (80.0, 56.0),
                        ListColumn::Modified | ListColumn::Created => (date_w, 64.0),
                        ListColumn::Type => (type_w, 56.0),
                        ListColumn::Size => (size_w, 56.0),
                    })
                    .collect();
                let spacing = ui.spacing().item_spacing.x;
                let avail_w = ui.available_width() - ui.spacing().scroll.allocated_width();
                let widths = columns::fit(avail_w, spacing, &wants);
                let name_min = columns::name_floor(avail_w, spacing, &widths);
                // A dragged edge stays for the session; other columns, a folder whose widest date, type or size differs, or
                // a pane too narrow for them start fitted again (the widths are the table's id).
                let salt: Vec<u32> = cols.iter().map(|c| *c as u32).chain(widths.iter().map(|w| *w as u32)).collect();
                let margin = cell_margin(ui);
                let before = before_table(ui);
                let mut tb = TableBuilder::new(ui)
                    .id_salt(("details", salt))
                    .cell_margin(margin)
                    .edge_margin(false)
                    .striped(true)
                    .resizable(true)
                    .sense(Sense::CLICK | Sense::DRAG)
                    .drag_to_scroll(drag_scroll);
                if let Some(r) = want_row.and_then(|w| rows.iter().position(|&(p, head)| p == w && !head)) {
                    tb = tb.scroll_to_row(r, None);
                }
                tb = tb.column(Column::remainder().at_least(name_min).clip(true).resizable(false));
                for w in &widths {
                    tb = tb.column(Column::initial(*w).at_least(w.min(40.0)).clip(true));
                }
                // a right-click on the header: which columns are shown
                let toggled = std::cell::Cell::new(None);
                let menu = |ui: &mut egui::Ui| columns_menu(ui, st, &mut |c| toggled.set(Some(c)));
                let dim = |ui: &mut egui::Ui, text: String| {
                    ui.add(egui::Label::new(RichText::new(text).color(pal.dim)).truncate());
                };
                tb.header(26.0, |mut h| {
                    let (_, r) = h.col(|ui| header_cell(ui, &pal, "Name", Some(SortKey::Name), sort, &mut new_sort, Some(&menu)));
                    r.context_menu(|ui| menu(ui));
                    for c in &cols {
                        let key = match c {
                            ListColumn::Modified => Some(SortKey::Modified),
                            ListColumn::Created => Some(SortKey::Created),
                            ListColumn::Size => Some(SortKey::Size),
                            ListColumn::Status | ListColumn::Type => None,
                        };
                        let (_, r) = h.col(|ui| header_cell(ui, &pal, c.label(), key, sort, &mut new_sort, Some(&menu)));
                        r.context_menu(|ui| menu(ui));
                    }
                })
                .body(|mut body| {
                    files_for_readers(body.ui_mut());
                    body.rows(28.0, rows.len(), |mut row| {
                        let (pos, head) = rows[row.index()];
                        if head {
                            let title = heads.iter().find(|(p, _)| *p == pos).map(|(_, h)| h.as_str()).unwrap_or_default();
                            row.col(|ui| group_heading(ui, &pal, title));
                            for _ in &cols {
                                row.col(|_| {});
                            }
                            return;
                        }
                        let e = &shown[order[pos]];
                        row.set_selected(selected.contains(&e.path));
                        row.col(|ui| name_cell(ui, e));
                        for c in &cols {
                            row.col(|ui| {
                                ui.with_layout(Layout::left_to_right(Align::Center), |ui| match c {
                                    ListColumn::Status => {
                                        if let Some(a) = drive_avail(cx.st, e) {
                                            let (rect, r) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::hover());
                                            paint_avail(ui.painter(), rect.center(), a, &pal);
                                            r.on_hover_text(avail_tip(a));
                                        }
                                    }
                                    ListColumn::Modified => dim(ui, e.modified.map(fmt::local).unwrap_or_default()),
                                    ListColumn::Created => dim(ui, e.created.map(fmt::local).unwrap_or_default()),
                                    ListColumn::Type => dim(ui, listing::type_name(e).to_string()),
                                    ListColumn::Size => dim(ui, if e.is_dir { String::new() } else { listing::human_size(e.size) }),
                                });
                            });
                        }
                        let r = row.response();
                        item_for_readers(&r, e, selected.contains(&e.path));
                        let place = Rect::from_min_size(r.rect.min, vec2(r.rect.width(), 28.0));
                        if on.as_ref() == Some(&e.path) {
                            on_at = Some((place.expand2(vec2(0.0, 0.5 * ectx.global_style().spacing.item_spacing.y)), r.id));
                        }
                        record_item(&ectx, cx.pi, place, &e.path);
                        entry_interact(&ectx, &r, e, pos, &order, shown, selected, anchor, &cx, actions);
                    });
                });
                edges_for_readers(ui, pi, before, cols.iter().map(|c| c.label()));
                if let Some(c) = toggled.get() {
                    actions.push(Action::ToggleColumn(c));
                }
            }
        }
        ViewMode::Gallery => {
            let size = GALLERY_SIZES[st.gallery_size.min(GALLERY_SIZES.len() - 1)];
            let per_row = (ui.available_width() / (size + 12.0 + ui.spacing().item_spacing.x)).floor().max(1.0) as usize;
            ui.ctx().data_mut(|d| d.insert_temp(egui::Id::unique("minos-cols"), per_row));
            // Only the lines in sight are drawn (YGG-366): each group's heading, then its items.
            let gap = ui.spacing().item_spacing;
            let (cell, head_high) = (vec2(size + 12.0, size + 34.0), 28.0);
            let lines = gallery_lines(order.len(), &heads.iter().map(|(p, _)| *p).collect::<Vec<_>>(), per_row);
            let mut tops = Vec::with_capacity(lines.len() + 1);
            let mut high = 0.0;
            for line in &lines {
                tops.push(high);
                high += gap.y + if line.is_empty() { head_high } else { cell.y };
            }
            tops.push(high);
            let px = (size * ui.pixels_per_point()).ceil() as u32;
            let photo = |e: &Entry| {
                (!e.is_dir && !in_archive && is_image(&e.path)).then(|| small::Key {
                    path: e.path.clone(),
                    modified: e.modified,
                    bytes: e.size,
                    px,
                })
            };
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .scroll_source(egui::containers::scroll_area::ScrollSource { drag: drag_scroll, ..Default::default() })
                .show_viewport(ui, |ui, view| {
                    files_for_readers(ui);
                    let (all, _) = ui.allocate_exact_size(vec2(ui.available_width(), high), Sense::hover());
                    // the lines that touch what lies between these two heights
                    let between = |from: f32, to: f32| {
                        let first = tops.partition_point(|t| *t <= from).saturating_sub(1);
                        first..tops.partition_point(|t| *t < to).min(lines.len()).max(first)
                    };
                    if let Some((n, line)) = want_row.and_then(|w| lines.iter().enumerate().find(|(_, l)| l.contains(&w))) {
                        let at = pos2(all.left(), all.top() + tops[n]);
                        ui.scroll_to_rect(Rect::from_min_size(at, vec2(line.len() as f32 * cell.x, cell.y)), None);
                    }
                    let in_sight = between(view.top(), view.bottom());
                    for n in in_sight.clone() {
                        let (line, top) = (lines[n].clone(), all.top() + tops[n]);
                        if line.is_empty() {
                            let title = heads.iter().find(|(p, _)| *p == line.start).map(|(_, h)| h.as_str()).unwrap_or_default();
                            let place = Rect::from_min_size(pos2(all.left(), top), vec2(all.width(), head_high));
                            group_heading(&mut ui.new_child(UiBuilder::new().max_rect(place)), &pal, title);
                            continue;
                        }
                        for pos in line.clone() {
                            let e = &shown[order[pos]];
                            let left = all.left() + (pos - line.start) as f32 * (cell.x + gap.x);
                            let rect = Rect::from_min_size(pos2(left, top), cell);
                            let r = ui.interact(rect, ui.scope_id().with(("cell", pos)), Sense::CLICK | Sense::DRAG);
                            item_for_readers(&r, e, selected.contains(&e.path));
                            if selected.contains(&e.path) {
                                ui.painter().rect_filled(rect, CornerRadius::same(8), pal.select);
                            } else if r.hovered() {
                                ui.painter().rect_filled(rect, CornerRadius::same(8), pal.hover);
                            }
                            let img_rect = Rect::from_min_size(rect.min + vec2(6.0, 4.0), vec2(size, size));
                            let tint = st.color_for(&e.path).map(rgb);
                            let cut = is_cut(ui.ctx(), &e.path);
                            let photo = photo(e).and_then(|key| thumbs::with(ui.ctx(), |t| t.get(key, || is_here(&cx, e))));
                            if let Some(photo) = photo {
                                let alpha = if cut { (255.0 * CUT_OPACITY) as u8 } else { 255 };
                                let full = photo.resolution_vec2() / ui.pixels_per_point();
                                egui::Image::new((photo.id(), full))
                                    .corner_radius(6)
                                    .tint(Color32::from_white_alpha(alpha))
                                    .paint_at(ui, photo_place(img_rect, full));
                            } else {
                                let mut painter = ui.painter().clone();
                                if cut {
                                    painter.multiply_opacity(CUT_OPACITY);
                                }
                                paint_entry_icon(&painter, &pal, st, e, img_rect);
                            }
                            tagging::dots_corner(ui.painter(), img_rect, e, &st.known_tags, &pal);
                            let mut badge_x = -10.0;
                            if let Some(b) = cloud::badge_for(&e.path, cx.links, cx.reports) {
                                paint_badge(ui.painter(), rect.right_top() + vec2(badge_x, 12.0), b, &pal);
                                badge_x -= 16.0;
                            }
                            if let Some(a) = drive_avail(cx.st, e) {
                                paint_avail(ui.painter(), rect.right_top() + vec2(badge_x, 12.0), a, &pal);
                            }
                            let mut shown_name = e.name.clone();
                            let max_chars = ((size + 12.0) / 7.0) as usize;
                            if shown_name.chars().count() > max_chars {
                                shown_name = shown_name.chars().take(max_chars.saturating_sub(1)).collect::<String>() + "…";
                            }
                            let name_rect = Rect::from_min_max(
                                pos2(rect.left() + 2.0, rect.bottom() - 28.0),
                                pos2(rect.right() - 2.0, rect.bottom() - 4.0),
                            );
                            ui.ctx().data_mut(|d| d.insert_temp(egui::Id::unique(("minos-name-rect", e.path.clone())), name_rect));
                            let mut name_ui = ui.new_child(UiBuilder::new().max_rect(name_rect));
                            let editing = inline_rename(&mut name_ui, &pal, e);
                            if !editing {
                                ui.painter().text(
                                    pos2(rect.center().x, rect.bottom() - 16.0),
                                    Align2::CENTER_CENTER,
                                    shown_name,
                                    FontId::proportional(13.0),
                                    tint.unwrap_or(pal.text),
                                );
                            }
                            let r = r.on_hover_text(&e.name);
                            record_item(ui.ctx(), cx.pi, rect, &e.path);
                            if on.as_ref() == Some(&e.path) {
                                on_at = Some((rect, r.id));
                            }
                            entry_interact(ui.ctx(), &r, e, pos, &order, shown, selected, anchor, &cx, actions);
                        }
                    }
                    // the photos of the next screen, then of the one before
                    let (after, before) =
                        (between(view.bottom(), view.bottom() + view.height()), between(view.top() - view.height(), view.top()));
                    thumbs::with(ui.ctx(), |t| {
                        for pos in after.chain(before.rev()).filter(|n| !in_sight.contains(n)).flat_map(|n| lines[n].clone()) {
                            let e = &shown[order[pos]];
                            if let Some(key) = photo(e) {
                                t.soon(key, || is_here(&cx, e));
                            }
                        }
                    });
                });
        }
    }
    let files = stop::files(ui, bg_area, cx.pi, on_at);
    if files.gained_focus() && !focused {
        actions.push(Action::Focus(cx.pi));
    }
    // the box (YGG-77): from where the drag on empty space began to the pointer, selecting what it covers as it moves
    {
        let ctx = ui.ctx().clone();
        let box_id = egui::Id::unique(("minos-box", cx.pi));
        // a finger draws a box only after a double tap (one finger drags to scroll); the mouse always does
        let finger_ok =
            !ctx.input(|i| i.any_touches()) || ctx.data(|d| d.get_temp::<Taps>(egui::Id::unique("minos-taps"))).is_some_and(|t| t.armed);
        if bg.drag_started() && finger_ok {
            if let Some(start) = ctx.input(|i| i.pointer.press_origin()) {
                let base = if ctx.input(|i| i.modifiers.command) { selected.clone() } else { BTreeSet::new() };
                ctx.data_mut(|d| d.insert_temp(box_id, BoxDrag { start, base }));
            }
        }
        if let Some(b) = ctx.data(|d| d.get_temp::<BoxDrag>(box_id)) {
            if bg.dragged() {
                if let Some(now) = ctx.input(|i| i.pointer.interact_pos()) {
                    let area = Rect::from_two_pos(b.start, now);
                    let items: Vec<(Rect, PathBuf)> =
                        ctx.data(|d| d.get_temp(egui::Id::unique(("minos-item-rects", cx.pi)))).unwrap_or_default();
                    *selected = box_covers(&items, area, &b.base);
                    *anchor = None;
                    let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, box_id));
                    let a = accent_colour();
                    painter.rect_filled(area, 2, Color32::from_rgba_unmultiplied(a.r(), a.g(), a.b(), 40));
                    painter.rect_stroke(area, 2, egui::Stroke::new(1.0, a), egui::StrokeKind::Inside);
                    ctx.request_repaint();
                }
            } else {
                ctx.data_mut(|d| d.remove::<BoxDrag>(box_id));
            }
        }
    }
    if new_sort.key != sort.key || new_sort.descending != sort.descending {
        actions.push(Action::SetSort(pi, new_sort));
    }
    ui.add_space(4.0);
    // how many items and selected: the window's bottom bar (statusbar.rs)
    ui.horizontal(|ui| {
        if searching {
            ui.label(RichText::new("search results").color(pal.dim));
        }
        let t = &mut pane.tabs[pane.active];
        let idle = t.search.as_ref().map(|s| s.finished()).unwrap_or(true);
        if order.is_empty() && !t.query.trim().is_empty() && idle && t.search_root != Path::new("/") {
            ui.label(RichText::new("No results here.").color(pal.dim));
            if ui.button("Search your whole computer").clicked() {
                let c = ui.ctx().clone();
                t.search_from(&c, hidden, PathBuf::from("/"));
            }
        }
        let _ = focused;
    });
}

/// What the preview pane is showing, and the worker that fills it in.
struct PreviewState {
    /// The selection (or folder) the pane is for.
    key: Option<Vec<PathBuf>>,
    data: Option<Arc<PreviewData>>,
    texture: Option<egui::TextureHandle>,
    loading: bool,
    /// Ends the work on the one that is awaited, when something else is chosen.
    stop: Arc<fileops::Progress>,
    /// Since when the one for `key` is awaited, and where it comes in.
    rx: Option<(Instant, Receiver<Arc<PreviewData>>)>,
    cache: Previews,
    /// The longest side a picture is read with, and how many previews are kept.
    px: u32,
    keep: usize,
}

/// The previews made so far, by the file and when it was changed.
type Previews = Arc<std::sync::Mutex<HashMap<(PathBuf, u64), Arc<PreviewData>>>>;

impl PreviewState {
    fn new(px: u32, keep: usize) -> Self {
        Self {
            key: None,
            data: None,
            texture: None,
            loading: false,
            stop: Default::default(),
            rx: None,
            cache: Default::default(),
            px,
            keep,
        }
    }

    fn set(&mut self, ctx: &egui::Context, d: Arc<PreviewData>) {
        self.texture = match &d.body {
            Body::Image { width, height, rgba } => {
                let img = egui::ColorImage::from_rgba_unmultiplied([*width as usize, *height as usize], rgba);
                Some(ctx.load_texture("minos-preview", img, egui::TextureOptions::LINEAR))
            }
            _ => None,
        };
        self.data = Some(d);
        self.loading = false;
    }

    fn mtime_key(p: &Path) -> u64 {
        std::fs::metadata(p)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs())
            .unwrap_or(0)
    }

    /// Start (or satisfy from cache) the preview for `want`.
    fn request(&mut self, ctx: &egui::Context, want: Vec<PathBuf>, drive: Option<PreviewData>, proton: Option<&Path>) {
        self.rx = None;
        std::mem::take(&mut self.stop).cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        if let Some(d) = drive {
            self.set(ctx, Arc::new(d));
            return;
        }
        let Some(path) = want.first().cloned() else { return };
        // one seen before is there at once, but whether it has changed since takes an answer of its drive
        if want.len() == 1 && !places::may_stall(&path) {
            if let Some(hit) = Self::made_before(&self.cache, &(path.clone(), Self::mtime_key(&path))) {
                self.set(ctx, hit);
                return;
            }
        }
        let (cache, proton, c, size) = (self.cache.clone(), proton.map(Path::to_path_buf), ctx.clone(), (self.px, self.keep));
        let stop = self.stop.clone();
        // a summary is made quickly, and shown without a moment of the preview before it
        let wait = if want.len() > 1 { later::MOMENT } else { Duration::ZERO };
        match later::ask(wait, move || Self::make(&want, proton.as_deref(), &cache, size, &stop), move || c.request_repaint()) {
            Ok(d) => self.set(ctx, d),
            Err(rx) => (self.loading, self.rx) = (true, Some((Instant::now(), rx))),
        }
    }

    fn made_before(cache: &Previews, key: &(PathBuf, u64)) -> Option<Arc<PreviewData>> {
        cache.lock().ok()?.get(key).cloned()
    }

    fn make(
        want: &[PathBuf],
        proton: Option<&Path>,
        cache: &Previews,
        (px, keep): (u32, usize),
        stop: &fileops::Progress,
    ) -> Arc<PreviewData> {
        let [path] = want else { return Arc::new(preview::summarize(want)) };
        let key = (path.clone(), Self::mtime_key(path));
        if let Some(hit) = Self::made_before(cache, &key) {
            return hit;
        }
        // a Proton Drive file that is not on this computer would be downloaded just to show it: say so instead
        if let Some(root) = proton.filter(|r| path.starts_with(r)) {
            if let Ok(m) = std::fs::metadata(path) {
                if m.is_file() && matches!(cloud::availability(root, path, m.len()), Some(cloud::Avail::Cloud | cloud::Avail::Partial)) {
                    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    return Arc::new(preview::message(
                        &name,
                        "Only in Proton Drive",
                        "To preview it, open it or right-click > Download to your computer",
                    ));
                }
            }
        }
        let made = Arc::new(preview::build(path, px, stop));
        if stop.cancel.load(std::sync::atomic::Ordering::Relaxed) {
            return made;
        }
        if let Ok(mut c) = cache.lock() {
            if c.len() >= keep {
                c.clear();
            }
            c.insert(key, made.clone());
        }
        made
    }

    fn poll(&mut self, ctx: &egui::Context) {
        let Some((since, rx)) = &self.rx else { return };
        if let Ok(d) = rx.try_recv() {
            self.rx = None;
            self.set(ctx, d);
        } else if self.loading {
            // a drive can take minutes: the pane does not go on showing what was chosen before
            let left = later::MOMENT.saturating_sub(since.elapsed());
            if left.is_zero() {
                let name = match self.key.as_deref() {
                    Some([p]) => p.file_name().unwrap_or_default().to_string_lossy().into_owned(),
                    k => format!("{} items selected", k.unwrap_or_default().len()),
                };
                self.set(ctx, Arc::new(preview::message(&name, "Loading…", "")));
            } else {
                ctx.request_repaint_after(left);
            }
        }
    }
}

fn draw_preview(ui: &mut egui::Ui, pal: &Palette, ps: &PreviewState) {
    ui.set_clip_rect(ui.max_rect());
    // the whole pane scrolls with the wheel, so a long text or the details under a picture are never cut off
    egui::ScrollArea::vertical().id_salt("preview-scroll").auto_shrink([false, false]).show(ui, |ui| {
        draw_preview_body(ui, pal, ps);
        yggdrasil_ui::focus::show(ui);
    });
}

fn draw_preview_body(ui: &mut egui::Ui, pal: &Palette, ps: &PreviewState) {
    let Some(d) = &ps.data else {
        ui.add_space(30.0);
        ui.vertical_centered(|ui| ui.label(RichText::new("Select a file to preview it").color(pal.dim)));
        return;
    };
    let w = ui.available_width();
    ui.add(egui::Label::new(RichText::new(&d.title).strong().size(15.0).color(pal.text)).truncate());
    ui.add(egui::Label::new(RichText::new(&d.subtitle).size(12.5).color(pal.dim)).truncate());
    if ps.loading {
        ui.label(RichText::new("Loading…").color(pal.dim));
    }
    ui.add_space(8.0);

    // A picture is fitted into the pane; a text excerpt runs as long as it is and the pane scrolls.
    let box_h = 280.0_f32;
    match (&d.body, &ps.texture) {
        (Body::Image { width, height, .. }, Some(tex)) => {
            let scale = (w / *width as f32).min(box_h / *height as f32).min(2.0);
            let size = vec2(*width as f32 * scale, *height as f32 * scale);
            ui.vertical_centered(|ui| {
                ui.add(egui::Image::new((tex.id(), size)).corner_radius(8));
            });
        }
        (Body::Text { text, truncated }, _) => {
            egui::Frame::new().fill(pal.field).corner_radius(8).inner_margin(egui::Margin::same(8)).show(ui, |ui| {
                ui.set_width(w - 16.0);
                let mut shown = text.clone();
                if *truncated {
                    shown.push_str("\n…");
                }
                ui.add(egui::Label::new(RichText::new(shown).monospace().size(11.5).color(pal.text)).wrap_mode(egui::TextWrapMode::Wrap));
            });
        }
        (Body::Lines(lines), _) => {
            for l in lines {
                ui.add(egui::Label::new(RichText::new(l).size(13.0).color(pal.text)).truncate());
            }
        }
        (Body::Message(m), _) => {
            ui.label(RichText::new(m).italics().color(pal.dim));
        }
        (Body::Drive { total, free }, _) => {
            usage_bar(ui, pal, *total, *free, (w - 4.0).max(60.0));
            ui.label(RichText::new(format!("{} free of {}", listing::human_size(*free), listing::human_size(*total))).color(pal.dim));
        }
        _ => {}
    }

    if !d.details.is_empty() {
        ui.add_space(10.0);
        ui.label(RichText::new("Details").strong().size(12.5).color(pal.dim));
        ui.add_space(2.0);
        egui::Grid::new("preview-details").num_columns(2).spacing(vec2(10.0, 4.0)).show(ui, |ui| {
            for (k, v) in &d.details {
                ui.label(RichText::new(k).size(12.5).color(pal.dim));
                ui.add(egui::Label::new(RichText::new(v).size(12.5).color(pal.text)).wrap());
                ui.end_row();
            }
        });
    }
}

#[derive(Clone)]
struct RenameDlg {
    path: PathBuf,
    text: String,
    /// True until the first frame has taken keyboard focus. Requesting focus every frame
    /// stops egui ever reporting the field as having lost focus, so Enter did nothing.
    fresh: bool,
}

struct App {
    panes: [Pane; 2],
    focus: usize,
    st: State,
    st_path: Option<PathBuf>,
    /// A window made from a torn-off tab: it saves favorites and settings, but leaves the main window's saved tabs alone.
    detached: bool,
    last_saved: Instant,
    dirty: bool,
    clipboard: Option<(Vec<PathBuf>, bool)>,
    /// What Minos last put on the system clipboard for its own copy or cut (the files as file:// addresses), to tell its own
    /// list from one another program copied since.
    clip_text: Option<String>,
    rename: Option<RenameDlg>,
    rename_unseen: u8,
    /// Copies and moves, one at a time, the rest waiting their turn (transfers.rs: the panel and the bottom bar's part).
    transfers: transfers::Transfers,
    /// Archives Heimdall's file guard refused, each asking in a pop-up (refused.rs).
    refusals: refused::Refusals,
    /// The bottom bar (statusbar.rs).
    bar: statusbar::StatusBar,
    /// In split view, the right pane's counts (the bar above has the left pane's, YGG-173).
    bar_right: statusbar::StatusBar,
    /// Right-click > Scrub location sounds, each running or showing how it ended.
    scrubs: Vec<ScrubJob>,
    scrub_next: u64,
    /// Right-click > Remove hidden info, the same way.
    strips: Vec<StripJob>,
    /// Compress to ZIP / 7z running on threads of their own (`start_compress`).
    compressing: Vec<Compressing>,
    status: String,
    drives: Vec<places::Drive>,
    /// Recently closed tabs (pane, folder), newest last, for Ctrl+Shift+T.
    closed_tabs: Vec<(usize, PathBuf)>,
    /// The folder last published for other windows (see `session`).
    published: PathBuf,
    picker: Option<Picker>,
    drives_tx: Sender<Vec<places::Drive>>,
    drives_rx: Receiver<Vec<places::Drive>>,
    /// The mounted drives are asked for (`ask_drives`) and have not all answered; true when one came or went since.
    drives_asked: Option<bool>,
    disks: Vec<places::Disk>,
    cloud: Option<CloudPlace>,
    links: Vec<Link>,
    reports: BTreeMap<String, Report>,
    verifying: Vec<String>,
    verify_tx: Sender<(String, Result<Report, String>)>,
    /// What a Proton Drive download running in the background has to say (taken into the status line).
    download_status: std::sync::Arc<std::sync::Mutex<Option<String>>>,
    verify_rx: Receiver<(String, Result<Report, String>)>,
    /// Proton Drive sign-in form: email, password, mailbox password, 2FA code.
    proton_form: Option<[String; 4]>,
    proton_busy: bool,
    /// Menu > Settings: Minos's own settings, while the window is open.
    settings_win: Option<settings_win::SettingsWin>,
    /// Whether Proton Drive was added (cloud::proton_added): read at start, after a sign-in and when Settings changed something.
    proton_added: bool,
    dev_tx: Sender<DevEvent>,
    dev_rx: Receiver<DevEvent>,
    /// The watcher's way to wake the window, set on the first frame.
    dev_ctx: Arc<std::sync::Mutex<Option<egui::Context>>>,
    /// Removable drives already seen (opened once when they first appear, never again after an eject).
    seen_disks: BTreeSet<String>,
    /// Those that are still being opened by themselves, one twice when it was taken out and came back meanwhile.
    arriving: Vec<String>,
    format_form: Option<FormatForm>,
    /// The list of actions or folders, while it is open, and the folder that was remembered last (palette.rs).
    finder: Option<palette::Finder>,
    last_visited: PathBuf,
    /// The ask before something is deleted for good.
    trash_ask: Option<TrashAsk>,
    /// The dialog that renames several at once (renames.rs).
    renames: Option<renames::Renames>,
    /// The small window for a tag.
    tag_ask: Option<tagging::TagAsk>,
    /// The ask before a disk is opened that a hibernated system may have open.
    disk_ask: Option<DiskAsk>,
    used_by: Option<usedby::UsedBy>,
    wait_list: Option<waitlist::WaitList>,
    /// The ask for the password of an encrypted disk.
    unlock_ask: Option<UnlockAsk>,
    /// The disk this window was started for (`--open-disk`), until its first frame opens it.
    open_disk: Option<String>,
    /// What was deleted on other drives, for the lines over the home trash (drivetrash.rs).
    drive_trashes: drivetrash::DriveTrashes,
    /// A drive job is running (what it is), so another is not started on top of it.
    dev_busy: Option<String>,
    dev_jobs: Jobs,
    proton_tx: Sender<Result<(), String>>,
    proton_rx: Receiver<Result<(), String>>,
    applied_theme: Option<(bool, Option<[u8; 3]>, u32)>,
    pv: PreviewState,
    dnd: Option<dnd::Dnd>,
    dnd_tried: bool,
    /// Folders that open when files are held over them.
    springs: springs::Springs,
    drawer: drawer::Drawer,
    foot: foot::Foot,
    look: Option<look::Look>,
    /// Where a drag from another window is hovering (logical pixels).
    ext_hover: Option<(f32, f32)>,
    /// The Properties dialog (YGG-169).
    props: Option<topbar::PropsDlg>,
    /// Cloud storage's drives from Settings (YGG-170).
    cloud_drives: cloudside::CloudDrives,
    /// What slow drives were asked and have not answered (`ask_drive`).
    asked: Vec<Receiver<Then>>,
    /// What was done in all windows, and how it is as this one read it last (undoing.rs).
    journal: Journal,
    steps: Vec<Step>,
    steps_as_of: Option<(u64, u64, i64)>,
    /// The list of it is open.
    recent: bool,
}

/// What the window does once a drive has answered.
type Then = Box<dyn FnOnce(&mut App) + Send>;

impl App {
    fn new() -> Self {
        let t0 = Instant::now();
        let lap = |what: &str| {
            if std::env::var_os("MINOS_TIMING").is_some() {
                eprintln!("minos: {:>6.0} ms  {}", t0.elapsed().as_secs_f64() * 1000.0, what)
            }
        };
        let st_path = State::config_path();
        let mut st = st_path.as_deref().map(State::load_from).unwrap_or_default();
        let transfers = transfers::Transfers::left(st.transfers_open);
        st.show_hidden = yggdrasil_conf::PanelConf::load().show_hidden;
        st.drive_status = yggdrasil_conf::PanelConf::load().drive_status;
        {
            let c = yggdrasil_conf::PanelConf::load();
            st.opacity = if c.minos_transparent { c.minos_opacity } else { 100 };
            st.layout = c.layout;
        }
        st.own_actions = st_path.as_deref().map(own_actions::load).unwrap_or_default();
        // a test has its own
        #[cfg(test)]
        tagged::keep_in(yggdrasil_tags::Tags::at(std::env::temp_dir().join(format!("minos-tags-{}", std::process::id()))));
        st.known_tags = tagged::store().map(|s| s.registry()).unwrap_or_default();
        st.follow_accent = true;
        let defaults: Vec<PathBuf> = places::favorites().into_iter().map(|p| p.path).collect();
        if st.favorites.is_empty() {
            st.favorites = defaults;
        } else if let Some(f) = places::without_old_home(&st.favorites, dirs::home_dir().as_deref(), &defaults) {
            st.favorites = f;
        }
        lap("state loaded");
        // Where this window starts, from Settings: the first window, or one opened while another is open.
        {
            let conf = yggdrasil_conf::PanelConf::load();
            let others = session::others();
            let (mode, here) =
                if others.is_empty() { (conf.minos_first_window, None) } else { (conf.minos_more_windows, others.first().cloned()) };
            match (mode, here) {
                (yggdrasil_conf::StartIn::Last, _) => {}
                (yggdrasil_conf::StartIn::Here, Some(dir)) if places::folder(&dir) || places::is_virtual(&dir) => {
                    st.tabs = vec![SavedTab { path: dir, pinned: false }];
                    st.active = 0;
                    st.right_tabs.clear();
                    st.split = false;
                }
                _ => {
                    st.tabs.clear();
                    st.right_tabs.clear();
                    st.active = 0;
                }
            }
        }
        let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("/"));
        let links = cloud::links_path().map(|p| cloud::load_links(&p)).unwrap_or_default();
        let reports = links.iter().filter_map(|l| cloud::last_report(&l.name).map(|r| (l.name.clone(), r))).collect();
        let (verify_tx, verify_rx) = channel();
        let (proton_tx, proton_rx) = channel();
        lap("links loaded");
        let pane_l = Pane::from_saved(&st.tabs, st.active, home.clone(), st.show_hidden);
        lap("left pane (tabs listed)");
        let pane_r = Pane::from_saved(&st.right_tabs, st.right_active, home, st.show_hidden);
        lap("right pane");
        let (drives_tx, drives_rx) = channel();
        let disks = places::disks();
        lap("disks (lsblk)");
        // Drives plugged in or pulled out while Minos is open: the block devices and mounts are looked at every two seconds.
        let (dev_tx, dev_rx) = channel();
        let dev_ctx: Arc<std::sync::Mutex<Option<egui::Context>>> = Default::default();
        {
            let (tx, c) = (dev_tx.clone(), dev_ctx.clone());
            std::thread::spawn(move || {
                let mut last = devices::signature();
                loop {
                    std::thread::sleep(Duration::from_secs(2));
                    let now = devices::signature();
                    if now != last {
                        last = now;
                        if tx.send(DevEvent::Changed).is_err() {
                            return;
                        }
                        if let Some(c) = c.lock().ok().and_then(|g| g.clone()) {
                            c.request_repaint();
                        }
                    }
                }
            });
        }
        let proton_added = cloud::proton_added();
        let cloud_place = places::proton_drive(proton_added);
        st.proton_mount = places::proton_mount();
        lap("proton drive place");
        Self {
            panes: [pane_l, pane_r],
            focus: 0,
            st,
            st_path,
            detached: false,
            last_saved: Instant::now(),
            finder: None,
            last_visited: PathBuf::new(),
            dirty: false,
            clipboard: None,
            clip_text: None,
            rename: None,
            rename_unseen: 0,
            transfers,
            refusals: Default::default(),
            bar: Default::default(),
            bar_right: Default::default(),
            scrubs: Vec::new(),
            scrub_next: 0,
            strips: Vec::new(),
            compressing: Vec::new(),
            status: String::new(),
            drives: Vec::new(),
            closed_tabs: Vec::new(),
            published: PathBuf::new(),
            picker: None,
            drives_tx,
            drives_rx,
            drives_asked: None,
            disks,
            cloud: cloud_place,
            links,
            reports,
            verifying: vec![],
            verify_tx,
            download_status: Default::default(),
            verify_rx,
            proton_form: None,
            proton_busy: false,
            settings_win: None,
            proton_added,
            dev_tx,
            dev_rx,
            dev_ctx,
            seen_disks: BTreeSet::new(),
            arriving: vec![],
            format_form: None,
            journal: Journal::shared(),
            steps: vec![],
            steps_as_of: None,
            recent: false,
            trash_ask: None,
            renames: None,
            tag_ask: None,
            disk_ask: None,
            used_by: None,
            wait_list: None,
            unlock_ask: None,
            open_disk: None,
            drive_trashes: Default::default(),
            dev_busy: None,
            dev_jobs: Default::default(),
            proton_tx,
            proton_rx,
            applied_theme: None,
            pv: PreviewState::new(640, 24),
            dnd: None,
            dnd_tried: false,
            springs: Default::default(),
            drawer: Default::default(),
            foot: Default::default(),
            look: None,
            ext_hover: None,
            props: None,
            cloud_drives: cloudside::CloudDrives::new(proton_added),
            asked: Vec::new(),
        }
    }

    /// Shows the folder this window was started for: a folder already open in a tab there, not in a second tab (YGG-183).
    fn show_folder(&mut self, folder: PathBuf) {
        let open: Vec<PathBuf> = self.panes[0].tabs.iter().map(|t| t.dir()).collect();
        self.panes[0].active = tab_with(&open, &folder).unwrap_or(open.len());
        if self.panes[0].active == open.len() {
            let (sort, hidden) = (self.panes[0].sort, self.st.show_hidden);
            self.panes[0].tabs.push(TabView::new(folder, false, sort, hidden));
        }
    }

    /// A window for one search (`--search`): `home` with `text` in the search box and its folders looked through, whatever the
    /// Settings choice about them. Like a torn-off tab's window it does not keep its tabs for next time.
    fn show_search(&mut self, ctx: &egui::Context, home: PathBuf, text: String) {
        let (sort, hidden) = (self.panes[0].sort, self.st.show_hidden);
        let mut tab = TabView::new(home.clone(), false, sort, hidden);
        tab.query = text;
        (tab.search_open, tab.search_focus) = (true, true);
        tab.recursive = true;
        tab.walk_from(ctx, hidden, home);
        self.panes[0].tabs = vec![tab];
        self.panes[0].active = 0;
        self.st.split = false;
        self.detached = true;
    }

    /// Shows the disk this window was started for where it is mounted, else This PC, from where the first frame opens it.
    fn show_disk(&mut self, disk: String) {
        match Device::named(&disk).ok().and_then(|d| d.mounted()) {
            Some(at) => self.show_folder(at),
            None => {
                self.show_folder(places::this_pc());
                self.open_disk = Some(disk);
            }
        }
    }

    /// Does `job`, which waits on a drive, on a thread and goes on with what it said (`then`): at once when that is there within a
    /// moment, as from a disk, else when a slow drive has answered (`poll_asked`). Meanwhile the status line says `what`, if anything.
    fn ask_drive<T: Send + 'static>(
        &mut self,
        ctx: &egui::Context,
        what: &str,
        job: impl FnOnce() -> T + Send + 'static,
        then: impl FnOnce(&mut App, T) + Send + 'static,
    ) {
        let c = ctx.clone();
        let job = move || {
            let said = job();
            Box::new(move |app: &mut App| then(app, said)) as Then
        };
        match later::ask(later::MOMENT, job, move || c.request_repaint()) {
            Ok(then) => then(self),
            Err(rx) => {
                if !what.is_empty() {
                    self.status = format!("{what}…");
                }
                self.asked.push(rx);
            }
        }
    }

    fn poll_asked(&mut self) {
        for rx in std::mem::take(&mut self.asked) {
            match rx.try_recv() {
                Ok(then) => then(self),
                Err(std::sync::mpsc::TryRecvError::Empty) => self.asked.push(rx),
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {}
            }
        }
    }

    /// Proton Drive's row and where it is mounted, read again (from the mount table: the drive is asked nothing).
    fn read_proton(&mut self) {
        self.cloud = places::proton_drive(self.proton_added);
        self.st.proton_mount = places::proton_mount();
        self.cloud_drives.watch_proton(self.proton_added);
    }

    /// Drag and drop with other windows (see dnd.rs): start a drag out when the pointer leaves with files,
    /// and take what is dropped on this window.
    fn pump_dnd(&mut self, ctx: &egui::Context, frame: &eframe::Frame, spots: &[Spot]) {
        if !self.dnd_tried {
            self.dnd_tried = true;
            self.dnd = dnd::init_with_archives(frame, ctx);
            if std::env::var_os("MINOS_DEBUG").is_some() {
                eprintln!("minos: window-to-window drag and drop {}", if self.dnd.is_some() { "ready" } else { "not available" });
            }
        }
        let split = self.st.split;
        let focus = self.focus;
        let mut dropped: Vec<(Vec<PathBuf>, (f32, f32), bool)> = vec![];
        let Some(dnd) = &mut self.dnd else { return };
        while let Ok(ev) = dnd.events.try_recv() {
            match ev {
                dnd::DndEvent::Hover(p) => self.ext_hover = Some(p),
                dnd::DndEvent::Leave => self.ext_hover = None,
                dnd::DndEvent::Drop { paths, at, moved } => {
                    if std::env::var_os("MINOS_DEBUG").is_some() {
                        eprintln!("minos: {} item(s) dropped here ({})", paths.len(), if moved { "move" } else { "copy" });
                    }
                    self.ext_hover = None;
                    dropped.push((paths, at, moved));
                }
                dnd::DndEvent::Finished => dnd.finished(),
            }
        }
        // Files in hand reaching the window's edge: hand them to the compositor, so they can go to another window (another
        // Minos too) or program. While still inside: a drag may only start while this window holds the pointer, and a
        // compositor may end that the moment the pointer leaves it. A drop back on this window arrives as a drop like any other.
        if !dnd.dragging_out() && egui::DragAndDrop::has_payload_of_type::<DragPaths>(ctx) && dnd.can_start() {
            const EDGE: f32 = 14.0;
            let at_edge = ctx.input(|i| i.pointer.latest_pos()).map(|p| !ctx.content_rect().shrink(EDGE).contains(p)).unwrap_or(true);
            if at_edge {
                if let Some(p) = egui::DragAndDrop::payload::<DragPaths>(ctx) {
                    if std::env::var_os("MINOS_DEBUG").is_some() {
                        eprintln!("minos: dragging {} item(s) out of the window", p.0.len());
                    }
                    // what is in an archive is no file yet: only a Minos can take it out
                    dnd.start_drag(p.0.clone(), !p.0.iter().any(|p| archive::inside(p)));
                    egui::DragAndDrop::clear_payload(ctx);
                }
            }
        }
        if let Some(at) = self.ext_hover {
            let pt = pos2(at.0, at.1);
            // our own files, out of the window and back, are never offered a place they may not go; others' files are not
            // known until they are let go
            let ours = dnd.dragging_out().then(|| dnd.out_paths());
            let may = |dest: &Path| ours.as_ref().is_none_or(|o| fileops::drop_allowed(o, dest));
            if let Some(Spot { rect, .. }) =
                springs::spot_at(spots, pt).filter(|s| s.opens == Opens::Drawer || s.opens != Opens::Not && may(&s.dest))
            {
                ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("minos-ext-hover"))).rect_stroke(
                    *rect,
                    6,
                    egui::Stroke::new(2.0, accent_colour()),
                    egui::StrokeKind::Inside,
                );
            }
        }
        let width = ctx.content_rect().width();
        for (paths, at, moved) in dropped {
            let pt = pos2(at.0, at.1);
            if springs::spot_at(spots, pt).is_some_and(|s| s.opens == Opens::Drawer) {
                self.springs.landed = true;
                self.keep_in_drawer(ctx, paths);
                continue;
            }
            let pane = if split && at.0 > width / 2.0 { 1 } else { focus };
            let dest =
                springs::spot_at(spots, pt).map(|s| s.dest.clone()).unwrap_or_else(|| self.panes[pane].tabs[self.panes[pane].active].dir());
            if places::is_virtual(&dest) || archive::split(&dest).is_some() {
                self.status = "Drop it on a drive or folder".into();
                continue;
            }
            // dropped back where they came from (a drag can leave this window and return): nothing to do
            let paths: Vec<PathBuf> = paths.into_iter().filter(|p| p.parent() != Some(dest.as_path())).collect();
            if paths.is_empty() {
                continue;
            }
            // a folder over itself or one of its own subfolders: such a place is not offered, so letting go does nothing
            if !fileops::drop_allowed(&paths, &dest) {
                continue;
            }
            let mv = moved && same_drive(paths.first(), &dest);
            self.springs.landed = true;
            self.let_go(ctx, paths, dest, mv, !moved);
        }
    }

    /// What was let go on the folder `dest` is copied or moved there, or deleted when that is a trash (`copy`: the original was to
    /// stay). It can be one by a link, which only its drive knows.
    fn let_go(&mut self, ctx: &egui::Context, paths: Vec<PathBuf>, dest: PathBuf, mv: bool, copy: bool) {
        let (items, to, c) = (paths.clone(), dest.clone(), ctx.clone());
        self.ask_drive(
            ctx,
            "",
            move || trash::dropped(&items, &to),
            move |app, trash| match trash {
                Some(items) => app.drop_in_trash(&c, items, copy),
                None => app.start_transfer(&c, paths, dest, mv),
            },
        );
    }

    /// Copy or move these into `dest` on a worker thread, merging with what is there and asking about every
    /// file that already exists (see fileops::transfer and the "already exists" dialog). What is in an archive is taken out of
    /// it, which is a copy in any case.
    fn start_transfer(&mut self, ctx: &egui::Context, paths: Vec<PathBuf>, dest: PathBuf, mv: bool) {
        let (packed, paths) = archive::out_of_archives(&paths, Put::Paste, Some(&dest));
        self.start_extract(ctx, packed);
        if paths.is_empty() {
            return;
        }
        let items = fileops::items_word(paths.len());
        let ahead = self.transfers.push(ctx, paths, dest, mv);
        let verb = if mv { "Moving" } else { "Copying" };
        self.status = if ahead == 0 { format!("{verb} {items}…") } else { format!("{verb} {items} after the current transfers") };
    }

    /// Sends things to the trash of their drive.
    fn send_to_trash(&mut self, ctx: &egui::Context, paths: Vec<PathBuf>) {
        let Some(home) = fileops::trash_root() else {
            self.status = format!("Can't use the {} because there's no home folder", self.st.layout.trash_name());
            return;
        };
        let what = format!("Moving to the {}", self.st.layout.trash_name());
        self.ask_drive(ctx, &what, move || trash::to_trash(&paths, &home), |app, t| app.trashed(t, None));
    }

    /// What became of things that were to go to the trash, by a step that is gone (its number) when they go for good.
    fn trashed(&mut self, t: trash::Trashed, of: Option<u64>) {
        let trash = self.st.layout.trash_name();
        let said = trash::status(&t, trash);
        if !said.is_empty() {
            self.status = said;
        }
        if of.is_none() {
            self.journal.add(Deed::trashed(t.items));
        }
        if !t.refused.is_empty() {
            let why = trash::why_asked(&t.refused, trash);
            self.trash_ask = Some(TrashAsk::NoTrash(why, t.refused.into_iter().flat_map(|(_, items)| items).collect(), of));
        }
        self.reload_all();
    }

    /// What is let go on a trash goes the way of Delete, so that it gets a record and replaces nothing. A copy is not made, nor
    /// is anything taken out of an archive for it: Delete would take the original.
    fn drop_in_trash(&mut self, ctx: &egui::Context, paths: Vec<PathBuf>, copy: bool) {
        if copy || paths.iter().any(|p| archive::inside(p)) {
            self.status = format!("You can't copy items to the {}", self.st.layout.trash_name());
        } else if !paths.is_empty() {
            self.send_to_trash(ctx, paths);
        }
    }

    /// Right-click > Scrub location sounds: heimdall-scrub writes "name (scrubbed).ext" beside the file (a new name, never over
    /// one) on a thread; its window shows how far it is.
    fn start_scrub(&mut self, ctx: &egui::Context, input: PathBuf) {
        let name = input.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let start = move || {
            beside(&input)?;
            let draft = Draft::new(privacy::scrubbed_names(&input)).map_err(|e| fileops::reason(&e))?;
            privacy::Running::start(&input, draft.path()).map(|r| (r, draft, input))
        };
        let c = ctx.clone();
        self.ask_drive(ctx, &format!("Scrubbing {name}"), start, move |app, started| match started {
            Ok((running, draft, input)) => app.watch_scrub(&c, name, input, draft, running),
            Err(e) => app.status = format!("Couldn't remove the location sounds from {name}: {e}"),
        });
    }

    fn watch_scrub(&mut self, ctx: &egui::Context, name: String, input: PathBuf, draft: Draft, running: privacy::Running) {
        let pid = running.id();
        let frac = Arc::new(std::sync::atomic::AtomicU32::new(0));
        let (tx, rx) = channel();
        let (f, c) = (frac.clone(), ctx.clone());
        std::thread::spawn(move || {
            let r = running.finish(&mut |x| {
                f.store((x * 1000.0) as u32, std::sync::atomic::Ordering::Relaxed);
                c.request_repaint();
            });
            let _ = tx.send(match r {
                Ok(_) => draft.place(privacy::scrubbed_names(&input)).map_err(|e| fileops::reason(&e)),
                Err(e) => Err(draft.unnamed(e)),
            });
            c.request_repaint();
        });
        self.scrub_next += 1;
        self.status = format!("Removing location sounds from {name}…");
        self.scrubs.push(ScrubJob { id: self.scrub_next, name, frac, pid, rx, result: None, stopped: false });
    }

    /// The scrubs' windows: progress and Stop while one runs, then Done (with Show) or Failed, until closed.
    /// Returns how high they stand, one on the other.
    fn poll_scrubs(&mut self, ctx: &egui::Context, pal: &Palette) -> f32 {
        let mut close = vec![];
        let mut show: Option<PathBuf> = None;
        let mut status: Option<String> = None;
        let mut up = 16.0;
        for job in &mut self.scrubs {
            if job.result.is_none() {
                if let Ok(r) = job.rx.try_recv() {
                    // one that was finished just before Stop is saved, and says so
                    let r = r.map_err(|e| if job.stopped { "Stopped".into() } else { e });
                    status = Some(match &r {
                        Ok(p) => format!("Copy saved without location sounds: {}", p.file_name().unwrap_or_default().to_string_lossy()),
                        Err(_) if job.stopped => format!("Stopped. No copy of {} was saved", job.name),
                        Err(e) => format!("Couldn't remove the location sounds from {}: {e}", job.name),
                    });
                    job.result = Some(r);
                }
            }
            let mut open = true;
            let shown = smallwin::window(
                egui::Id::unique(("minos-scrub", job.id)),
                format!("{}: {}", privacy::Entry::ScrubSounds.label(), job.name),
            )
            .width(360.0)
            .stays(job.result.is_none())
            .at(Align2::RIGHT_BOTTOM, vec2(-16.0, -up))
            .show(ctx, |ui| {
                match &job.result {
                    None => {
                        let f = job.frac.load(std::sync::atomic::Ordering::Relaxed) as f32 / 1000.0;
                        yggdrasil_ui::widgets::progress(ui, egui::ProgressBar::new(f).text(format!("{:.0}%", f * 100.0)).animate(f == 0.0));
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new("Removing aircraft sounds and power line hum. The original won't change.").small().color(pal.dim),
                        );
                        if smallwin::answers(ui, pal, [smallwin::quiet("Stop", ())]).is_some() && !job.stopped {
                            job.stopped = true;
                            // SAFETY: kill(2) on the child we started and have not waited for yet
                            unsafe { libc::kill(job.pid as libc::pid_t, libc::SIGTERM) };
                        }
                    }
                    Some(Ok(p)) => {
                        ui.label(RichText::new("Done").strong());
                        ui.label(format!("Saved as {}", p.file_name().unwrap_or_default().to_string_lossy()));
                        let line = [smallwin::aside("Show", Some(p.clone())), smallwin::quiet("Close", None)];
                        if let Some(pressed) = smallwin::answers(ui, pal, line) {
                            (open, show) = (false, pressed);
                        }
                    }
                    Some(Err(e)) => {
                        ui.label(RichText::new(if job.stopped { "Stopped" } else { "Failed" }).strong().color(pal.red));
                        if !job.stopped {
                            ui.label(e);
                        }
                        ui.label(RichText::new("No copy was saved, and the original wasn't changed").small().color(pal.dim));
                        open = smallwin::answers(ui, pal, [smallwin::quiet("Close", ())]).is_none();
                    }
                }
            });
            if let Some(s) = shown {
                up += s.response.rect.height() + 8.0;
                open &= !s.escaped;
            }
            if !open {
                close.push(job.id);
            }
        }
        if let Some(s) = status {
            self.status = s;
            self.reload_all();
        }
        self.scrubs.retain(|j| !close.contains(&j.id));
        if let Some(p) = show {
            if let Some(dir) = p.parent().map(Path::to_path_buf) {
                let (pi, hidden) = (self.focus, self.st.show_hidden);
                let sort = self.panes[pi].sort;
                let t = self.panes[pi].cur();
                t.navigate(dir, sort, hidden);
                t.selected.clear();
                t.selected.insert(p);
            }
        }
        up
    }

    /// Right-click > Remove hidden info: heimdall-strip writes "name (clean).ext" beside the file (a new name, never over one) on
    /// a thread; its window shows what it removed.
    fn start_strip(&mut self, ctx: &egui::Context, input: PathBuf) {
        let name = input.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let start = move || {
            beside(&input)?;
            let draft = Draft::new(privacy::clean_names(&input)).map_err(|e| fileops::reason(&e))?;
            privacy::Stripping::start(&input, draft.path()).map(|r| (r, draft, input))
        };
        let c = ctx.clone();
        self.ask_drive(ctx, &format!("Removing hidden info from {name}"), start, move |app, started| match started {
            Ok((running, draft, input)) => app.watch_strip(&c, name, input, draft, running),
            Err(e) => app.status = format!("Couldn't remove hidden info from {name}: {e}"),
        });
    }

    fn watch_strip(&mut self, ctx: &egui::Context, name: String, input: PathBuf, draft: Draft, running: privacy::Stripping) {
        let pid = running.id();
        let (tx, rx) = channel();
        let c = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(match running.finish() {
                Ok(privacy::Stripped { wrote: Some(_), removed }) => draft
                    .place(privacy::clean_names(&input))
                    .map(|p| privacy::Stripped { wrote: Some(p), removed })
                    .map_err(|e| fileops::reason(&e)),
                Ok(nothing) => Ok(nothing),
                Err(e) => Err(draft.unnamed(e)),
            });
            c.request_repaint();
        });
        // one counter for both kinds of job: their windows' ids stay apart
        self.scrub_next += 1;
        self.status = format!("Removing hidden info from {name}…");
        self.strips.push(StripJob { id: self.scrub_next, name, pid, rx, result: None, stopped: false });
    }

    /// Compresses on a thread of its own, so the window keeps answering: the bottom bar shows how far it is
    /// (`compress_bar`), the status what became of it (`poll_compress`).
    fn start_compress(&mut self, ctx: &egui::Context, paths: Vec<PathBuf>, format: Format) {
        let Some(first) = paths.first() else { return };
        let parent = first.parent().map(Path::to_path_buf).unwrap_or_default();
        let base = if paths.len() == 1 {
            first.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
        } else {
            "Archive".into()
        };
        let file = format!("{base}.{}", format.ext());
        let c = ctx.clone();
        self.ask_drive(
            ctx,
            &format!("Compressing {file}"),
            move || fileops::refuse_trash(&parent).map(|()| (parent, file)),
            move |app, to| match to {
                Ok((parent, name)) => app.compress_into(&c, parent, name, paths, format),
                Err(e) => app.status = format!("Couldn't create the archive: {e}"),
            },
        );
    }

    /// The archive gets `name`, or the next free one of its kind, once it is whole.
    fn compress_into(&mut self, ctx: &egui::Context, parent: PathBuf, name: String, paths: Vec<PathBuf>, format: Format) {
        let percent = Arc::new(std::sync::atomic::AtomicU8::new(0));
        let (tx, rx) = channel();
        let (c, p, n) = (ctx.clone(), percent.clone(), name.clone());
        std::thread::spawn(move || {
            let mut on = |v| {
                p.store(v, std::sync::atomic::Ordering::Relaxed);
                c.request_repaint();
            };
            let _ = tx.send(match archive::make(&parent, &n, &paths, format, Arc::new(minos_core::flush::Drives), &mut on) {
                Ok(p) => format!("Created {}", p.file_name().unwrap_or_default().to_string_lossy()),
                Err(e) => format!("Couldn't create the archive: {e}"),
            });
            c.request_repaint();
        });
        self.compressing.push(Compressing { name, percent, done: rx });
    }

    fn poll_compress(&mut self) {
        let mut done = vec![];
        self.compressing.retain(|j| match j.done.try_recv() {
            Ok(m) => {
                done.push(m);
                false
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => true,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => false,
        });
        if !done.is_empty() {
            self.status = done.join("; ");
            self.reload_all();
        }
    }

    /// What is taken out of an archive (Extract here, Extract to a new folder, a paste, a file to open): each archive is a
    /// transfer in the transfers list (progress, speed, Cancel); the status line says what happened when it ends
    /// (`poll_transfer`). Of a file to open nothing is said before that.
    fn start_extract(&mut self, ctx: &egui::Context, jobs: Vec<ExtractSpec>) {
        if jobs.iter().any(|j| j.put != Put::Open) {
            let checked = jobs.iter().all(|j| archive::checked(&j.archive));
            self.status = if checked { "Extracting (Heimdall checks each file)…" } else { "Extracting…" }.into();
        }
        for j in jobs {
            self.transfers.push_extract(ctx, j);
        }
    }

    /// The pop-up for an archive Heimdall refused: Allow runs that one extraction again with `--allow-large`; Don't allow and OK
    /// leave it (nothing was unpacked).
    fn poll_refusals(&mut self, ctx: &egui::Context, pal: &Palette) {
        match self.refusals.show(ctx, pal) {
            Some(refused::Answer::Allow(spec)) => self.start_extract(ctx, vec![spec]),
            Some(refused::Answer::Dismissed(name)) => self.status = format!("Not extracted: {name}"),
            None => {}
        }
    }

    /// The Remove hidden info windows: Stop while one runs, then what was removed (with Show), nothing found, or Failed. They stand
    /// on the others, which are `up` high.
    fn poll_strips(&mut self, ctx: &egui::Context, pal: &Palette, mut up: f32) {
        let mut close = vec![];
        let mut show: Option<PathBuf> = None;
        let mut status: Option<String> = None;
        for job in &mut self.strips {
            if job.result.is_none() {
                if let Ok(r) = job.rx.try_recv() {
                    let r = r.map_err(|e| if job.stopped { "Stopped".into() } else { e });
                    status = Some(match &r {
                        Ok(privacy::Stripped { wrote: Some(p), .. }) => {
                            format!("Clean copy saved: {}", p.file_name().unwrap_or_default().to_string_lossy())
                        }
                        Ok(_) => format!("No hidden info found in {}", job.name),
                        Err(_) if job.stopped => format!("Stopped removing hidden info from {}", job.name),
                        Err(e) => format!("Couldn't remove hidden info from {}: {e}", job.name),
                    });
                    job.result = Some(r);
                }
            }
            let mut open = true;
            let shown = smallwin::window(egui::Id::unique(("minos-strip", job.id)), format!("Remove hidden info: {}", job.name))
                .width(360.0)
                .stays(job.result.is_none())
                .at(Align2::RIGHT_BOTTOM, vec2(-16.0, -up))
                .show(ctx, |ui| {
                    match &job.result {
                        None => {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.label("Saving a clean copy. The original won't change.");
                            });
                            if smallwin::answers(ui, pal, [smallwin::quiet("Stop", ())]).is_some() && !job.stopped {
                                job.stopped = true;
                                // SAFETY: kill(2) on the child we started and have not waited for yet
                                unsafe { libc::kill(job.pid as libc::pid_t, libc::SIGTERM) };
                            }
                        }
                        Some(Ok(privacy::Stripped { wrote: Some(p), removed })) => {
                            ui.label(RichText::new("Done").strong());
                            ui.label(format!("Saved as {}", p.file_name().unwrap_or_default().to_string_lossy()));
                            if !removed.is_empty() {
                                ui.add_space(4.0);
                                ui.label(RichText::new("Removed:").small().color(pal.dim));
                                for r in removed.iter().take(40) {
                                    ui.label(RichText::new(format!("• {r}")).small());
                                }
                            }
                            let line = [smallwin::aside("Show", Some(p.clone())), smallwin::quiet("Close", None)];
                            if let Some(pressed) = smallwin::answers(ui, pal, line) {
                                (open, show) = (false, pressed);
                            }
                        }
                        Some(Ok(_)) => {
                            ui.label(RichText::new("No hidden info found").strong());
                            ui.label(RichText::new("No copy was saved because there was nothing to remove").small().color(pal.dim));
                            open = smallwin::answers(ui, pal, [smallwin::quiet("Close", ())]).is_none();
                        }
                        Some(Err(e)) => {
                            ui.label(RichText::new(if job.stopped { "Stopped" } else { "Failed" }).strong().color(pal.red));
                            if !job.stopped {
                                ui.label(e);
                            }
                            ui.label(RichText::new("No copy was saved, and the original wasn't changed").small().color(pal.dim));
                            open = smallwin::answers(ui, pal, [smallwin::quiet("Close", ())]).is_none();
                        }
                    }
                });
            if let Some(s) = shown {
                up += s.response.rect.height() + 8.0;
                open &= !s.escaped;
            }
            if !open {
                close.push(job.id);
            }
        }
        if let Some(s) = status {
            self.status = s;
            self.reload_all();
        }
        self.strips.retain(|j| !close.contains(&j.id));
        if let Some(p) = show {
            if let Some(dir) = p.parent().map(Path::to_path_buf) {
                let (pi, hidden) = (self.focus, self.st.show_hidden);
                let sort = self.panes[pi].sort;
                let t = self.panes[pi].cur();
                t.navigate(dir, sort, hidden);
                t.selected.clear();
                t.selected.insert(p);
            }
        }
    }

    /// Take what the transfers report; when one has ended, moved items' tags follow them and the folders are read again.
    fn poll_transfer(&mut self, ctx: &egui::Context) {
        for transfers::Finished { out, mv, dest, going, extracted, converted } in self.transfers.poll(ctx) {
            if let Some((spec, done)) = converted {
                self.status = done.said(&spec);
                self.journal.add(Deed::made("converted", done.made));
                self.dirty = true;
                self.reload_all();
                continue;
            }
            if let Some(x) = extracted {
                self.status = x.said();
                let opening = x.spec.put == Put::Open;
                match (x.result, x.refusal) {
                    (Err(_), Some(r)) => self.refusals.push(x.spec, r),
                    (Ok(out), _) if opening => open_with_system(&out.at),
                    _ => {}
                }
                if !opening {
                    self.journal.add(Deed::made("extracted", x.unpacked));
                    self.dirty = true;
                    self.reload_all();
                }
                continue;
            }
            if let Some(going) = going {
                self.went(ctx, going, out);
                continue;
            }
            self.journal.add(Deed::transfer(mv, &dest, &out.done, &out.placed));
            let fileops::Outcome { stats, done, stopped, .. } = out;
            if mv {
                let gone = move || done.into_iter().filter(|(src, _)| !src.exists()).collect::<Vec<_>>();
                self.ask_drive(ctx, "", gone, |app, gone| {
                    for (src, new) in &gone {
                        app.st.rekey(src, new);
                    }
                    let ways: Vec<_> = gone.into_iter().map(|(from, to)| Pair { from, to }).collect();
                    app.drawer.moved(&ways);
                    app.dirty = true;
                });
            }
            let mut parts = vec![];
            if stats.copied > 0 {
                parts.push(format!("{} {}", if mv { "moved" } else { "copied" }, stats.copied));
            }
            if stats.replaced > 0 {
                parts.push(format!("replaced {}", stats.replaced));
            }
            if stats.kept_both > 0 {
                parts.push(format!("kept both {}", stats.kept_both));
            }
            if stats.skipped > 0 {
                parts.push(format!("skipped {}", stats.skipped));
            }
            if stats.same > 0 {
                parts.push(format!("{} already there", stats.same));
            }
            parts.extend(fileops::unwritten_status(&stats));
            if !stats.errors.is_empty() {
                parts.push(format!("{} failed: {}", stats.errors.len(), stats.errors[0]));
            }
            let head = if stopped { "Stopped" } else { "Done" };
            self.status = if parts.is_empty() {
                format!("{head}: nothing to do in {}", dest.display())
            } else {
                format!("{head}: {} ({})", parts.join(", "), dest.display())
            };
            self.dirty = true;
            self.reload_all();
        }
    }

    /// Tabs showing This PC or a disk list drives: shown again when drives change. A tab in a folder of a drive that is gone goes
    /// to This PC.
    fn reload_virtual(&mut self) {
        let hidden = self.st.show_hidden;
        for p in &mut self.panes {
            let sort = p.sort;
            for t in &mut p.tabs {
                let dir = t.dir();
                if places::is_virtual(&dir) {
                    t.reload(sort, hidden);
                } else if dir.starts_with("/run/media") && gone(&dir) {
                    t.navigate(places::this_pc(), sort, hidden);
                }
            }
        }
    }

    /// A removable drive seen for the first time is opened (mounted), as Windows does; one ejected and plugged in again is new
    /// again, since it was gone in between.
    fn open_new_drives(&mut self, ctx: &egui::Context) {
        let present: BTreeSet<String> = self.disks.iter().map(|d| d.name.clone()).collect();
        self.seen_disks.retain(|n| present.contains(n));
        for d in self.disks.iter().filter(|d| d.removable && !d.holds_system()) {
            if !self.seen_disks.insert(d.name.clone()) {
                continue;
            }
            let mut parts = devices::unmounted_parts(d);
            parts.retain(|p| self.open_disk.as_ref() != Some(p));
            let parts: Vec<_> = parts.into_iter().map(|p| (self.part_label(&p), p)).collect();
            if parts.is_empty() {
                continue;
            }
            let (tx, c, name, disk) = (self.dev_tx.clone(), ctx.clone(), d.display_name(), d.name.clone());
            self.arriving.push(disk.clone());
            std::thread::spawn(move || {
                let closed = open_by_itself(&parts);
                let msg = if closed.is_empty() { format!("{name} is ready") } else { closed.join(". ") };
                let _ = tx.send(DevEvent::Arrived(disk, msg));
                c.request_repaint();
            });
        }
    }

    /// Whether the drive `d` is still being opened by itself, which the window says then. What is asked about is opened after the
    /// answer, so a drive that is ejected before that would be open again when it is taken out.
    fn still_opening(&mut self, d: &places::Disk) -> bool {
        let opening = self.arriving.contains(&d.name);
        if opening {
            self.status = format!("Still in progress: Opening {}", d.display_name());
        }
        opening
    }

    /// What a partition is called: "PHOTOS (sdb1)".
    fn part_label(&self, part: &str) -> String {
        let listed = self.disks.iter().flat_map(|d| &d.parts).find(|p| p.name == part);
        listed.map_or_else(|| part.into(), |p| p.label.clone())
    }

    /// Opens a partition in pane `p`, for a click on it. Whether a hibernated system has it open is asked first.
    fn open_part(&mut self, ctx: &egui::Context, p: usize, part: String) {
        let name = self.part_label(&part);
        if self.dev_busy.is_none() {
            // about another disk: their buttons must not count for this one
            (self.disk_ask, self.unlock_ask) = (None, None);
        }
        let listed = self.disks.iter().flat_map(|d| &d.parts).find(|x| x.name == part);
        if let Some(why) = listed.and_then(devices::no_files) {
            self.status = format!("Can't open {name}: {why}");
            return;
        }
        if let Some(locked) = listed.filter(|x| x.locked() && self.dev_busy.is_none()) {
            // (what is on it, and so its label, is not known yet)
            let drive = self.disks.iter().find(|d| d.parts.iter().any(|x| x.name == part) && locked.volume.is_empty());
            let name = drive.map_or(name.clone(), |d| format!("{} ({part})", d.display_name()));
            match Device::named(&part) {
                Ok(device) => self.unlock_ask = Some(UnlockAsk::new(p, name, device, locked.fs == places::BITLOCKER)),
                Err(e) => self.status = format!("Couldn't open {name}: {e}"),
            }
            return;
        }
        let part = listed.map_or(part, |x| x.device().to_string());
        let what = match hibernated::asks() {
            true => format!("Checking if a hibernated system is using {name}"),
            false => format!("Opening {name}"),
        };
        self.dev_job(ctx, what, move || match Device::named(&part) {
            Err(e) => opened(p, &name, Err(e)),
            Ok(device) => open_device(p, name, device),
        });
    }

    /// The ask for the password of an encrypted disk, and what was answered.
    fn unlock_dialog(&mut self, ctx: &egui::Context, pal: &Palette) {
        let Some(open) = self.unlock_ask.as_mut().and_then(|a| a.show(ctx, pal)) else { return };
        let Some(mut ask) = self.unlock_ask.take().filter(|_| open) else { return };
        self.dev_job(ctx, format!("Opening {}", ask.name), move || {
            let mut password = ask.password();
            let unlocked = ask.device.unlock(&password);
            zeroize::Zeroize::zeroize(&mut password);
            match unlocked {
                Ok(device) => open_device(ask.pane, ask.name.clone(), device),
                Err(devices::Locked::WrongPassword) => DevEvent::Locked(ask.again()),
                Err(devices::Locked::Failed(e)) => opened(ask.pane, &ask.name, Err(e)),
            }
        });
    }

    /// The ask before a disk is opened that a hibernated system may have open, and what was answered.
    fn disk_ask_dialog(&mut self, ctx: &egui::Context, pal: &Palette) {
        let Some(open) = self.disk_ask.as_mut().and_then(|a| a.show(ctx, pal)) else { return };
        let Some(DiskAsk { pane, name, device, .. }) = self.disk_ask.take().filter(|_| open) else { return };
        self.dev_job(ctx, format!("Opening {name}"), move || opened(pane, &name, device.mount()));
    }

    /// What a click on a drive does: one with a single partition is opened, else it goes to where it is open or to its partitions.
    fn drive_click(&self, d: &places::Disk) -> Action {
        match &devices::closed_parts(d)[..] {
            [part] if d.removable && d.mounted_usage().is_none() => Action::Mount(self.focus, part.name.clone()),
            _ => Action::Go(self.focus, d.open_path()),
        }
    }

    /// Runs a drive job in the background; its result comes back as a status line (and maybe a folder to open).
    fn dev_job(&mut self, ctx: &egui::Context, what: String, job: impl FnOnce() -> DevEvent + Send + 'static) {
        if let Some(b) = &self.dev_busy {
            self.status = format!("Still in progress: {b}");
            return;
        }
        self.status = format!("{what}…");
        self.dev_busy = Some(what);
        let (tx, c) = (self.dev_tx.clone(), ctx.clone());
        self.dev_jobs.start(move || {
            let _ = tx.send(job());
            c.request_repaint();
        });
    }

    /// Ask before the trash at `root` is emptied (once, naming how many items go: those it holds now, nothing trashed after the
    /// ask), or say there is nothing to empty.
    fn ask_empty_trash(&mut self, ctx: &egui::Context, root: PathBuf) {
        let (name, at) = (trash::name(&root, self.st.layout.trash_name()), root.clone());
        self.ask_drive(
            ctx,
            &format!("Checking the {name}"),
            move || (fileops::trash_items(&at), fileops::refused(&at)),
            move |app, (items, refused)| {
                if items.is_empty() && !refused.is_empty() {
                    app.status = refused.join("; ");
                } else if items.is_empty() {
                    app.status = format!("The {name} is already empty");
                } else {
                    app.trash_ask = Some(TrashAsk::Empty(root, items));
                }
            },
        );
    }

    /// Ask before items of a trash are deleted for good (once; a single item is named).
    fn ask_delete_for_good(&mut self, ctx: &egui::Context, items: Vec<PathBuf>) {
        if items.iter().any(|p| archive::inside(p)) {
            self.status = IN_ARCHIVE_STAYS.into();
        } else if let Some(root) = items.first().and_then(|p| fileops::trash_of(p)) {
            let look = move || Asked::all(items);
            let what = format!("Checking the {}", trash::name(&root, self.st.layout.trash_name()));
            self.ask_drive(ctx, &what, look, move |app, items| app.trash_ask = Some(TrashAsk::Items(root, items)));
        }
    }

    /// The ask before something is deleted for good: Cancel is the button Enter presses.
    fn trash_ask_dialog(&mut self, ctx: &egui::Context, pal: &Palette) {
        let Some(ask) = &self.trash_ask else { return };
        let trash = self.st.layout.trash_name();
        let chosen = |items: &[Asked]| {
            let name = items.first().and_then(|i| i.path.file_name()).map(|n| n.to_string_lossy());
            delete_question(items.len(), name.as_deref())
        };
        let (title, lines) = match ask {
            TrashAsk::Empty(root, items) => {
                let mut lines = vec![empty_question(items.len(), &trash::name(root, trash))];
                if drivetrash::is_home(&root.join("files")) {
                    let stays = |e: &trash::Elsewhere| format!("Items in the {} won't be deleted.", trash::name(&e.root, trash));
                    lines.extend(self.drive_trashes.all().iter().map(stays));
                }
                (self.st.layout.empty_trash_label(), lines)
            }
            TrashAsk::Items(_, items) => ("Delete permanently", vec![chosen(items)]),
            TrashAsk::NoTrash(why, items, _) => ("Delete permanently", vec![why.clone(), chosen(items)]),
        };
        let mut answer = None;
        let shown = smallwin::window(egui::Id::unique("minos-empty-trash"), title).show(ctx, |ui| {
            for l in lines {
                ui.label(l);
            }
            ui.label("This can't be undone.");
            // Enter chooses Cancel unless the other button was moved to
            let no = smallwin::quiet("Cancel", false).focus(stop::free(ctx));
            answer = smallwin::answers(ui, pal, [no, smallwin::dangerous("Delete permanently", true)]);
        });
        if answer == Some(false) || shown.is_some_and(|s| s.escaped) {
            self.trash_ask = None;
        }
        if answer == Some(true) {
            let journal = self.journal.clone();
            let done = move |r: fileops::Emptied, of: Option<u64>| {
                match of {
                    Some(step) => journal.end(step, None),
                    None => journal.add(Deed::deleted_for_good(r.removed)),
                }
                DevEvent::Done(fileops::emptied_status(&r), None)
            };
            match self.trash_ask.take() {
                Some(TrashAsk::Empty(root, items)) => self.dev_job(ctx, format!("Emptying the {}", trash::name(&root, trash)), move || {
                    done(fileops::empty_trash(&root, &items), None)
                }),
                Some(TrashAsk::Items(root, items)) => {
                    let what = format!("Deleting from the {}", trash::name(&root, trash));
                    self.dev_job(ctx, what, move || done(fileops::delete_from_trash(&root, &items), None))
                }
                Some(TrashAsk::NoTrash(_, items, of)) => self.dev_job(ctx, "Deleting permanently".into(), move || {
                    let r = fileops::delete_for_good(&items);
                    items.iter().map(|i| &i.path).filter(|p| std::fs::symlink_metadata(p).is_err()).for_each(|p| tagged::gone(p));
                    done(r, of)
                }),
                None => {}
            }
        }
    }

    /// The Format dialog: file system, name, and a confirmation that everything on the drive is erased.
    fn format_dialog(&mut self, ctx: &egui::Context, pal: &Palette) {
        let Some(f) = &mut self.format_form else { return };
        let Some(d) = self.disks.iter().find(|d| d.name == f.disk).cloned() else {
            self.format_form = None;
            return;
        };
        let mut answer = None;
        let shown = smallwin::window(egui::Id::unique("minos-format"), format!("Format {}", d.display_name())).show(ctx, |ui| {
            ui.label(format!("{}{} ({})", if d.model.is_empty() { String::new() } else { format!("{} ", d.model) }, listing::human_size(d.size), d.name));
            ui.add_space(6.0);
            ui.label("File system");
            // only the file systems whose mkfs program is installed (NTFS needs ntfs-3g)
            for i in devices::formats() {
                let (name, _, _, _, about) = devices::FORMATS[i];
                if theme::radio(ui, pal, f.fs == i, name).on_hover_text(about).clicked() {
                    f.fs = i;
                }
            }
            ui.label(RichText::new(devices::FORMATS[f.fs].4).small().color(pal.dim));
            ui.add_space(6.0);
            ui.label("Name");
            ui.add(egui::TextEdit::singleline(&mut f.label).desired_width(f32::INFINITY));
            let shown = devices::clean_label(f.fs, &f.label);
            if shown != f.label {
                ui.label(RichText::new(format!("Will be named: {shown}")).small().color(pal.dim));
            }
            ui.add_space(6.0);
            ui.label(RichText::new(format!("This erases the whole drive and creates one {} partition that fills it, even if it has an ISO or other partitions on it now.", listing::human_size(d.size))).small());
            ui.checkbox(&mut f.sure, format!("Erase everything on {}", d.display_name()));
            answer = smallwin::answers(ui, pal, [smallwin::quiet("Cancel", false), smallwin::dangerous("Format", true).on(f.sure)]);
        });
        if answer == Some(false) || shown.is_some_and(|s| s.escaped) {
            self.format_form = None;
        }
        if answer == Some(true) && !self.still_opening(&d) {
            let f = self.format_form.take().unwrap();
            let fsname = devices::FORMATS[f.fs].0;
            self.dev_job(ctx, format!("Formatting {} as {fsname}", d.display_name()), move || match devices::format(&d, f.fs, &f.label) {
                Ok(()) => DevEvent::Done(format!("Formatted as {fsname}"), None),
                Err(e @ devices::Stuck::InUse(_)) => DevEvent::InUse(d.name, format!("Couldn't format: {e}"), false),
                Err(e) => DevEvent::Done(format!("Couldn't format: {e}"), None),
            });
        }
    }

    /// Which programs use the drive `name`; `eject`: it was to be taken out.
    fn drive_used_by(&mut self, ctx: &egui::Context, name: &str, eject: bool) {
        let Some(d) = self.disks.iter().find(|d| d.name == name) else { return };
        let mounts: Vec<PathBuf> = d.parts.iter().flat_map(|p| p.mounts.iter().map(PathBuf::from)).collect();
        if !mounts.is_empty() {
            self.used_by = Some(usedby::UsedBy::new(ctx, d.display_name(), mounts, Some(usedby::Drive::new(d, eject))));
        }
    }

    fn used_by_dialog(&mut self, ctx: &egui::Context, pal: &Palette, actions: &mut Vec<Action>) {
        // (it can come by itself while something else asks: that is first)
        if self.finder.is_some() || self.disk_ask.is_some() || self.unlock_ask.is_some() || self.trash_ask.is_some() {
            return;
        }
        match self.used_by.as_mut().and_then(|u| u.show(ctx, pal)) {
            None => return,
            Some(usedby::Answer::Close) => {}
            Some(usedby::Answer::Gone(name)) => self.status = format!("{name} was removed"),
            Some(usedby::Answer::Eject(drive)) => actions.push(Action::Eject(drive)),
        }
        self.used_by = None;
    }

    fn wait_list_dialog(&mut self, ctx: &egui::Context, pal: &Palette, actions: &mut Vec<Action>) {
        // (the other one can come by itself: that is first)
        if self.finder.is_some() || self.used_by.is_some() {
            return;
        }
        match self.wait_list.as_mut().and_then(|w| w.show(ctx, pal)) {
            None => return,
            Some(waitlist::Answer::Close) => {}
            Some(waitlist::Answer::Manage) => actions.push(Action::ManageCloud),
            Some(waitlist::Answer::Open(file)) => actions.extend(file.parent().map(|dir| Action::Go(self.focus, dir.into()))),
        }
        self.wait_list = None;
    }

    /// The disks again.
    fn read_disks(&mut self) {
        self.disks = places::disks();
        self.ask_drives();
    }

    /// Without lsblk the sidebar has the mounted drives instead of the disks. Each is asked how full it is, which a cloud or network
    /// drive can take minutes to say: on a thread.
    fn ask_drives(&mut self) {
        if !self.disks.is_empty() {
            return;
        }
        if let Some(again) = &mut self.drives_asked {
            *again = true;
            return;
        }
        self.drives_asked = Some(false);
        let (tx, ctx) = (self.drives_tx.clone(), self.dev_ctx.lock().ok().and_then(|c| c.clone()));
        std::thread::spawn(move || {
            let _ = tx.send(places::drives());
            if let Some(c) = ctx {
                c.request_repaint();
            }
        });
    }

    fn reload_all(&mut self) {
        self.drive_trashes.changed = true;
        self.drawer.again = true;
        self.foot.seen = false;
        self.read_disks();
        for p in &mut self.panes {
            p.reload(self.st.show_hidden, |_| true);
        }
    }

    /// A file or folder just made (or why it was not): its name is asked for.
    fn made(&mut self, what: &str, made: std::io::Result<PathBuf>) {
        match made {
            Ok(new) => {
                self.status = format!("{what} created");
                self.journal.add(Deed::made("created", vec![new.clone()]));
                self.reload_all();
                self.rename = Some(RenameDlg { text: new.file_name().unwrap().to_string_lossy().into_owned(), path: new, fresh: true });
            }
            Err(e) => self.status = format!("Couldn't create the {}: {e}", what.to_lowercase()),
        }
    }

    fn sync_state(&mut self) {
        let (l, r) = (self.panes[0].saved(), self.panes[1].saved());
        if l != self.st.tabs
            || r != self.st.right_tabs
            || self.panes[0].active != self.st.active
            || self.panes[1].active != self.st.right_active
        {
            self.st.tabs = l;
            self.st.right_tabs = r;
            self.st.active = self.panes[0].active;
            self.st.right_active = self.panes[1].active;
            self.dirty = true;
        }
    }

    fn save(&mut self) {
        if let Some(p) = &self.st_path {
            let mut st = self.st.clone();
            if self.detached {
                // the tabs saved for next time stay the main window's
                let saved = State::load_from(p);
                (st.tabs, st.active, st.split, st.right_tabs, st.right_active) =
                    (saved.tabs, saved.active, saved.split, saved.right_tabs, saved.right_active);
            }
            if let Err(e) = st.save_to(p) {
                self.status = format!("Couldn't save settings: {e}");
            }
        }
        self.dirty = false;
        self.last_saved = Instant::now();
    }

    /// A drive selected in "This PC" gets a usage summary instead of a folder listing.
    fn drive_preview(&self, want: &[PathBuf]) -> Option<PreviewData> {
        let [path] = want else { return None };
        let p = &self.panes[self.focus];
        let t = &p.tabs[p.active];
        if places::is_virtual(&t.dir()) {
            let e = t.entries.iter().find(|e| e.path == *path);
            e.and_then(|e| e.usage.map(|(total, free)| preview::drive(&e.name, total, free)))
        } else if places::is_this_pc(path) {
            Some(preview::message(&places::pc_name(), "Your drives", "Select a drive to see how full it is"))
        } else {
            None
        }
    }

    fn selected_in_focus(&self) -> Vec<PathBuf> {
        let p = &self.panes[self.focus];
        p.tabs[p.active].selected.iter().cloned().collect()
    }

    fn apply(&mut self, ctx: &egui::Context, actions: Vec<Action>) {
        let hidden = self.st.show_hidden;
        let mut queue: std::collections::VecDeque<Action> = actions.into();
        while let Some(a) = queue.pop_front() {
            match a {
                Action::Step(side) => self.step(ctx, side),
                Action::Forget(step) => self.journal.end(step, None),
                Action::RecentChanges => self.recent = !self.recent,
                Action::Focus(p) => self.focus = p,
                Action::TogglePreview => {
                    self.st.preview = !self.st.preview;
                    self.dirty = true;
                }
                Action::Up(p) => {
                    let cur = self.panes[p].tabs[self.panes[p].active].dir();
                    if !places::is_this_pc(&cur) {
                        let target = match cur.parent() {
                            Some(par) if !par.as_os_str().is_empty() => par.to_path_buf(),
                            _ => places::this_pc(), // a drive root: up is "This PC"
                        };
                        self.focus = p;
                        let sort = self.panes[p].sort;
                        self.panes[p].cur().navigate(target, sort, hidden);
                    }
                }
                Action::SelectAll(p) => {
                    let t = self.panes[p].cur();
                    let all: Vec<PathBuf> = t.order(hidden, GroupBy::None).into_iter().map(|i| t.shown()[i].path.clone()).collect();
                    t.selected = all.into_iter().collect();
                }
                Action::Search(p) => {
                    let t = self.panes[p].cur();
                    (t.search_open, t.search_focus) = (true, true);
                }
                Action::FullScreen => {
                    let full = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(!full));
                }
                Action::Find(what) => self.open_finder(ctx, what),
                Action::EditAddress(p) => {
                    let t = self.panes[p].cur();
                    t.editing = true;
                    t.edit_fresh = true;
                    t.address = if places::is_virtual(&t.dir()) { String::new() } else { t.dir().to_string_lossy().into_owned() };
                }
                Action::NewFile(p) => {
                    let dir = self.panes[p].tabs[self.panes[p].active].dir();
                    if places::is_virtual(&dir) || archive::split(&dir).is_some() || fileops::in_trash_tree(&dir) {
                        self.status = "Open a regular folder first (archives are read-only here)".into();
                        continue;
                    }
                    self.ask_drive(ctx, "Creating the file", move || fileops::new_file(&dir), |app, made| app.made("File", made));
                }
                Action::PastePicture(p, picture) => {
                    let dir = self.panes[p].tabs[self.panes[p].active].dir();
                    if places::is_virtual(&dir) || archive::split(&dir).is_some() || fileops::in_trash_tree(&dir) {
                        self.status = "Open a regular folder to paste the picture into".into();
                        continue;
                    }
                    let save = move || fileops::new_picture(&dir, &png(&picture)?, std::time::SystemTime::now());
                    self.ask_drive(ctx, "Saving the picture", save, |app, made| app.made("Picture", made));
                }
                // the program that asks could open nothing that is in an archive: here it is a file to choose like any other
                Action::Go(_, path) if self.picker.is_some() && archive::split(&path).is_some() => {
                    queue.extend(archive::split(&path).map(|(archive, _)| Action::OpenFile(archive)));
                }
                Action::Go(p, path) => {
                    self.focus = p;
                    let sort = self.panes[p].sort;
                    let t = self.panes[p].cur();
                    // whether a slow drive has such a folder is asked on the listing's own thread
                    if places::may_stall(&path) || path.is_dir() || places::is_virtual(&path) || archive::split(&path).is_some() {
                        t.navigate(path, sort, hidden);
                    } else if let Some(part) = path.to_string_lossy().strip_prefix(places::PART_PREFIX) {
                        queue.push_back(Action::Mount(p, part.to_string()));
                    } else {
                        t.error = Some(format!("{} isn't a folder", path.display()));
                    }
                }
                Action::OpenTab(p, path) => {
                    let sort = self.panes[p].sort;
                    self.panes[p].tabs.push(TabView::new(path, false, sort, hidden));
                    self.panes[p].active = self.panes[p].tabs.len() - 1;
                }
                Action::CloseTab(p, i) => {
                    let pane = &mut self.panes[p];
                    if pane.tabs.len() > 1 && !pane.tabs[i].tab.pinned {
                        let gone = pane.tabs.remove(i);
                        self.closed_tabs.push((p, gone.dir()));
                        self.closed_tabs.drain(..self.closed_tabs.len().saturating_sub(20));
                        pane.active = pane.active.min(pane.tabs.len() - 1);
                    }
                }
                Action::NewTab(p) => {
                    let path = if yggdrasil_conf::PanelConf::load().minos_new_tab == yggdrasil_conf::StartIn::Home {
                        dirs::home_dir().unwrap_or_else(|| PathBuf::from("/"))
                    } else {
                        self.panes[p].tabs[self.panes[p].active].dir()
                    };
                    queue.push_front(Action::OpenTab(p, path));
                }
                Action::ReopenTab => {
                    if let Some((p, path)) = self.closed_tabs.pop() {
                        let sort = self.panes[p].sort;
                        self.panes[p].tabs.push(TabView::new(path, false, sort, hidden));
                        self.panes[p].active = self.panes[p].tabs.len() - 1;
                        self.focus = p;
                    }
                }
                Action::Back(p) => {
                    let sort = self.panes[p].sort;
                    let t = self.panes[p].cur();
                    if t.tab.history.back().is_some() {
                        t.search = None;
                        t.results = None;
                        t.reload(sort, hidden);
                    }
                }
                Action::Forward(p) => {
                    let sort = self.panes[p].sort;
                    let t = self.panes[p].cur();
                    if t.tab.history.forward().is_some() {
                        t.search = None;
                        t.results = None;
                        t.reload(sort, hidden);
                    }
                }
                Action::FocusOtherPane => {
                    if self.st.split {
                        self.focus = 1 - self.focus;
                    }
                }
                Action::KeyOpen(p) => {
                    let t = self.panes[p].cur();
                    let sel: Vec<PathBuf> = t.selected.iter().cloned().collect();
                    // the listing knows its folders, in an archive only it does; the drive is asked for a linked one
                    let listed: Vec<&Entry> = t.shown().iter().filter(|e| e.is_dir && t.selected.contains(&e.path)).collect();
                    let is_dir =
                        |s: &PathBuf| listed.iter().any(|e| e.path == *s) || places::is_virtual(s) || (!places::may_stall(s) && s.is_dir());
                    let dirs: BTreeSet<PathBuf> = sel.iter().filter(|s| is_dir(s)).cloned().collect();
                    if sel.len() == 1 && !dirs.is_empty() {
                        queue.push_back(Action::Go(p, sel[0].clone()));
                    } else {
                        for f in sel {
                            if dirs.contains(&f) {
                                self.panes[p].tabs.push(TabView::new(f, false, self.panes[p].sort, hidden));
                            } else if archive::opens(&f) {
                                queue.push_back(Action::Go(p, f));
                            } else {
                                queue.push_back(Action::OpenFile(f));
                            }
                        }
                    }
                }
                Action::KeyNav(p, nav, extend) => {
                    self.focus = p;
                    let dir = self.panes[p].cur().dir();
                    let (gallery, group) = (self.st.view_in(&dir) == ViewMode::Gallery, self.st.group_in(&dir));
                    let cols =
                        if gallery { ctx.data(|d| d.get_temp::<usize>(egui::Id::unique("minos-cols"))).unwrap_or(1).max(1) } else { 1 };
                    // in the details list Left goes to the parent folder and Right into the selected folder
                    if !gallery && matches!(nav, Nav::Left) {
                        queue.push_front(Action::Up(p));
                        continue;
                    }
                    if !gallery && matches!(nav, Nav::Right) {
                        queue.push_front(Action::KeyOpen(p));
                        continue;
                    }
                    let t = self.panes[p].cur();
                    let grouping::Arranged { order, heads } = t.arranged(hidden, group);
                    if order.is_empty() {
                        continue;
                    }
                    let heads: Vec<usize> = heads.iter().map(|(p, _)| *p).collect();
                    let shown = t.shown();
                    let last = order.len() - 1;
                    let cur = t
                        .cursor
                        .as_ref()
                        .filter(|c| t.selected.contains(*c))
                        .or_else(|| t.selected.iter().next())
                        .and_then(|c| order.iter().position(|&i| shown[i].path == *c));
                    let page = 10 * cols;
                    let to = match (cur, nav) {
                        (None, Nav::Up | Nav::End | Nav::PageUp | Nav::Left) => last,
                        (None, _) => 0,
                        (Some(c), Nav::Up) => grouping::grid_step(&heads, order.len(), cols, c, false),
                        (Some(c), Nav::Down) => grouping::grid_step(&heads, order.len(), cols, c, true),
                        (Some(c), Nav::Left) => c.saturating_sub(1),
                        (Some(c), Nav::Right) => (c + 1).min(last),
                        (Some(c), Nav::PageUp) => c.saturating_sub(page),
                        (Some(c), Nav::PageDown) => (c + page).min(last),
                        (Some(_), Nav::Home) => 0,
                        (Some(_), Nav::End) => last,
                    };
                    let from = t.anchor.filter(|_| extend).or(cur).unwrap_or(to).min(last);
                    t.selected.clear();
                    if extend {
                        for &i in &order[from.min(to)..=from.max(to)] {
                            t.selected.insert(t.shown()[i].path.clone());
                        }
                    } else {
                        t.selected.insert(t.shown()[order[to]].path.clone());
                        t.anchor = Some(to);
                    }
                    t.cursor = Some(t.shown()[order[to]].path.clone());
                    ctx.data_mut(|d| d.insert_temp(egui::Id::unique("minos-scroll-row"), (p, to)));
                }
                Action::TypeFind(p, typed) => {
                    let now = ctx.input(|i| i.time);
                    let id = egui::Id::unique("minos-typefind");
                    let (mut buf, at) = ctx.data(|d| d.get_temp::<(String, f64)>(id)).unwrap_or_default();
                    if now - at > 1.0 {
                        buf.clear();
                    }
                    buf.push_str(&typed);
                    ctx.data_mut(|d| d.insert_temp(id, (buf.clone(), now)));
                    let t = self.panes[p].cur();
                    let order = t.order(hidden, self.st.group_in(&t.dir()));
                    let lower = buf.to_lowercase();
                    // typing the same letter again cycles through the names that start with it
                    let start = t
                        .cursor
                        .as_ref()
                        .and_then(|c| order.iter().position(|&i| t.shown()[i].path == *c))
                        .map(|c| if buf.chars().count() == 1 { c + 1 } else { c })
                        .unwrap_or(0);
                    let hit = (0..order.len())
                        .map(|k| (start + k) % order.len())
                        .find(|&k| t.shown()[order[k]].name.to_lowercase().starts_with(&lower));
                    if let Some(k) = hit {
                        let path = t.shown()[order[k]].path.clone();
                        t.selected.clear();
                        t.selected.insert(path.clone());
                        t.anchor = Some(k);
                        t.cursor = Some(path);
                        ctx.data_mut(|d| d.insert_temp(egui::Id::unique("minos-scroll-row"), (p, k)));
                    }
                }
                Action::CloseWindow => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
                Action::SelectTab(p, i) => {
                    self.panes[p].active = i;
                    let sort = self.panes[p].sort;
                    self.panes[p].cur().reload(sort, hidden);
                }
                Action::PinTab(p, i) => self.panes[p].tabs[i].tab.pinned ^= true,
                Action::Reload => self.reload_all(),
                Action::Mount(p, part) => self.open_part(ctx, p, part),
                Action::Eject(name) => {
                    if let Some(d) = self.disks.iter().find(|d| d.name == name).cloned().filter(|d| !self.still_opening(d)) {
                        let shown = d.display_name();
                        // step out of the drive first, or its own tab keeps it busy
                        let sort_hidden = self.st.show_hidden;
                        for pane in &mut self.panes {
                            let sort = pane.sort;
                            for t in &mut pane.tabs {
                                if d.parts.iter().flat_map(|p| &p.mounts).any(|m| t.dir().starts_with(m)) {
                                    t.navigate(places::this_pc(), sort, sort_hidden);
                                }
                            }
                        }
                        self.dev_job(ctx, format!("Ejecting {shown}"), move || match devices::eject(&d) {
                            Ok(()) => DevEvent::Done(format!("It's safe to remove {shown}"), None),
                            Err(e @ devices::Stuck::InUse(_)) => DevEvent::InUse(d.name, format!("Couldn't eject {shown}: {e}"), true),
                            Err(e) => DevEvent::Done(format!("Couldn't eject {shown}: {e}"), None),
                        });
                    }
                }
                Action::UsedBy(paths) => {
                    let name = match &paths[..] {
                        [one] => minos_core::inuse::name_of(one),
                        more => format!("{} items", more.len()),
                    };
                    self.used_by = Some(usedby::UsedBy::new(ctx, name, paths, None));
                }
                Action::DriveUsedBy(name) => self.drive_used_by(ctx, &name, false),
                Action::FormatAsk(name) => {
                    let label = self
                        .disks
                        .iter()
                        .find(|d| d.name == name)
                        .map(|d| d.display_name())
                        .filter(|l| l != "USB Drive")
                        .unwrap_or_else(|| "USB".into());
                    self.format_form = Some(FormatForm { disk: name, fs: 0, label, sure: false });
                }
                Action::Launch(program, package) => match devices::launch(&program, &package) {
                    Ok(()) => self.status = format!("Started {program}"),
                    Err(pkg) if pkg == package => {
                        self.status = format!("{program} isn't installed. Opening a terminal to install {package}");
                        queue.push_back(Action::Install(package));
                    }
                    Err(e) => self.status = e,
                },
                Action::Properties(p) => {
                    let t = &self.panes[p].tabs[self.panes[p].active];
                    let dir = t.dir();
                    if places::is_virtual(&dir) || archive::split(&dir).is_some() || fileops::is_trash_folder(&dir) {
                        continue;
                    }
                    let paths = if t.selected.is_empty() { vec![dir] } else { t.selected.iter().cloned().collect() };
                    self.props = Some(topbar::PropsDlg::open(ctx, paths));
                }
                Action::SetGroup(p, g) => self.change_view(p, |v| v.group = g),
                Action::SetSort(p, s) => self.change_view(p, |v| v.sort = s),
                Action::OwnView(p, own) => self.own_view(p, own),
                Action::ToggleColumn(c) => {
                    self.st.columns.toggle(c);
                    self.dirty = true;
                }
                Action::ToggleSidebar => {
                    self.st.sidebar_hidden = !self.st.sidebar_hidden;
                    self.dirty = true;
                }
                Action::CloudMount(name, open) => self.cloud_drives.mount(ctx, &name, true, open),
                Action::CloudUnmount(name) => {
                    // tabs in the drive step out first (to home), or they would show an empty folder
                    if let Some(at) = self.cloud_drives.list.iter().find(|d| d.name == name).map(|d| d.path().to_path_buf()) {
                        let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("/"));
                        for pane in &mut self.panes {
                            let sort = pane.sort;
                            for t in &mut pane.tabs {
                                if t.dir().starts_with(&at) {
                                    t.navigate(home.clone(), sort, hidden);
                                }
                            }
                        }
                    }
                    self.cloud_drives.mount(ctx, &name, false, false);
                }
                Action::ShowWaiting(label) => {
                    let drive = self.cloud_drives.labeled(&label);
                    self.wait_list = drive.map(|d| {
                        let added = !d.is_proton() || self.proton_added;
                        waitlist::WaitList::new(ctx, d, added)
                    });
                }
                Action::ManageCloud => {
                    if let Err(e) = cloudside::open_settings() {
                        self.status = e;
                    }
                }
                Action::ToGuest(file, way) => {
                    // (what happens from here on Limbo says itself, in a notification)
                    if let Err(e) = throwaway::ask(&file, way) {
                        self.status = format!("Couldn't start Limbo: {e}");
                    }
                }
                Action::Own(a, files) => {
                    let started = a.argv(&files).and_then(|argv| {
                        let mut c = std::process::Command::new(&argv[0]);
                        c.args(&argv[1..]);
                        // it starts where the files are
                        files.first().and_then(|f| f.parent()).map(|dir| c.current_dir(dir));
                        start(c).map_err(|e| e.to_string())
                    });
                    self.status = match started {
                        Ok(()) => format!("{} started", a.name.trim()),
                        Err(e) => format!("Couldn't start {}: {e}", a.name.trim()),
                    };
                }
                Action::OpenTrash { in_tab } => self.open_trash(ctx, in_tab),
                Action::OpenSettings => self.settings_win = Some(settings_win::SettingsWin::open()),
                Action::OpenEventViewer => {
                    if let Err(e) = open_event_viewer() {
                        self.status = e;
                    }
                }
                Action::Install(pkg) => {
                    if let Err(e) = run::install_in_terminal(&pkg) {
                        self.status = format!("Couldn't install {pkg}: {e}");
                    }
                }
                Action::OpenFile(p) if self.picker.is_some() => {
                    let pk = self.picker.as_mut().unwrap();
                    if pk.save {
                        pk.name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    } else if !pk.dir {
                        finish_pick(&self.dev_jobs, &[p]);
                    }
                }
                Action::Privacy(privacy::Entry::ScrubSounds, p) => self.start_scrub(ctx, p),
                Action::Privacy(privacy::Entry::RemoveHidden, p) => self.start_strip(ctx, p),
                Action::RunInTerminal(p) => {
                    let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    self.ask_drive(
                        ctx,
                        &format!("Starting {name}"),
                        move || run::run_in_terminal(&p),
                        move |app, started| {
                            if let Err(e) = started {
                                app.status = format!("Couldn't run {name}: {e}");
                            }
                        },
                    );
                }
                Action::OpenFile(p) => match archive::item(&p) {
                    // on disk, not in /tmp (memory here): what is opened may be large
                    Some(_) => {
                        let copies = yggdrasil_conf::dirs::cache().join("minos-open");
                        self.start_extract(ctx, archive::out_of_archives(&[p], Put::Open, Some(&copies)).0);
                    }
                    None if archive::opens(&p) => queue.push_back(Action::Go(self.focus, p)),
                    None => open_with_system(&p),
                },
                Action::ExtractHere(archives) => {
                    self.start_extract(ctx, archives.into_iter().map(|a| ExtractSpec::all(a, Put::Here)).collect());
                }
                Action::ExtractTo(paths) => {
                    let (mut jobs, archives) = archive::out_of_archives(&paths, Put::NewFolder, None);
                    jobs.extend(archives.into_iter().map(|a| ExtractSpec::all(a, Put::NewFolder)));
                    self.start_extract(ctx, jobs);
                }
                Action::Compress(paths, format) => self.start_compress(ctx, paths, format),
                Action::Convert(spec) => {
                    self.status = format!("Converting {}…", spec.what());
                    self.transfers.push_convert(ctx, spec);
                }
                // nothing is cut out of the trash
                Action::Cut(v) if v.iter().any(|p| in_trash(p) || in_trash_tree(p)) => {}
                Action::Cut(v) if v.iter().any(|p| archive::inside(p)) => {
                    self.status = "Items in an archive can't be cut. Copy them instead.".into();
                }
                Action::Cut(v) => {
                    self.status = format!("{} cut", fileops::items_word(v.len()));
                    let text = uri_list(&v);
                    ctx.copy_text(text.clone());
                    self.clip_text = Some(text);
                    self.clipboard = Some((v, true));
                }
                Action::Copy(v) => {
                    self.status = format!("{} copied", fileops::items_word(v.len()));
                    let text = uri_list(&v);
                    ctx.copy_text(text.clone());
                    self.clip_text = Some(text);
                    self.clipboard = Some((v, false));
                }
                Action::Paste(p) => {
                    let Some((paths, cut)) = self.clipboard.clone() else { continue };
                    let dest = self.panes[p].tabs[self.panes[p].active].dir();
                    if places::is_virtual(&dest) {
                        self.status = "Open a drive or folder to paste into".into();
                        continue;
                    }
                    if archive::split(&dest).is_some() {
                        self.status = "Archives are read-only here. To add files, extract the archive first.".into();
                        continue;
                    }
                    if cut {
                        self.clipboard = None;
                    }
                    let (to, c) = (dest.clone(), ctx.clone());
                    self.ask_drive(
                        ctx,
                        "",
                        move || fileops::leads_into_trash(&to),
                        move |app, trash| {
                            if !trash {
                                app.start_transfer(&c, paths, dest, cut);
                            } else if cut {
                                // nothing is pasted into the trash: what was cut can still go elsewhere
                                app.clipboard.get_or_insert((paths, cut));
                            }
                        },
                    );
                }
                Action::Move(paths, dest) => {
                    if places::is_virtual(&dest) {
                        self.status = "Drop it on a drive or folder".into();
                        continue;
                    }
                    if archive::split(&dest).is_some() {
                        self.status = "Archives are read-only here. To add files, extract the archive first.".into();
                        continue;
                    }
                    // Like Windows: the same drive moves, another drive copies; Shift forces a move, Ctrl a copy.
                    let m = ctx.input(|i| i.modifiers);
                    let mv = if m.shift {
                        true
                    } else if m.command {
                        false
                    } else {
                        same_drive(paths.first(), &dest)
                    };
                    self.let_go(ctx, paths, dest, mv, m.command && !m.shift);
                }
                Action::RenameSeveral(paths) => self.rename_several(ctx, paths),
                Action::IntoDrawer(paths) => self.keep_in_drawer(ctx, paths),
                Action::OutOfDrawer(path) => self.out_of_drawer(Some(&path)),
                Action::Look => self.open_look(ctx),
                Action::EmptyDrawer => self.out_of_drawer(None),
                Action::FromDrawer(mv) => self.bring_here(ctx, mv),
                Action::Rename(path) if archive::inside(&path) => {
                    self.status = "Items in an archive can't be renamed".into();
                }
                // in the trash F2 and a click on the name do nothing
                Action::Rename(path) if fileops::trash_of(&path).is_some() => {}
                Action::Rename(path) => {
                    let text = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    self.rename = Some(RenameDlg { path, text, fresh: true });
                }
                // Delete and the trash button in the trash itself delete for good
                Action::Trash(paths) if !paths.is_empty() && paths.iter().all(|p| in_trash(p) || in_trash_tree(p)) => {
                    self.ask_delete_for_good(ctx, paths)
                }
                Action::DeleteForGood(paths) => self.ask_delete_for_good(ctx, paths),
                Action::Restore(paths) => {
                    if let Some(root) = paths.first().and_then(|p| fileops::trash_of(p)) {
                        let what = format!("Restoring from the {}", trash::name(&root, self.st.layout.trash_name()));
                        let (journal, trash) = (self.journal.clone(), self.st.layout.trash_name());
                        self.dev_job(ctx, what, move || {
                            let r = fileops::restore_from_trash(&root, &paths);
                            let said = fileops::restored_status(&r);
                            journal.add(Deed::restored(r.back, trash, paths));
                            DevEvent::Done(said, None)
                        });
                    }
                }
                Action::Trash(paths) if paths.iter().any(|p| archive::inside(p)) => {
                    self.status = IN_ARCHIVE_STAYS.into();
                }
                Action::Trash(paths) => self.send_to_trash(ctx, paths),
                Action::EmptyTrash(folder) => {
                    if let Some(root) = fileops::trash_of(&folder) {
                        self.ask_empty_trash(ctx, root);
                    }
                }
                Action::NewFolder(p) => {
                    let dir = self.panes[p].tabs[self.panes[p].active].dir();
                    if places::is_virtual(&dir) || archive::split(&dir).is_some() || fileops::in_trash_tree(&dir) {
                        self.status = "Open a regular folder first (archives are read-only here)".into();
                        continue;
                    }
                    self.ask_drive(ctx, "Creating the folder", move || fileops::new_folder(&dir), |app, made| app.made("Folder", made));
                }
                Action::Tag(files, name, on) => self.tag(ctx, files, name, on),
                Action::NewTag(files) => self.ask_new_tag(files),
                Action::ShowTag(name) => self.show_tag(ctx, &name),
                Action::ChangeTag(name) => self.ask_change_tag(name),
                Action::DeleteTag(name) => self.tag_ask = Some(tagging::TagAsk::Delete(name)),
                Action::SetColor(p, c) => {
                    match c {
                        Some(c) => self.st.folder_colors.insert(p, c),
                        None => self.st.folder_colors.remove(&p),
                    };
                    self.dirty = true;
                }
                Action::ToggleFav(p) => {
                    self.st.toggle_favorite(&p);
                    self.dirty = true;
                }
                Action::MoveFav(p, d) => {
                    if let Some(i) = self.st.favorites.iter().position(|f| *f == p) {
                        let j = (i as i32 + d).clamp(0, self.st.favorites.len() as i32 - 1) as usize;
                        self.st.favorites.swap(i, j);
                        self.dirty = true;
                    }
                }
                Action::ReorderFav(from, to) => {
                    if self.st.move_favorite(from, to) {
                        self.dirty = true;
                    }
                }
                Action::MoveTab(p, from, to) => {
                    let pane = &mut self.panes[p];
                    if from < pane.tabs.len() && to <= pane.tabs.len() && to != from && to != from + 1 {
                        let active = pane.tabs[pane.active].dir();
                        let t = pane.tabs.remove(from);
                        let to = if to > from { to - 1 } else { to };
                        pane.tabs.insert(to, t);
                        pane.active = pane.tabs.iter().position(|t| t.dir() == active).unwrap_or(to);
                        self.dirty = true;
                    }
                }
                Action::DetachTab(p, i) => {
                    // a new window with only that folder; the tab leaves this one (a lone tab stays: nothing to tear off)
                    let pane = &self.panes[p];
                    if pane.tabs.len() > 1 && i < pane.tabs.len() {
                        let dir = pane.tabs[i].dir();
                        let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("minos"));
                        match std::process::Command::new(exe).arg("--window").arg(&dir).spawn() {
                            Ok(_) => {
                                let pinned = pane.tabs[i].tab.pinned;
                                if pinned {
                                    self.panes[p].tabs[i].tab.pinned = false;
                                }
                                queue.push_front(Action::CloseTab(p, i));
                            }
                            Err(e) => self.status = format!("Couldn't open a new window: {e}"),
                        }
                    }
                }
                Action::ResetFavs => {
                    self.st.favorites = places::favorites().into_iter().map(|p| p.path).collect();
                    self.dirty = true;
                }
                Action::CopyPath(p) => ctx.copy_text(p.to_string_lossy().into_owned()),
                Action::RetrySync(p) => {
                    if let Some(root) = self.st.proton_mount.clone().filter(|r| p.starts_with(r)) {
                        let name = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                        let what = format!("Uploading {name} to Proton Drive again");
                        self.ask_drive(
                            ctx,
                            &what,
                            move || cloud::retry_sync(&root, &p),
                            move |app, tried| {
                                app.status = match tried {
                                    Ok(1) => format!("Uploading {name} to Proton Drive again…"),
                                    Ok(n) => format!("Uploading {n} files in {name} to Proton Drive again…"),
                                    Err(e) if e.starts_with("Couldn't retry") => e,
                                    Err(e) => format!("Couldn't retry the sync: {e}"),
                                };
                            },
                        );
                    }
                }
                Action::Download(paths) => {
                    let (shared, c) = (self.download_status.clone(), ctx.clone());
                    *shared.lock().unwrap_or_else(|e| e.into_inner()) = Some("Downloading from Proton Drive…".into());
                    std::thread::spawn(move || {
                        let say = |t: String| {
                            *shared.lock().unwrap_or_else(|e| e.into_inner()) = Some(t);
                            c.request_repaint();
                        };
                        let failed = cloud::download(&paths, |done, total| {
                            if total > 1 && done < total {
                                say(format!("Downloading from Proton Drive: {done} of {total} files…"));
                            }
                        });
                        say(if failed == 0 {
                            "Downloaded to your computer".into()
                        } else {
                            format!(
                                "Downloaded, but {failed} file{} couldn't be read. Check Proton Drive's connection",
                                if failed == 1 { "" } else { "s" }
                            )
                        });
                    });
                }
                Action::Verify(name) => {
                    if let Some(link) = self.links.iter().find(|l| l.name == name).cloned() {
                        if !self.verifying.contains(&name) {
                            self.verifying.push(name.clone());
                            let (tx, c) = (self.verify_tx.clone(), ctx.clone());
                            std::thread::spawn(move || {
                                let r = cloud::verify_link(&link);
                                let _ = tx.send((link.name, r));
                                c.request_repaint();
                            });
                        }
                    }
                }
                Action::ToggleSplit => {
                    self.st.split = !self.st.split;
                    self.focus = 0;
                    self.dirty = true;
                }
                Action::SetView(p, to) => self.change_view(p, |v| v.view = to),
                Action::ProtonConnect => {
                    let c = ctx.clone();
                    self.ask_drive(ctx, "Connecting to Proton Drive", cloud::proton_configured, move |app, set_up| {
                        app.apply(&c, vec![Action::ProtonStart(set_up)])
                    });
                }
                Action::ProtonStart(set_up) => {
                    if set_up {
                        // signed in already: the mount is just not running
                        self.proton_busy = true;
                        let (tx, c) = (self.proton_tx.clone(), ctx.clone());
                        std::thread::spawn(move || {
                            let _ = tx.send(cloud::reconnect_proton());
                            c.request_repaint();
                        });
                    } else {
                        self.proton_form = Some(Default::default());
                    }
                }
            }
        }
    }
}

fn section_heading(ui: &mut egui::Ui, pal: &Palette, text: &str) {
    ui.add_space(8.0);
    ui.label(RichText::new(text).strong().size(12.5).color(pal.dim));
    ui.add_space(2.0);
}

/// One row of the sidebar: icon, label, and optionally a usage bar underneath (drives).
#[allow(clippy::too_many_arguments)]
fn side_row(
    ui: &mut egui::Ui,
    pal: &Palette,
    icon: Icon,
    icon_color: Color32,
    sys: &[&str],
    label: &str,
    selected: bool,
    bar: Option<(f32, Color32)>,
) -> egui::Response {
    side_row_with(ui, pal, icon, icon_color, sys, None, label, selected, bar, false)
}

/// A sidebar row. `special` draws a well-known folder's own picture; `drag` lets the row be dragged (favorites).
#[allow(clippy::too_many_arguments)]
fn side_row_with(
    ui: &mut egui::Ui,
    pal: &Palette,
    icon: Icon,
    icon_color: Color32,
    sys: &[&str],
    special: Option<places::Special>,
    label: &str,
    selected: bool,
    bar: Option<(f32, Color32)>,
    drag: bool,
) -> egui::Response {
    let h = if bar.is_some() { 40.0 } else { 28.0 };
    let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), h), if drag { Sense::click_and_drag() } else { Sense::click() });
    // as Settings' sidebar to screen readers: a button named after the place, selected while it is shown
    r.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, selected, label));
    let row = Rect::from_min_size(rect.min, vec2(rect.width(), 28.0));
    if selected {
        ui.painter().rect_filled(row, CornerRadius::same(8), pal.select);
    } else if r.hovered() {
        ui.painter().rect_filled(row, CornerRadius::same(8), pal.hover);
    }
    let icon_rect = Rect::from_min_size(row.min + vec2(8.0, 4.0), vec2(20.0, 20.0));
    if let Some(sp) = special {
        icons::paint_special(ui.painter(), icon_rect, sp);
    } else if sys.is_empty() || !sysicon::paint(ui.painter(), icon_rect, sys) {
        icons::paint(ui.painter(), Rect::from_min_size(row.min + vec2(8.0, 5.0), vec2(18.0, 18.0)), icon, icon_color);
    }
    ui.painter().with_clip_rect(row.shrink2(vec2(4.0, 0.0))).text(
        pos2(row.left() + 34.0, row.center().y),
        Align2::LEFT_CENTER,
        label,
        FontId::proportional(13.5),
        pal.text,
    );
    if let Some((frac, color)) = bar {
        let track = Rect::from_min_size(pos2(row.left() + 8.0, row.bottom() + 1.0), vec2(rect.width() - 16.0, 5.0));
        ui.painter().rect_filled(track, CornerRadius::same(3), pal.border.gamma_multiply(0.7));
        let mut fill = track;
        fill.set_width(track.width() * frac);
        ui.painter().rect_filled(fill, CornerRadius::same(3), color);
    }
    r
}

impl App {
    #[allow(clippy::too_many_arguments)]
    /// `fav`: the row is favorite number `fav` (drawn with its folder's own picture, draggable to a new place).
    fn nav_row(
        &self,
        ui: &mut egui::Ui,
        pal: &Palette,
        icon: Icon,
        icon_color: Color32,
        label: &str,
        path: &Path,
        bar: Option<(f32, Color32)>,
        fav: Option<usize>,
        actions: &mut Vec<Action>,
    ) {
        let selected = {
            let p = &self.panes[self.focus];
            p.tabs[p.active].dir() == path
        };
        // A folder that was given a colour keeps its drawn, tinted icon; the rest use the system theme.
        let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let sys: Vec<&str> = match icon {
            Icon::Cloud => vec!["proton-drive", "folder-cloud", "folder"],
            Icon::Folder if icon_color == pal.folder => sysicon::folder_names(&name),
            _ => vec![],
        };
        // a well-known folder (Desktop, Documents, ...) has its own picture, unless it was given a colour
        let special = fav.and_then(|_| places::special(path)).filter(|_| icon_color == pal.folder);
        let r = side_row_with(ui, pal, icon, icon_color, &sys, special, label, selected, bar, fav.is_some());
        if r.clicked() {
            actions.push(Action::Go(self.focus, path.to_path_buf()));
        }
        // dragging a favorite to a new place: a line shows the gap it would go into
        if let Some(i) = fav {
            r.dnd_set_drag_payload(DragFav(i));
            let after = |r: &egui::Response| ui.input(|inp| inp.pointer.hover_pos()).is_some_and(|p| p.y > r.rect.center().y);
            if r.dnd_hover_payload::<DragFav>().is_some() {
                let y = if after(&r) { r.rect.bottom() } else { r.rect.top() };
                ui.painter()
                    .line_segment([pos2(r.rect.left() + 6.0, y), pos2(r.rect.right() - 6.0, y)], egui::Stroke::new(2.0, pal.accent));
            }
            if let Some(d) = let_go_on::<DragFav>(&r) {
                actions.push(Action::ReorderFav(d.0, if after(&r) { i + 1 } else { i }));
            }
        }
        if r.middle_clicked() {
            actions.push(Action::OpenTab(self.focus, path.to_path_buf()));
        }
        if !places::is_virtual(path) {
            if let Some(p) = drop_on(&r, path, Opens::InFocus) {
                actions.push(Action::Move(p, path.to_path_buf()));
            }
        }
        if fav.is_some() {
            r.context_menu(|ui| {
                if ui.button("Move up").clicked() {
                    actions.push(Action::MoveFav(path.to_path_buf(), -1));
                    ui.close();
                }
                if ui.button("Move down").clicked() {
                    actions.push(Action::MoveFav(path.to_path_buf(), 1));
                    ui.close();
                }
                if ui.button("Remove").clicked() {
                    actions.push(Action::ToggleFav(path.to_path_buf()));
                    ui.close();
                }
            });
        }
    }

    /// A drive under Storage, as Windows shows it: its name, a bar of how full it is, and "7.9 GB free of 106 GB". A removable
    /// drive has an eject button at the right and a right-click menu (open, eject, format, partition, make bootable).
    fn storage_row(&self, ui: &mut egui::Ui, pal: &Palette, d: &places::Disk, actions: &mut Vec<Action>) {
        let target = d.open_path();
        let selected = {
            let p = &self.panes[self.focus];
            let dir = p.tabs[p.active].dir();
            dir == target || dir == places::disk_path(&d.name)
        };
        let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), 58.0), Sense::click());
        r.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, selected, d.display_name()));
        let busy = self.dev_busy.is_some() || self.arriving.contains(&d.name);
        let eject_rect = Rect::from_center_size(pos2(rect.right() - 16.0, rect.top() + 16.0), vec2(24.0, 22.0));
        let over_eject = d.removable && r.hover_pos().is_some_and(|p| eject_rect.contains(p));
        if selected {
            ui.painter().rect_filled(rect, CornerRadius::same(8), pal.select);
        } else if r.hovered() {
            ui.painter().rect_filled(rect, CornerRadius::same(8), pal.hover);
        }
        icons::paint(ui.painter(), Rect::from_min_size(rect.min + vec2(8.0, 7.0), vec2(18.0, 18.0)), Icon::Drive, pal.drive);
        let name_clip = Rect::from_min_max(rect.min, pos2(rect.right() - if d.removable { 32.0 } else { 6.0 }, rect.bottom()));
        ui.painter().with_clip_rect(name_clip).text(
            pos2(rect.left() + 34.0, rect.top() + 16.0),
            Align2::LEFT_CENTER,
            d.display_name(),
            FontId::proportional(13.5),
            pal.text,
        );
        let usage = d.mounted_usage();
        let frac = usage.map(|(t, f)| listing::used_fraction(t, f)).unwrap_or(0.0);
        let track = Rect::from_min_size(pos2(rect.left() + 8.0, rect.top() + 30.0), vec2(rect.width() - 16.0, 6.0));
        ui.painter().rect_filled(track, CornerRadius::same(3), pal.border.gamma_multiply(0.7));
        let mut fill = track;
        fill.set_width(track.width() * frac);
        ui.painter().rect_filled(fill, CornerRadius::same(3), theme::usage_color(pal, frac));
        let line = match usage {
            Some((t, f)) => format!("{} free of {}", listing::human_size(f), listing::human_size(t)),
            None if d.removable && d.parts.iter().any(|p| p.locked()) => format!("{}, locked, click to open", listing::human_size(d.size)),
            None if d.removable => format!("{}, click to open", listing::human_size(d.size)),
            None => listing::human_size(d.size),
        };
        ui.painter().with_clip_rect(rect).text(
            pos2(rect.left() + 8.0, rect.top() + 45.0),
            Align2::LEFT_CENTER,
            line,
            FontId::proportional(11.5),
            pal.dim,
        );
        if d.removable {
            if over_eject {
                ui.painter().rect_filled(eject_rect, CornerRadius::same(6), pal.hover.gamma_multiply(2.0));
            }
            // the eject symbol: a triangle over a bar
            let c = eject_rect.center();
            let col = if over_eject { pal.text } else { pal.dim };
            ui.painter().add(egui::Shape::convex_polygon(
                vec![c + vec2(0.0, -7.0), c + vec2(6.0, 0.5), c + vec2(-6.0, 0.5)],
                col,
                egui::Stroke::NONE,
            ));
            ui.painter().rect_filled(Rect::from_min_max(c + vec2(-6.0, 3.0), c + vec2(6.0, 5.5)), CornerRadius::same(1), col);
        }
        let r = r.on_hover_text(
            format!(
                "{}\n{}",
                if d.model.is_empty() { d.name.clone() } else { format!("{} ({})", d.model, d.name) },
                if d.removable { "Right-click to eject, format, partition, or make bootable" } else { "" }
            )
            .trim()
            .to_string(),
        );
        if r.clicked() {
            if over_eject {
                actions.push(Action::Eject(d.name.clone()));
            } else {
                actions.push(self.drive_click(d));
            }
        }
        if r.middle_clicked() {
            actions.push(Action::OpenTab(self.focus, target.clone()));
        }
        if !d.removable {
            return;
        }
        r.context_menu(|ui| {
            if ui.button("Open").clicked() {
                actions.push(self.drive_click(d));
                ui.close();
            }
            if ui.add_enabled(!busy, egui::Button::new("Eject")).clicked() {
                actions.push(Action::Eject(d.name.clone()));
                ui.close();
            }
            if d.parts.iter().any(|p| !p.mounts.is_empty()) && ui.button("Apps using it").clicked() {
                actions.push(Action::DriveUsedBy(d.name.clone()));
                ui.close();
            }
            ui.separator();
            if ui.add_enabled(!busy, egui::Button::new("Format…")).clicked() {
                actions.push(Action::FormatAsk(d.name.clone()));
                ui.close();
            }
            let (prog, pkg) = devices::PARTITIONER;
            if ui
                .button(if devices::installed(prog) {
                    "Partition with GParted".to_string()
                } else {
                    "Partition with GParted (installs it)".to_string()
                })
                .clicked()
            {
                actions.push(Action::Launch(prog.into(), pkg.into()));
                ui.close();
            }
            ui.menu_button("Make bootable", |ui| {
                for (title, prog, pkg, about) in devices::BOOTABLE {
                    let shown = if devices::installed(prog) { title.to_string() } else { format!("{title} (installs it)") };
                    if ui.button(shown).on_hover_text(about).clicked() {
                        actions.push(Action::Launch(prog.into(), pkg.into()));
                        ui.close();
                    }
                }
            });
        });
    }

    fn sidebar(&self, ui: &mut egui::Ui, pal: &Palette, actions: &mut Vec<Action>) {
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            section_heading(ui, pal, "Places");
            self.nav_row(ui, pal, Icon::Computer, pal.drive, &places::pc_name(), &places::this_pc(), None, None, actions);
            if let Some(home) = dirs::home_dir() {
                self.nav_row(ui, pal, Icon::Home, pal.drive, "Home", &home, None, None, actions);
            }

            section_heading(ui, pal, "Favorites");
            for (i, path) in self.st.favorites.iter().enumerate() {
                let tint = self.st.color_for(path).map(rgb).unwrap_or(pal.folder);
                self.nav_row(ui, pal, Icon::Folder, tint, &places::label_for(path), path, None, Some(i), actions);
            }
            // the favorite being dragged follows the pointer
            if let (Some(d), Some(at)) = (egui::DragAndDrop::payload::<DragFav>(ui.ctx()), ui.ctx().pointer_interact_pos()) {
                if let Some(path) = self.st.favorites.get(d.0) {
                    let layer = egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique("minos-fav-drag"));
                    let painter = ui.ctx().layer_painter(layer);
                    let text = places::label_for(path);
                    let galley = painter.layout_no_wrap(text, FontId::proportional(13.5), pal.text);
                    let r = Rect::from_min_size(at + vec2(12.0, -10.0), galley.size() + vec2(16.0, 8.0));
                    painter.rect_filled(r, CornerRadius::same(6), pal.tab_active);
                    painter.galley(r.min + vec2(8.0, 4.0), galley, pal.text);
                    ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
                }
            }
            if ui.small_button("Reset favorites").clicked() {
                actions.push(Action::ResetFavs);
            }

            section_heading(ui, pal, "Storage");
            if self.disks.is_empty() {
                for d in &self.drives {
                    let frac = listing::used_fraction(d.total, d.free);
                    self.nav_row(
                        ui,
                        pal,
                        Icon::Drive,
                        pal.drive,
                        &d.label,
                        &d.path,
                        Some((frac, theme::usage_color(pal, frac))),
                        None,
                        actions,
                    );
                }
            }
            for d in self.disks.iter().filter(|d| !d.removable) {
                self.storage_row(ui, pal, d, actions);
            }
            if self.disks.iter().any(|d| d.removable) {
                section_heading(ui, pal, "Removable");
                for d in self.disks.iter().filter(|d| d.removable) {
                    self.storage_row(ui, pal, d, actions);
                }
            }

            // Cloud storage only with something added under it (no heading, no "Manage" link before that: adding starts in Settings)
            let proton = "Proton Drive";
            let any_cloud = self.cloud.is_some()
                || !self.links.is_empty()
                || !self.cloud_drives.list.is_empty()
                || self.cloud_drives.not_in(proton).is_some();
            if any_cloud {
                section_heading(ui, pal, "Cloud storage");
            }
            if let Some(c) = &self.cloud {
                match c.state {
                    CloudState::Ready => self.nav_row(ui, pal, Icon::Cloud, pal.dim, &c.label, &c.path, None, None, actions),
                    CloudState::NotMounted => {
                        let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::click());
                        r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &c.label));
                        if r.hovered() {
                            ui.painter().rect_filled(rect, CornerRadius::same(8), pal.hover);
                        }
                        icons::paint(
                            ui.painter(),
                            Rect::from_min_size(rect.min + vec2(8.0, 5.0), vec2(18.0, 18.0)),
                            Icon::Cloud,
                            pal.dim.gamma_multiply(0.5),
                        );
                        let label = if self.proton_busy {
                            format!("{} (connecting…)", c.label)
                        } else {
                            format!("{} (click to connect)", c.label)
                        };
                        ui.painter().text(
                            pos2(rect.left() + 34.0, rect.center().y),
                            Align2::LEFT_CENTER,
                            label,
                            FontId::proportional(13.5),
                            pal.dim.gamma_multiply(0.7),
                        );
                        if r.clicked() && !self.proton_busy {
                            actions.push(Action::ProtonConnect);
                        }
                        r.on_hover_text(format!("Not connected. Click to sign in. Your files will appear in {}", c.path.display()));
                    }
                }
            }
            self.not_in_drive_row(ui, pal, proton, actions);
            self.cloud_drive_rows(ui, pal, actions);
            for l in &self.links {
                let badge = if self.verifying.contains(&l.name) {
                    None
                } else {
                    cloud::badge_for(&l.local, std::slice::from_ref(l), &self.reports)
                };
                let tip = if self.verifying.contains(&l.name) {
                    "Verifying…".to_string()
                } else {
                    badge.map(badge_tip).unwrap_or("Not verified yet").to_string()
                };
                let selected = {
                    let p = &self.panes[self.focus];
                    p.tabs[p.active].dir() == l.local
                };
                let r = side_row(ui, pal, Icon::Folder, pal.folder, &["folder-cloud", "folder"], &l.name, selected, None);
                if let Some(b) = badge {
                    paint_badge(ui.painter(), pos2(r.rect.right() - 16.0, r.rect.top() + 14.0), b, pal);
                }
                let r = r.on_hover_text(format!("{} <-> {}\n{}", l.local.display(), l.remote, tip));
                if r.clicked() {
                    actions.push(Action::Go(self.focus, l.local.clone()));
                }
                r.context_menu(|ui| {
                    if ui.button("Verify now").clicked() {
                        actions.push(Action::Verify(l.name.clone()));
                        ui.close();
                    }
                });
            }
            if any_cloud && ui.small_button("Manage cloud drives").on_hover_text("Settings > Cloud storage").clicked() {
                actions.push(Action::ManageCloud);
            }
            self.side_tags(ui, pal, actions);
            yggdrasil_ui::focus::show(ui);
        });
    }
}

/// The drive jobs of the window: restoring, deleting, emptying a trash, formatting, ejecting. None of them can be broken off well, so
/// they go on when the window is closed, and Minos ends after them.
#[derive(Clone, Default)]
struct Jobs(Arc<std::sync::Mutex<Vec<std::thread::JoinHandle<()>>>>);

impl Jobs {
    fn start(&self, job: impl FnOnce() + Send + 'static) {
        let mut all = self.0.lock().unwrap_or_else(|e| e.into_inner());
        all.retain(|j| !j.is_finished());
        all.push(std::thread::spawn(job));
    }

    /// Waits until all have ended.
    fn finish(&self) {
        let all = std::mem::take(&mut *self.0.lock().unwrap_or_else(|e| e.into_inner()));
        for job in all {
            let _ = job.join();
        }
    }
}

impl Drop for App {
    fn drop(&mut self) {
        session::leave();
    }
}

/// Whether Shift was held too.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Shift(bool);

/// Whether `key` was pressed with Ctrl. The key press says it: when the frame ends Ctrl can be up again already, and a quick Ctrl+Z
/// would be none (keys that a program or a remote session sends are as quick as that).
fn with_ctrl(i: &egui::InputState, key: egui::Key) -> Option<Shift> {
    i.events.iter().find_map(|e| match e {
        egui::Event::Key { key: k, pressed: true, modifiers, .. } if *k == key && modifiers.command => Some(Shift(modifiers.shift)),
        _ => None,
    })
}

impl eframe::App for App {
    /// Fully see-through behind everything, so the translucent panels show the desktop (the default is a dark grey that would tint it).
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0, 0.0, 0.0, 0.0]
    }

    fn raw_input_hook(&mut self, _ctx: &egui::Context, raw: &mut egui::RawInput) {
        if let Some(dnd) = &mut self.dnd {
            dnd.raw_input(raw);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        theme::apply_accessibility(ui.ctx());
        let ctx = ui.ctx().clone();
        static FIRST: std::sync::Once = std::sync::Once::new();
        FIRST.call_once(|| since_start("first frame"));
        let here = self.panes[self.focus].tabs[self.panes[self.focus].active].dir();
        if here != self.published && self.picker.is_none() {
            session::publish(&here);
            self.published = here;
        }
        // light or dark and the accent follow the system's setting (Settings, Appearance); hidden items, drive status and
        // see-through follow Settings, Apps. Read at the start and when the settings folder changes (the watch wakes Minos
        // then), never on a timer.
        if theme::settings_changed(&ctx, "minos") {
            let look = yggdrasil_conf::appearance::load();
            self.st.dark = look.dark;
            self.st.system_accent = theme::system_accent();
            let conf = yggdrasil_conf::PanelConf::load();
            self.st.drive_status = conf.drive_status;
            self.st.opacity = if conf.minos_transparent { conf.minos_opacity } else { 100 };
            let show = conf.show_hidden;
            if show != self.st.show_hidden {
                self.st.show_hidden = show;
                self.reload_all();
            }
            // Settings > Cloud storage writes its list into the same folder (Proton Drive added or removed there too)
            self.cloud_drives.reload_list();
            self.proton_added = cloud::proton_added();
            self.read_proton();
        }
        // one's own actions may have been changed in another window meanwhile
        if ctx.input(|i| i.events.contains(&egui::Event::WindowFocused(true))) {
            self.st.own_actions = self.st_path.as_deref().map(own_actions::load).unwrap_or_default();
            self.read_tags();
        }
        let want = (self.st.dark, self.st.accent(), self.st.opacity);
        if self.applied_theme != Some(want) {
            theme::apply_opacity(&ctx, want.0, want.1, want.2);
            self.applied_theme = Some(want);
        }
        let pal = palette_for(self.st.dark, self.st.accent()).translucent(self.st.opacity);
        let hidden = self.st.show_hidden;
        let split = self.st.split;
        for (i, p) in self.panes.iter_mut().enumerate() {
            if i == 0 || split {
                p.settle_order(&self.st);
                p.ensure_watch(&ctx);
                if p.poll_watch(hidden) {
                    self.drawer.again = true;
                    ctx.request_repaint_after(Duration::from_millis(100));
                }
            }
        }
        while let Ok(d) = self.drives_rx.try_recv() {
            self.drives = d;
            if self.drives_asked.take() == Some(true) {
                self.ask_drives();
            }
        }
        let seen: BTreeSet<String> =
            self.panes.iter_mut().flat_map(|p| &mut p.tabs).flat_map(|t| std::mem::take(&mut t.seen_tags)).collect();
        self.seen_tags(seen);
        self.drop_unused_tag();
        self.poll_asked();
        self.read_steps();
        let first = self.dev_ctx.lock().map(|mut g| g.replace(ctx.clone()).is_none()).unwrap_or(false);
        if first {
            self.ask_drives();
            self.bring_old_tags(&ctx);
            self.open_new_drives(&ctx);
            if let Some(disk) = self.open_disk.take() {
                self.open_part(&ctx, 0, disk);
            }
        }
        let (mut changed, mut done) = (false, false);
        while let Ok(ev) = self.dev_rx.try_recv() {
            match ev {
                DevEvent::Changed => changed = true,
                DevEvent::Done(msg, go) => {
                    self.dev_busy = None;
                    self.status = msg;
                    (changed, done) = (true, true);
                    if let Some((p, path)) = go {
                        let p = if self.st.split { p } else { 0 }; // the split view can be closed meanwhile
                        let sort = self.panes[p].sort;
                        self.panes[p].cur().navigate(path, sort, self.st.show_hidden);
                    }
                }
                DevEvent::Held(ask) => {
                    self.dev_busy = None;
                    self.status = format!("{} wasn't opened", ask.name);
                    self.disk_ask = Some(ask);
                }
                DevEvent::InUse(drive, msg, eject) => {
                    self.dev_busy = None;
                    self.status = msg;
                    (changed, done) = (true, true);
                    self.drive_used_by(&ctx, &drive, eject);
                }
                DevEvent::Locked(ask) => {
                    self.dev_busy = None;
                    self.status.clear();
                    self.unlock_ask = Some(ask);
                }
                DevEvent::Arrived(disk, msg) => {
                    if let Some(i) = self.arriving.iter().position(|d| *d == disk) {
                        self.arriving.swap_remove(i);
                    }
                    self.status = msg;
                    changed = true;
                }
            }
        }
        if changed {
            self.drive_trashes.changed = true;
            self.read_disks();
            self.reload_virtual();
            self.open_new_drives(&ctx);
        }
        if done {
            // what was restored or deleted: no change is reported from a slow drive
            for p in &mut self.panes {
                p.reload(self.st.show_hidden, |_| true);
            }
        }
        let shown = self.panes.iter().take(if split { 2 } else { 1 }).any(|p| drivetrash::is_home(&p.tabs[p.active].dir()));
        self.drive_trashes.tick(&ctx, shown);
        while let Ok(res) = self.proton_rx.try_recv() {
            self.proton_busy = false;
            match res {
                Ok(()) => {
                    self.status = "Connecting to Proton Drive. Your files will appear in a few seconds.".into();
                    self.proton_form = None;
                }
                Err(e) => match e.strip_prefix(cloud::SIGN_IN_AGAIN) {
                    Some(msg) => {
                        self.proton_form = Some(Default::default());
                        self.ask_drive(&ctx, "", cloud::proton_username, |app, name| {
                            if let Some(f) = app.proton_form.as_mut().filter(|f| f[0].is_empty()) {
                                f[0] = name;
                            }
                        });
                        self.status = msg.to_string();
                    }
                    None => self.status = e,
                },
            }
            self.proton_added = cloud::proton_added();
            self.read_proton();
        }
        if let Some(t) = self.download_status.lock().ok().and_then(|mut g| g.take()) {
            self.status = t;
        }
        let (open, say) = self.cloud_drives.poll(&ctx);
        self.follow_proton();
        if let Some(path) = open {
            let (f, sort) = (self.focus, self.panes[self.focus].sort);
            self.panes[f].cur().navigate(path, sort, self.st.show_hidden);
        }
        if let Some(s) = say {
            self.status = s;
        }
        while let Ok((name, res)) = self.verify_rx.try_recv() {
            self.verifying.retain(|n| *n != name);
            match res {
                Ok(r) => {
                    self.status = format!("{name}: {}", r.summary());
                    self.reports.insert(name, r);
                }
                Err(e) => self.status = format!("Couldn't verify {name}: {e}"),
            }
        }

        let mut actions: Vec<Action> = vec![];
        chrome::resize_edges(&ctx);

        // Tab and window shortcuts work everywhere, even in a text field.
        if self.finder.is_none() {
            let f = self.focus;
            let n = self.panes[f].tabs.len();
            let cur = self.panes[f].active;
            ctx.input_mut(|i| {
                use egui::{Key, Modifiers};
                if i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::Tab) {
                    actions.push(Action::SelectTab(f, (cur + n - 1) % n));
                } else if i.consume_key(Modifiers::COMMAND, Key::Tab) {
                    actions.push(Action::SelectTab(f, (cur + 1) % n));
                }
                if i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::T) {
                    actions.push(Action::ReopenTab);
                } else if i.consume_key(Modifiers::COMMAND, Key::T) {
                    actions.push(Action::NewTab(f));
                }
                if i.consume_key(Modifiers::ALT, Key::ArrowLeft) {
                    actions.push(Action::Back(f));
                }
                if i.consume_key(Modifiers::ALT, Key::ArrowRight) {
                    actions.push(Action::Forward(f));
                }
                for (k, key) in [Key::Num1, Key::Num2, Key::Num3, Key::Num4, Key::Num5, Key::Num6, Key::Num7, Key::Num8, Key::Num9]
                    .into_iter()
                    .enumerate()
                {
                    // Ctrl+1..8 pick that tab, Ctrl+9 the last, as in browsers
                    if i.consume_key(Modifiers::COMMAND, key) {
                        let to = if k == 8 { n - 1 } else { k };
                        if to < n {
                            actions.push(Action::SelectTab(f, to));
                        }
                    }
                }
                if i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::W) {
                    actions.push(Action::CloseWindow);
                } else if i.consume_key(Modifiers::COMMAND, Key::W) {
                    actions.push(Action::CloseTab(f, cur));
                }
            });
            let find = ctx.input_mut(|i| {
                use egui::{Key, Modifiers};
                // (a program that asks for a file gets one of a folder, and nothing else is done in its window)
                let all = i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::P) && self.picker.is_none();
                let folders = i.consume_key(Modifiers::COMMAND, Key::K);
                if all {
                    Some(palette::What::Actions)
                } else {
                    folders.then_some(palette::What::Folders)
                }
            });
            if let Some(what) = find.filter(|_| self.finder_may_open(&ctx)) {
                self.open_finder(&ctx, what);
            }
        }

        // Keyboard shortcuts, only when no text field has focus.
        // (nor while the names of several are asked for: Delete there would be for the files; nor while a menu is open)
        if self.look.is_some() {
            self.look_keys(&ctx, &mut actions);
        } else if stop::free(&ctx) && self.renames.is_none() && self.tag_ask.is_none() && !egui::Popup::is_any_open(&ctx) {
            if self.look_wanted(&ctx) {
                self.open_look(&ctx);
            }
            let sel = self.selected_in_focus();
            // Cut and Paste do nothing in the trash or a folder opened from it
            let in_bin = fileops::in_trash_tree(&self.panes[self.focus].tabs[self.panes[self.focus].active].dir());
            let f = self.focus;
            if stop::tab(&ctx, f, split) {
                actions.push(Action::FocusOtherPane);
            }
            let (before, mut moves) = (actions.len(), false);
            let mut paste_req: Option<Option<String>> = None;
            ctx.input_mut(|i| {
                use egui::{Key, Modifiers};
                for (key, nav) in [
                    (Key::ArrowUp, Nav::Up),
                    (Key::ArrowDown, Nav::Down),
                    (Key::ArrowLeft, Nav::Left),
                    (Key::ArrowRight, Nav::Right),
                    (Key::Home, Nav::Home),
                    (Key::End, Nav::End),
                    (Key::PageUp, Nav::PageUp),
                    (Key::PageDown, Nav::PageDown),
                ] {
                    if let Some(Shift(extend)) = stop::plain(i, key) {
                        actions.push(Action::KeyNav(f, nav, extend));
                    }
                }
                moves = actions.len() > before;
                if i.consume_key(Modifiers::ALT, Key::ArrowUp) {
                    actions.push(Action::Up(f));
                }
                // Alt+Enter first: the plain Enter below would take it too (egui matches Enter with Alt held as Enter)
                if i.consume_key(Modifiers::ALT, Key::Enter) {
                    actions.push(Action::Properties(f));
                }
                if i.consume_key(Modifiers::NONE, Key::Enter) {
                    actions.push(Action::KeyOpen(f));
                }
                // plain typing finds an entry by its first letters (not with Ctrl or Alt held)
                if !i.modifiers.command && !i.modifiers.alt {
                    let typed: String =
                        i.events.iter().filter_map(|e| if let egui::Event::Text(t) = e { Some(t.as_str()) } else { None }).collect();
                    let typed: String = typed.chars().filter(|c| !c.is_control()).collect();
                    if !typed.is_empty() {
                        actions.push(Action::TypeFind(f, typed));
                    }
                }
            });
            if moves {
                stop::moved(&ctx, f);
            }
            ctx.input(|i| {
                let cmd = |key| with_ctrl(i, key).is_some();
                // egui turns Ctrl+C / Ctrl+X / Ctrl+V into dedicated events and does NOT also
                // deliver them as key presses, so key_pressed(C) alone never fires.
                let copy_ev = i.events.iter().any(|e| matches!(e, egui::Event::Copy));
                let cut_ev = i.events.iter().any(|e| matches!(e, egui::Event::Cut));
                let paste_text = i.events.iter().find_map(|e| if let egui::Event::Paste(t) = e { Some(t.clone()) } else { None });
                if i.key_pressed(egui::Key::Backspace) {
                    actions.push(Action::Up(f));
                }
                if i.key_pressed(egui::Key::F3) {
                    actions.push(Action::TogglePreview);
                }
                if cmd(egui::Key::F) {
                    actions.push(Action::Search(f));
                }
                if cmd(egui::Key::L) {
                    actions.push(Action::EditAddress(f));
                }
                if i.key_pressed(egui::Key::F5) {
                    actions.push(Action::Reload);
                }
                if (cut_ev || cmd(egui::Key::X)) && !sel.is_empty() && !in_bin {
                    actions.push(Action::Cut(sel.clone()));
                }
                if (copy_ev || cmd(egui::Key::C)) && !sel.is_empty() {
                    actions.push(Action::Copy(sel.clone()));
                }
                // Ctrl+V comes only as a paste event, and only when the system clipboard holds text: Minos's copy and cut put the
                // files there as file:// addresses (below), so it does; with nothing there, the key itself (rarely seen) still pastes
                if in_bin {
                    // nothing is pasted into the trash
                } else if let Some(t) = paste_text {
                    paste_req = Some(Some(t));
                } else if let Some(p) =
                    i.events.iter().find_map(|e| if let egui::Event::PasteImage(p) = e { Some(p.clone()) } else { None })
                {
                    // it comes only when there is no text, so what Minos copied before is not in the clipboard any more
                    actions.push(Action::PastePicture(f, p));
                } else if cmd(egui::Key::V) {
                    paste_req = Some(None);
                }
                if with_ctrl(i, egui::Key::D).is_some() && !sel.is_empty() && !in_bin {
                    actions.push(Action::IntoDrawer(sel.clone()));
                }
                if i.key_pressed(egui::Key::F2) && !sel.is_empty() {
                    actions.push(Action::rename(sel.clone()));
                }
                if i.key_pressed(egui::Key::Delete) && !sel.is_empty() {
                    actions.push(Action::Trash(sel.clone()));
                }
                if with_ctrl(i, egui::Key::N) == Some(Shift(true)) {
                    actions.push(Action::NewFolder(f));
                }
                if let Some(Shift(shift)) = with_ctrl(i, egui::Key::Z) {
                    actions.push(Action::Step(if shift { Side::Redo } else { Side::Undo }));
                }
                // as other programs have it too
                if cmd(egui::Key::Y) {
                    actions.push(Action::Step(Side::Redo));
                }
            });
            if let Some(text) = paste_req {
                match text {
                    // another program's files (or text) since Minos's own copy
                    // compared without line endings: Minos writes \r\n (text/uri-list), egui hands \n back, and a cut pasted
                    // with Ctrl+V was taken for another program's files and copied instead of moved (2026-11-08)
                    Some(t) if self.clip_text.as_deref().map(same_text) != Some(same_text(&t)) => {
                        let paths = paths_from_clipboard(&t);
                        if paths.is_empty() {
                            self.status = "The clipboard has text, not files".into();
                        } else {
                            self.clipboard = Some((paths, false));
                            self.clip_text = Some(t);
                            actions.push(Action::Paste(f));
                        }
                    }
                    _ => actions.push(Action::Paste(f)),
                }
            }
            // Ctrl+A selects everything visible in the focused tab.
            if ctx.input(|i| with_ctrl(i, egui::Key::A).is_some()) {
                actions.push(Action::SelectAll(f));
            }
        }
        if ctx.input(|i| i.key_pressed(egui::Key::F11)) {
            actions.push(Action::FullScreen);
        }

        // Above the sidebar too, so it runs the full width like a title bar.
        egui::Panel::top("strip").frame(egui::Frame::new().fill(pal.strip).inner_margin(egui::Margin::symmetric(8, 4))).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.set_min_height(TAB);
                chrome::strip_start(ui, &pal);
                let menu = icon_button(ui, &pal, Icon::Menu, "Menu", true, false);
                egui::Popup::menu(&menu).show(|ui| {
                    if self.picker.is_none() && ui.button("Find an action (Ctrl+Shift+P)").clicked() {
                        actions.push(Action::Find(palette::What::Actions));
                    }
                    if ui.button("Go to folder (Ctrl+K)").clicked() {
                        actions.push(Action::Find(palette::What::Folders));
                    }
                    ui.separator();
                    undoing::menu(ui, &self.st, &mut actions);
                    if ui.button("Recent changes").clicked() {
                        actions.push(Action::RecentChanges);
                    }
                    ui.separator();
                    let view = self.st.view_in(&self.panes[self.focus].cur().dir());
                    if ui.selectable_label(view == ViewMode::Details, "Details view").clicked() {
                        actions.push(Action::SetView(self.focus, ViewMode::Details));
                    }
                    if ui.selectable_label(view == ViewMode::Gallery, "Gallery view").clicked() {
                        actions.push(Action::SetView(self.focus, ViewMode::Gallery));
                    }
                    if view == ViewMode::Gallery {
                        let mut s = self.st.gallery_size as u8;
                        let size = egui::Slider::new(&mut s, 0..=3).trailing_fill(true).text("Thumbnail size");
                        if theme::in_menu(ui, |ui| ui.add(size)).changed() {
                            self.st.gallery_size = s as usize;
                            self.dirty = true;
                        }
                    }
                    ui.separator();
                    let mut pv = self.st.preview;
                    if ui.checkbox(&mut pv, "Preview pane (F3)").changed() {
                        actions.push(Action::TogglePreview);
                    }
                    let mut sp = self.st.split;
                    if ui.checkbox(&mut sp, "Split pane").changed() {
                        actions.push(Action::ToggleSplit);
                    }
                    let mut side = !self.st.sidebar_hidden;
                    if ui.checkbox(&mut side, "Sidebar").changed() {
                        actions.push(Action::ToggleSidebar);
                    }
                    ui.separator();
                    if ui.button("Settings").clicked() {
                        actions.push(Action::OpenSettings);
                    }
                    // the system's tools: the Event Viewer, when it is installed
                    if std::path::Path::new(EVENT_VIEWER).is_file()
                        && ui.button("Event Viewer").on_hover_text("System logs: errors, sign-ins, and updates").clicked()
                    {
                        actions.push(Action::OpenEventViewer);
                    }
                });
                ui.add_space(6.0);
                // the tabs, as the Files app has them in its title bar (in split view each pane keeps its own above it)
                if !split {
                    // (the window's buttons, and some of the title bar to move the window by)
                    let beside = chrome::end_width(ui) + 40.0;
                    tab_strip(ui, (0, &self.panes[0]), beside, &pal, self.st.layout, &mut actions);
                    ui.add_space(6.0);
                }
                // The strip is the title bar: empty space moves the window, the buttons are at one end.
                chrome::strip_end(ui, &pal);
            });
        });

        // the navigation row across the window, under the tabs, in the title strip's colour: only the current tab is
        // coloured (split view: one in each pane, draw_pane)
        if !split {
            egui::Panel::top("nav").frame(egui::Frame::new().fill(pal.strip).inner_margin(egui::Margin::symmetric(8, 5))).show(ui, |ui| {
                topbar::nav_bar(ui, &mut self.panes[0], 0, &pal, &self.st, true, &mut actions);
            });
        }

        // the bottom bar (statusbar.rs, transfers.rs): across the whole window, under the sidebar too, as in Windows Explorer
        // (in the open and save dialog only while it has a message or a transfer, and without the counts: the dialog's
        // file-type filter hides files the counts would include)
        if let Some(what) = self.dev_busy.as_ref().filter(|_| self.status.is_empty() && !self.bar.has_message()) {
            self.status = format!("{what}…"); // a job can take longer than a message stays
        }
        self.bar.say(std::mem::take(&mut self.status));
        let picking = self.picker.is_some();
        if !picking || self.bar.has_message() || !self.transfers.is_empty() || !self.compressing.is_empty() {
            // in split view each pane's counts, the left one's first (YGG-173); else the focused pane's
            let split = self.st.split && self.panes.len() > 1;
            let (bar, bar_right, tr, packing) = (&mut self.bar, &mut self.bar_right, &mut self.transfers, &self.compressing);
            let drives = &self.cloud_drives;
            let hidden = self.st.show_hidden;
            let view = pane_view(&self.panes[if split { 0 } else { self.focus }], hidden, !picking);
            let right_view = split.then(|| pane_view(&self.panes[1], hidden, !picking));
            egui::Panel::bottom("statusbar")
                .exact_size(statusbar::HEIGHT)
                .frame(egui::Frame::new().fill(pal.sidebar).inner_margin(egui::Margin::symmetric(8, 0)))
                .show(ui, |ui| {
                    ui.horizontal_centered(|ui| {
                        bar.show(ui, &pal, &view, right_view.as_ref().map(|v| (bar_right, v)), |ui| {
                            tr.bar(ui, &pal);
                            compress_bar(ui, &pal, packing);
                            App::failed_uploads(drives, ui, &pal, &mut actions);
                        })
                    });
                });
            if let Some(dir) = self.transfers.panel(&ctx, &pal, statusbar::HEIGHT) {
                actions.push(Action::Go(self.focus, dir));
            }
            if self.st.transfers_open != self.transfers.expanded {
                self.st.transfers_open = self.transfers.expanded;
                self.dirty = true;
            }
        }

        // back in this window: another program can have changed something
        if ctx.input(|i| i.events.contains(&egui::Event::WindowFocused(true))) || std::mem::take(&mut self.drawer.again) {
            self.look_in_drawer(&ctx);
            self.foot.seen = false;
        }
        self.look_in_trash(&ctx);
        self.drawer_bar(ui, &pal, &mut actions);
        if !self.st.sidebar_hidden {
            // the width it was last dragged to, kept for next time once the drag ends
            let shown = egui::Panel::left("sidebar")
                .default_size(sidebar_width_for(self.st.sidebar_width, ctx.content_rect().width()))
                .min_size(SIDEBAR_MIN)
                .max_size(SIDEBAR_MAX)
                .frame(egui::Frame::new().fill(pal.sidebar).inner_margin(egui::Margin::symmetric(8, 6)))
                .show(ui, |ui| {
                    self.side_pane(ui, &pal, &mut actions);
                });
            // only a width the edge was dragged to: a narrow window's fallback leaves the remembered width alone
            let width = shown.response.rect.width().round();
            if let Some(width) = pane_dragged(&ctx, "minos-sidebar-drag", width) {
                if (width - self.st.sidebar_width).abs() >= 1.0 {
                    self.st.sidebar_width = width;
                    self.dirty = true;
                }
            }
        }

        if self.st.preview {
            let want: Vec<PathBuf> = {
                let p = &self.panes[self.focus];
                let t = &p.tabs[p.active];
                if t.selected.is_empty() {
                    vec![t.dir()]
                } else {
                    t.selected.iter().cloned().collect()
                }
            };
            // an archive that is being read is not read a second time for its preview
            let reading = self.panes[self.focus].cur().pending.as_ref().is_some_and(|p| archive::split(&p.dir).is_some());
            if self.pv.key.as_ref() != Some(&want) && !reading {
                self.pv.key = Some(want.clone());
                // A drive selected in "This PC" gets a usage summary instead of a folder listing.
                let drive = self.drive_preview(&want);
                self.pv.request(&ctx, want, drive, self.st.proton_mount.as_deref());
            }
            self.pv.poll(&ctx);
            // the width the pane was last dragged to (the narrowest at first), kept for next time once the drag ends
            let min = preview_min(ui);
            let shown = egui::Panel::right("preview")
                .default_size(preview_width_for(self.st.preview_width, ctx.content_rect().width(), min))
                .max_size(PREVIEW_MAX)
                .min_size(min)
                .frame(egui::Frame::new().fill(pal.sidebar).inner_margin(egui::Margin::symmetric(14, 12)))
                .show(ui, |ui| {
                    draw_preview(ui, &pal, &self.pv);
                });
            // at the narrowest it is kept as "the narrowest" (PREVIEW_MIN), so it follows a later change of font or text size
            let width = shown.response.rect.width().round();
            if let Some(width) = pane_dragged(&ctx, "minos-preview-drag", width) {
                let keep = if width <= min.round() + 1.0 { PREVIEW_MIN } else { width };
                if (keep - self.st.preview_width).abs() >= 1.0 {
                    self.st.preview_width = keep;
                    self.dirty = true;
                }
            }
        }

        ctx.data_mut(|d| {
            d.insert_temp(egui::Id::unique(RENAME_ID), self.rename.clone());
            d.remove::<Option<(PathBuf, String)>>(egui::Id::unique(RENAME_RESULT_ID));
            d.insert_temp(egui::Id::unique("minos-rename-seen"), false);
        });
        let clip_has = self.clipboard.is_some();
        // what is cut and not yet pasted: drawn faded (as on Windows), until it is pasted or another copy or cut replaces it
        let cut: Arc<std::collections::HashSet<PathBuf>> = Arc::new(match &self.clipboard {
            Some((v, true)) => v.iter().cloned().collect(),
            _ => Default::default(),
        });
        ctx.data_mut(|d| d.insert_temp(egui::Id::unique(CUT_ID), cut));
        let focus = self.focus;
        let asking = self.disk_ask.is_some()
            || self.used_by.is_some()
            || self.wait_list.is_some()
            || self.unlock_ask.is_some()
            || self.trash_ask.is_some()
            || self.finder.is_some()
            || self.format_form.is_some()
            || self.props.is_some()
            || self.settings_win.is_some()
            || self.proton_form.is_some()
            || self.renames.is_some()
            || self.tag_ask.is_some()
            || self.recent
            || self.refusals.current().is_some()
            || self.transfers.asks();
        if let Some(pk) = self.picker.as_mut() {
            let t = &self.panes[focus].tabs[self.panes[focus].active];
            let cur = t.dir();
            let stalls = places::may_stall(&cur);
            // as the list has them; the drive is asked for a linked one
            let is_dir = |e: &Entry| e.is_dir || (!stalls && e.path.is_symlink() && places::folder(&e.path));
            let sel: Vec<(PathBuf, bool)> =
                t.shown().iter().filter(|e| t.selected.contains(&e.path)).map(|e| (e.path.clone(), is_dir(e))).collect();
            pick_by(pk.filters.get(pk.filter).map_or(&[], |f| &f.1));
            let mut choose: Option<Vec<PathBuf>> = None;
            let mut cancel = ctx.input(|i| i.key_pressed(egui::Key::Escape)) && stop::free(&ctx) && !asking;
            egui::Panel::bottom("picker").frame(egui::Frame::new().fill(pal.strip).inner_margin(egui::Margin::symmetric(14, 12))).show(
                ui,
                |ui| {
                    // like the Windows dialog: the name on top with the file type beside it, the buttons below on the right
                    let label_w = 78.0;
                    let filter_w = if pk.filters.is_empty() { 0.0 } else { 190.0 };
                    ui.horizontal(|ui| {
                        ui.add_sized(
                            [label_w, 28.0],
                            egui::Label::new(RichText::new(if pk.dir { "Folder:" } else { "File name:" }).size(14.0)),
                        );
                        let field_w = (ui.available_width() - filter_w - if filter_w > 0.0 { 10.0 } else { 0.0 }).max(120.0);
                        if pk.save {
                            ui.add_sized([field_w, 28.0], egui::TextEdit::singleline(&mut pk.name).align(Align2::LEFT_CENTER));
                        } else {
                            let shown = if pk.dir {
                                if sel.len() == 1 && sel[0].1 {
                                    sel[0].0.display().to_string()
                                } else {
                                    cur.display().to_string()
                                }
                            } else {
                                sel.iter()
                                    .filter_map(|s| s.0.file_name())
                                    .map(|n| format!("\"{}\"", n.to_string_lossy()))
                                    .collect::<Vec<_>>()
                                    .join(" ")
                            };
                            let mut text = shown;
                            ui.add_sized(
                                [field_w, 28.0],
                                egui::TextEdit::singleline(&mut text).interactive(false).align(Align2::LEFT_CENTER),
                            );
                        }
                        if pk.filters.len() > 1 {
                            egui::ComboBox::from_id_salt("pickfilter")
                                .width(filter_w - 20.0)
                                .selected_text(pk.filters[pk.filter].0.clone())
                                .show_ui(ui, |ui| {
                                    for (k, f) in pk.filters.iter().enumerate() {
                                        ui.selectable_value(&mut pk.filter, k, f.0.clone());
                                    }
                                });
                        } else if let Some(f) = pk.filters.first() {
                            ui.add_sized([filter_w, 28.0], egui::Label::new(RichText::new(f.0.clone()).color(pal.dim)));
                        }
                    });
                    ui.add_space(10.0);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let ok = if pk.save {
                            !pk.name.trim().is_empty() && !pk.name.contains('/')
                        } else if pk.dir {
                            true
                        } else {
                            !sel.is_empty() && sel.iter().all(|s| !s.1) && (pk.multiple || sel.len() == 1)
                        };
                        let there = pk.save && t.entries.iter().any(|e| e.name == pk.name.trim());
                        let label = if there { "Replace".to_string() } else { pk.button() };
                        let size = vec2(110.0, 34.0);
                        // the main button first (it sits on the far right), filled with the accent so it is easy to see
                        let main = egui::Button::new(RichText::new(label).size(15.0).strong().color(pal.on_accent()))
                            .fill(pal.accent)
                            .min_size(size);
                        if ui.add_enabled(ok, main).clicked() {
                            choose = Some(if pk.save {
                                vec![cur.join(pk.name.trim())]
                            } else if pk.dir {
                                if sel.len() == 1 && sel[0].1 {
                                    vec![sel[0].0.clone()]
                                } else {
                                    vec![cur.clone()]
                                }
                            } else {
                                sel.iter().map(|s| s.0.clone()).collect()
                            });
                        }
                        if ui.add(egui::Button::new(RichText::new("Cancel").size(15.0)).min_size(size)).clicked() {
                            cancel = true;
                        }
                    });
                },
            );
            if let Some(c) = choose {
                finish_pick(&self.dev_jobs, &c);
            }
            if cancel {
                std::process::exit(1);
            }
        }
        let st = &self.st;
        let cloud_ctx = (self.links.as_slice(), &self.reports, &self.cloud_drives);
        let [left, right] = &mut self.panes;
        egui::CentralPanel::default().show(ui, |ui| {
            if split {
                ui.columns(2, |cols| {
                    ui_pane(&mut cols[0], left, 0, focus == 0, st, cloud_ctx, clip_has, &mut actions);
                    ui_pane(&mut cols[1], right, 1, focus == 1, st, cloud_ctx, clip_has, &mut actions);
                });
            } else {
                ui_pane(ui, left, 0, true, st, cloud_ctx, clip_has, &mut actions);
            }
        });

        // Dialogs.
        // The rename happens in place, in the row (inline_rename); take back what it did.
        let mut rename_done: Option<Option<(PathBuf, String)>> = None;
        if self.rename.is_some() {
            let (cur, seen, res) = ctx.data(|d| {
                (
                    d.get_temp::<Option<RenameDlg>>(egui::Id::unique(RENAME_ID)).flatten(),
                    d.get_temp::<bool>(egui::Id::unique("minos-rename-seen")).unwrap_or(false),
                    d.get_temp::<Option<(PathBuf, String)>>(egui::Id::unique(RENAME_RESULT_ID)),
                )
            });
            if let Some(res) = res {
                rename_done = Some(res);
            } else if !seen {
                // the item is not on screen any more (another folder, another view): drop it (a new one waits for its list)
                if self.panes[focus].cur().pending.is_none() {
                    if self.rename_unseen > 2 {
                        rename_done = Some(None);
                    }
                    self.rename_unseen += 1;
                    ctx.request_repaint();
                }
            } else {
                self.rename_unseen = 0;
                self.rename = cur;
            }
        }
        // a click on a name that was waiting out the double-click time now starts renaming
        if let Some((p, at)) = ctx.data(|d| d.get_temp::<(PathBuf, f64)>(egui::Id::unique("minos-rename-pending"))) {
            if ctx.input(|i| i.time) - at > 0.45 {
                ctx.data_mut(|d| d.remove::<(PathBuf, f64)>(egui::Id::unique("minos-rename-pending")));
                actions.push(Action::Rename(p));
            } else {
                ctx.request_repaint_after(Duration::from_millis(100));
            }
        }
        if let Some(done) = rename_done {
            self.rename = None;
            if let Some((path, name)) = done {
                let to = name.clone();
                self.ask_drive(
                    &ctx,
                    &format!("Renaming to {name}"),
                    move || names::rename_one(&path, &to),
                    move |app, renamed| {
                        match renamed {
                            Ok(r) => {
                                app.renamed(&r.done);
                                let mut parts = vec![format!("Renamed to {name}")];
                                parts.extend(undo::trouble(&r.problems()));
                                app.status = parts.join("; ");
                                app.journal.add(Deed::renamed(&r.done, 1));
                            }
                            Err(e) => app.status = format!("Couldn't rename: {e}"),
                        }
                        app.reload_all();
                    },
                );
            }
        }

        self.format_dialog(&ctx, &pal);
        self.trash_ask_dialog(&ctx, &pal);
        self.disk_ask_dialog(&ctx, &pal);
        self.unlock_dialog(&ctx, &pal);
        self.used_by_dialog(&ctx, &pal, &mut actions);
        self.wait_list_dialog(&ctx, &pal, &mut actions);
        self.renames_dialog(&ctx, &pal);
        self.tag_dialog(&ctx, &pal);
        self.show_look(&ctx, &pal, &mut actions);
        self.show_finder(ui, &pal, clip_has, &mut actions);
        self.note_visited();
        self.recent_changes(&ctx, &mut actions);
        if let Some(d) = &mut self.props {
            if !d.show(&ctx, &pal) {
                self.props = None;
            }
        }

        let mut proton = None;
        if let Some(w) = &mut self.settings_win {
            let mut manage = false;
            let mut own = self.st.own_actions.clone();
            let state = self.st_path.clone();
            let forget = move || state.as_deref().map_or(Ok(()), minos_core::visited::forget);
            if !w.show(&ctx, &pal, self.proton_added, &mut manage, &mut own, &forget) {
                self.settings_win = None;
            }
            if own != self.st.own_actions {
                self.st.own_actions = own;
                if let Some(Err(e)) = self.st_path.as_deref().map(|p| own_actions::save(p, &self.st.own_actions)) {
                    self.status = format!("Couldn't save your actions: {e}");
                }
            }
            if manage {
                if let Err(e) = cloudside::open_settings() {
                    self.status = e;
                }
            }
        }
        if let Some(f) = &mut self.proton_form {
            let busy = self.proton_busy;
            let window = smallwin::window(egui::Id::unique("minos-proton"), "Connect Proton Drive").stays(busy);
            let shown = window.show(&ctx, |ui| {
                ui.label("Proton email or user name");
                ui.add(egui::TextEdit::singleline(&mut f[0]).desired_width(f32::INFINITY));
                ui.add_space(4.0);
                ui.label("Password");
                yggdrasil_ui::widgets::password(ui, egui::TextEdit::singleline(&mut f[1]).desired_width(f32::INFINITY));
                ui.add_space(4.0);
                ui.label("Two-factor code, if you use one (valid for about 30 seconds)");
                ui.add(egui::TextEdit::singleline(&mut f[3]).desired_width(f32::INFINITY));
                ui.label(
                    RichText::new("Saved, scrambled, in rclone's config file, which only you can read. Never passed on a command line.")
                        .small()
                        .color(pal.dim),
                );
                let connect = smallwin::main(if busy { "Connecting…" } else { "Connect" }, true);
                let connect = connect.on(!busy && !f[0].is_empty() && !f[1].is_empty());
                proton = smallwin::answers(ui, &pal, [smallwin::quiet("Cancel", false).on(!busy), connect]);
            });
            proton = proton.or(shown.is_some_and(|s| s.escaped).then_some(false));
        }
        if proton == Some(true) {
            if let Some(f) = self.proton_form.clone() {
                self.proton_busy = true;
                let (tx, c) = (self.proton_tx.clone(), ctx.clone());
                std::thread::spawn(move || {
                    let _ = tx.send(cloud::connect_proton(&f[0], &f[1], &f[2], &f[3]));
                    c.request_repaint();
                });
            }
        }
        if proton == Some(false) {
            self.proton_form = None;
        }

        self.poll_transfer(&ctx);
        self.transfers.ask(&ctx, &pal);
        self.poll_refusals(&ctx, &pal);
        let up = self.poll_scrubs(&ctx, &pal);
        self.poll_strips(&ctx, &pal, up);
        self.poll_compress();
        self.drawer_target(&ctx, &pal);
        let spots = springs::take_spots(&ctx);
        self.pump_dnd(&ctx, _frame, &spots);
        self.spring(&ctx, &spots, &mut actions);
        if let Some(p) = egui::DragAndDrop::payload::<DragPaths>(&ctx) {
            if let Some(pos) = ctx.pointer_latest_pos() {
                egui::Area::new(egui::Id::unique("minos-drag-ghost"))
                    .order(egui::Order::Tooltip)
                    .fixed_pos(pos + vec2(14.0, 14.0))
                    .interactable(false)
                    .show(&ctx, |ui| {
                        egui::Frame::popup(ui.style()).show(ui, |ui| {
                            let verb = if p.0.iter().any(|p| archive::inside(p)) { "Copy" } else { "Move" };
                            ui.label(if p.0.len() == 1 {
                                format!("{verb} {}", p.0[0].file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default())
                            } else {
                                format!("{verb} {} items", p.0.len())
                            });
                        });
                    });
            }
        }

        thumbs::settle(&ctx);
        stop::ring(&ctx, &pal);
        chrome::outline(&ctx, &pal);
        self.apply(&ctx, actions);
        if !self.status.is_empty() {
            // a message set just now goes to the bottom bar on the next frame
            ctx.request_repaint();
        }
        self.sync_state();
        if self.dirty && self.last_saved.elapsed() > Duration::from_secs(1) {
            self.save();
        }
    }

    fn on_exit(&mut self) {
        // a rename or a move to the trash on a slow drive is let finish, for a while, and so is what is asked after it
        let end = Instant::now() + Duration::from_secs(3);
        while !self.asked.is_empty() {
            if let Ok(then) = self.asked.remove(0).recv_timeout(end.saturating_duration_since(Instant::now())) {
                then(self);
            }
        }
        self.sync_state();
        self.save();
        // an extraction or copy still running is stopped, so it leaves no tool unpacking on and no hidden folder behind
        self.transfers.stop_for_exit(Duration::from_secs(3));
    }
}

#[allow(clippy::too_many_arguments)]
fn ui_pane(
    ui: &mut egui::Ui,
    pane: &mut Pane,
    pi: usize,
    focused: bool,
    st: &State,
    cloud_ctx: (&[Link], &BTreeMap<String, Report>, &cloudside::CloudDrives),
    clip_has: bool,
    actions: &mut Vec<Action>,
) {
    ui.push_id(pi, |ui| draw_pane(ui, pane, pi, focused, st, cloud_ctx, clip_has, actions));
}

/// A folder given on the command line: a path, a file:// URL, or trash:/ (the trash folder).
/// The tab already showing `folder` (the same path, a trailing slash or a `.` aside), if one does.
fn tab_with(open: &[PathBuf], folder: &Path) -> Option<usize> {
    let same = |a: &Path| a.components().eq(folder.components());
    open.iter().position(|t| same(t))
}

#[cfg(test)]
mod out_of_archive_tests {
    use super::*;
    use std::sync::{Mutex, OnceLock};

    /// What would have been opened with its program.
    pub static OPENED: Mutex<Vec<PathBuf>> = Mutex::new(vec![]);

    /// A folder of its own with the archives `names`, and Minos's window showing it. 7-Zip takes ten seconds for each thing it is
    /// asked about a slow.7z, and a huge.7z is the text it lists it with. None when 7-Zip is not installed.
    fn window(tag: &str, names: &[&str]) -> Option<(PathBuf, App)> {
        static REAL: OnceLock<Option<PathBuf>> = OnceLock::new();
        let real = REAL.get_or_init(|| {
            let real = archive::find_7z()?;
            let own = scratch::Scratch::new("slow-7z");
            // nothing of the person who runs the tests is read or written
            std::env::set_var("XDG_CONFIG_HOME", own.join("config"));
            std::env::set_var("XDG_CACHE_HOME", own.join("cache"));
            let body = format!(
                "#!/bin/sh\ncase \"$*\" in */slow.7z*) echo $$ >> \"$(dirname \"$0\")/running\"; sleep 10;; */huge.7z) for a; do :; done; exec cat \"$a\";; esac\nexec '{}' \"$@\"\n",
                real.display()
            );
            transfers::tests::script(&own.join("7zz"), &body);
            std::env::set_var("MINOS_7Z", own.join("7zz"));
            scratch::until_the_end(own);
            Some(real)
        });
        let real = real.as_ref()?;
        let d = std::env::temp_dir().join(format!("minos-out-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("to")).unwrap();
        std::fs::create_dir_all(d.join("src/docs")).unwrap();
        std::fs::write(d.join("src/note.txt"), tag).unwrap();
        std::fs::write(d.join("src/docs/deep.txt"), "deep").unwrap();
        for name in names {
            let made =
                std::process::Command::new(real).arg("a").arg(d.join(name)).args(["note.txt", "docs"]).current_dir(d.join("src")).output();
            assert!(made.unwrap().status.success());
        }
        let mut app = App::new();
        app.st_path = None;
        app.journal = Journal::at(None);
        app.panes[0].tabs = vec![TabView::new(d.clone(), false, Sort::default(), false)];
        Some((d, app))
    }

    /// Something the window's thread does, which has to be done at once: one second is far less than 7-Zip takes, and enough for a
    /// computer that has other work.
    fn at_once<T>(what: impl FnOnce() -> T) -> T {
        let t = Instant::now();
        let r = what();
        assert!(t.elapsed() < Duration::from_secs(1), "the window's thread waited {} ms", t.elapsed().as_millis());
        r
    }

    fn quick(app: &mut App, a: Action) {
        let ctx = egui::Context::default();
        at_once(|| {
            app.apply(&ctx, vec![a]);
            app.poll_transfer(&ctx);
        });
    }

    /// Frames go by until nothing is listed or transferred any more.
    fn settle(app: &mut App) {
        let ctx = egui::Context::default();
        let end = Instant::now() + Duration::from_secs(20);
        loop {
            let listing = at_once(|| {
                app.poll_asked();
                app.poll_transfer(&ctx);
                app.poll_compress();
                app.panes[0].poll_watch(false)
            });
            if app.transfers.idle() && app.asked.is_empty() && app.compressing.is_empty() && !listing {
                return;
            }
            assert!(Instant::now() < end, "it did not end: {}", app.status);
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// The files opened so far that hold `text` (the tests run beside each other).
    fn opened(text: &str) -> Vec<PathBuf> {
        OPENED.lock().unwrap().iter().filter(|p| std::fs::read_to_string(p).is_ok_and(|t| t == text)).cloned().collect()
    }

    fn names(app: &mut App) -> Vec<String> {
        app.panes[0].cur().entries.iter().map(|e| e.name.clone()).collect()
    }

    /// YGG-378: going into an archive, Extract to, a file opened, pasted or dragged out of it, with a 7-Zip that takes ten seconds
    /// for each. (They took 10, 10 and 20 seconds, and nothing in the window moved.)
    #[test]
    fn a_slow_7zip_never_holds_the_window() {
        let Some((d, mut app)) = window("slow", &["slow.7z"]) else { return eprintln!("SKIPPED: 7-Zip not installed") };
        let slow = d.join("slow.7z");
        let note = slow.join("note.txt");
        quick(&mut app, Action::Go(0, slow.clone()));
        let t = app.panes[0].cur();
        assert!(t.pending.is_some() && t.entries.is_empty() && !t.waits() && t.error.is_none());
        let bar = |app: &App| (pane_view(&app.panes[0], false, true).loading, pane_view(&app.panes[0], false, true).counts);
        assert_eq!(bar(&app), (false, false), "the bottom bar says nothing yet either, not even that nothing is there");
        app.panes[0].cur().pending.as_mut().unwrap().since -= transfers::HUSH;
        // a refresh meanwhile does not begin it again
        quick(&mut app, Action::Reload);
        assert!(app.panes[0].cur().waits());
        assert_eq!(bar(&app), (true, true));
        // no change is reported from in there: not tried again with every frame
        app.panes[0].ensure_watch(&egui::Context::default());
        assert_eq!((app.panes[0].watch.is_none(), app.panes[0].unwatched.as_ref()), (true, Some(&slow)));
        // given up: back where it was, and that 7-Zip is gone
        quick(&mut app, Action::Back(0));
        assert_eq!(names(&mut app), ["src", "to", "slow.7z"]);
        let running = std::env::temp_dir().join(format!("minos-slow-7z-{}/running", std::process::id()));
        let end = Instant::now() + Duration::from_secs(5);
        while std::fs::read_to_string(&running).unwrap().lines().any(|p| Path::new("/proc").join(p).exists()) {
            assert!(Instant::now() < end, "its 7-Zip goes on");
            std::thread::sleep(Duration::from_millis(10));
        }
        for (what, a) in [
            ("Extracting slow.7z", Action::ExtractTo(vec![slow.clone()])),
            ("Opening note.txt from slow.7z", Action::OpenFile(note.clone())),
            ("Extracting note.txt from slow.7z", Action::Move(vec![note.clone()], d.join("to"))),
        ] {
            quick(&mut app, a);
            assert!(app.transfers.titles().contains(&what), "{what}: {:?}", app.transfers.titles());
        }
        app.clipboard = Some((vec![note], false));
        quick(&mut app, Action::Paste(0));
        assert_eq!(app.transfers.titles().len(), 4);
        assert!(app.transfers.stop_for_exit(Duration::from_secs(5)), "what runs is stopped when Minos ends");
        assert_eq!(app.transfers.titles(), ["Extracting note.txt from slow.7z"; 2], "both that ran, and those that wait never start");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// YGG-378: what the window's own thread has to do for an archive with very many files is soon done: taking its listing in, and
    /// drawing it (which took seconds). It comes in the order asked for last, and what is selected and still there stays so.
    #[test]
    fn an_archive_with_very_many_files_never_holds_the_window() {
        let Some((d, mut app)) = window("huge", &[]) else { return eprintln!("SKIPPED: 7-Zip not installed") };
        let listing: String = (0..50_000).map(|i| format!("Path = pictures/{:05}.jpg\nSize = {i}\n\n", i * 7919 % 50_000)).collect();
        std::fs::write(d.join("huge.7z"), listing).unwrap();
        let pictures = d.join("huge.7z/pictures");
        quick(&mut app, Action::Go(0, pictures.clone()));
        app.panes[0].usual.descending = true;
        app.panes[0].sort.descending = true;
        app.panes[0].cur().selected = [pictures.join("00007.jpg"), pictures.join("gone.jpg")].into();
        quick(&mut app, Action::Reload);
        settle(&mut app);
        let all = names(&mut app);
        assert_eq!((all.len(), all[0].as_str(), all[49_999].as_str()), (50_000, "49999.jpg", "00000.jpg"));
        assert_eq!(app.panes[0].cur().selected, [pictures.join("00007.jpg")].into());
        let ctx = egui::Context::default();
        let screen_rect = Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(1200.0, 800.0)));
        at_once(|| {
            let mut drawn = ctx.run_ui(egui::RawInput { screen_rect, ..Default::default() }, |ui| {
                ui_pane(ui, &mut app.panes[0], 0, true, &app.st, (&app.links, &app.reports, &app.cloud_drives), false, &mut vec![]);
            });
            drawn.textures_delta.clear();
        });
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_search_can_be_given_as_the_window_starts() {
        let words = |a: &[&str]| search_arg(&a.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(words(&["--search", "holiday plan"]), Ok(Some("holiday plan".into())));
        assert_eq!(words(&["--search", "--empty-trash"]), Ok(Some("--empty-trash".into())), "a text, not an option");
        assert_eq!(words(&["--search", "the \"big\" one's $HOME"]), Ok(Some("the \"big\" one's $HOME".into())));
        assert!(words(&["--search"]).is_err() && words(&["--search", " "]).is_err() && words(&["--search", "a", "b"]).is_err());
        assert_eq!(words(&[]), Ok(None));
        assert_eq!(words(&["/home/example", "--search"]), Ok(None));

        let d = std::env::temp_dir().join(format!("minos-search-{}", std::process::id()));
        let deep = d.join("Documents/2026");
        std::fs::create_dir_all(&deep).unwrap();
        std::fs::write(deep.join("--big \"one\".txt"), "").unwrap();
        std::fs::write(d.join("other.txt"), "").unwrap();
        let mut app = App::new();
        app.journal = Journal::at(None);
        app.show_search(&egui::Context::default(), d.clone(), "--BIG \"one".into());
        assert!(app.detached && app.panes[0].tabs.len() == 1);
        let t = app.panes[0].cur();
        assert_eq!((t.dir(), t.query.as_str(), t.search_open), (d.clone(), "--BIG \"one", true));
        let end = Instant::now() + Duration::from_secs(20);
        while !t.search.as_ref().unwrap().finished() && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(5));
        }
        t.poll_search();
        let found: Vec<&str> = t.results.as_ref().unwrap().iter().map(|e| e.name.as_str()).collect();
        assert_eq!(found, ["Documents/2026/--big \"one\".txt"]);
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// YGG-576: a tab in an archive on a stick went to This PC whenever any drive came or went.
    #[test]
    fn a_folder_in_an_archive_is_there_as_long_as_the_archive_is() {
        let d = std::env::temp_dir().join(format!("minos-gone-{}", std::process::id()));
        std::fs::create_dir_all(d.join("sub")).unwrap();
        std::fs::write(d.join("a.zip"), "").unwrap();
        for (path, there) in [("sub", true), ("a.zip", true), ("a.zip/docs/deep", true), ("b.zip/docs", false), ("no", false)] {
            assert_eq!(!gone(&d.join(path)), there, "{path}");
        }
        std::fs::remove_dir_all(&d).unwrap();
        assert!(gone(&d.join("a.zip/docs/deep")), "the drive was pulled out");
    }

    /// YGG-576: the 7-Zip that lists an archive for the preview went on after something else was chosen.
    #[test]
    fn choosing_something_else_ends_the_work_on_the_preview() {
        let ctx = egui::Context::default();
        let mut p = PreviewState::new(64, 4);
        p.request(&ctx, vec!["/nowhere/a.zip".into()], None, None);
        let first = p.stop.clone();
        assert!(!first.cancel.load(std::sync::atomic::Ordering::Relaxed));
        p.request(&ctx, vec!["/nowhere/b.zip".into()], None, None);
        assert!(first.cancel.load(std::sync::atomic::Ordering::Relaxed));
        assert!(!p.stop.cancel.load(std::sync::atomic::Ordering::Relaxed));
        // what comes of work that was ended is kept for nobody
        let stop = fileops::Progress::default();
        stop.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        let cache = Previews::default();
        PreviewState::make(&["/nowhere/c.zip".into()], None, &cache, (64, 4), &stop);
        assert!(cache.lock().unwrap().is_empty());
    }

    #[test]
    fn what_is_taken_out_of_an_archive_lands_where_it_belongs() {
        let Some((d, mut app)) = window("lands", &["quick.7z"]) else { return eprintln!("SKIPPED: 7-Zip not installed") };
        let quick_7z = d.join("quick.7z");
        // for a program that asks for a file an archive is one to choose: in the save dialog it gives its name (YGG-576)
        app.picker = Picker::from_args(&["--pick", "save"].map(String::from)).map(|p| p.0);
        app.panes[0].cur().selected = [quick_7z.clone()].into();
        quick(&mut app, Action::KeyOpen(0));
        settle(&mut app);
        assert_eq!((app.panes[0].cur().dir(), app.picker.take().unwrap().name.as_str()), (d.clone(), "quick.7z"));
        // the menu's Open and Enter on an archive go into it, and Enter on what is in it goes on or opens it
        quick(&mut app, Action::KeyOpen(0));
        settle(&mut app);
        assert_eq!(app.panes[0].cur().dir(), quick_7z);
        quick(&mut app, Action::Back(0));
        quick(&mut app, Action::OpenFile(quick_7z.clone()));
        settle(&mut app);
        assert_eq!((app.panes[0].cur().dir(), names(&mut app)), (quick_7z.clone(), vec!["docs".into(), "note.txt".into()]));
        app.panes[0].cur().selected = [quick_7z.join("note.txt")].into();
        quick(&mut app, Action::KeyOpen(0));
        settle(&mut app);
        assert_eq!(app.panes[0].cur().dir(), quick_7z);
        let copies = opened("lands");
        assert_eq!(copies.len(), 1, "opened once: {}", app.status);
        assert!(copies[0].starts_with(yggdrasil_conf::dirs::cache().join("minos-open")) && copies[0].ends_with("note.txt"));
        assert!(app.status.starts_with("note.txt is a read-only copy from quick.7z"), "{}", app.status);
        assert!(app.transfers.is_empty(), "an open file needs no line in the list");
        app.panes[0].cur().selected = [quick_7z.join("docs")].into();
        quick(&mut app, Action::KeyOpen(0));
        settle(&mut app);
        assert_eq!((app.panes[0].cur().dir(), names(&mut app)), (quick_7z.join("docs"), vec!["deep.txt".into()]));
        // pasted, dragged out, and extracted
        app.panes[0].cur().navigate(d.join("to"), Sort::default(), false);
        app.clipboard = Some((vec![quick_7z.join("docs/deep.txt")], false));
        quick(&mut app, Action::Paste(0));
        settle(&mut app);
        assert_eq!((names(&mut app), app.status.as_str()), (vec!["deep.txt".to_string()], "Copied deep.txt from quick.7z"));
        quick(&mut app, Action::Move(vec![quick_7z.join("docs"), quick_7z.join("note.txt")], d.join("to")));
        settle(&mut app);
        assert_eq!(
            (names(&mut app), app.status.as_str()),
            (vec!["docs".into(), "deep.txt".into(), "note.txt".into()], "Copied 2 items from quick.7z")
        );
        assert!(!app.transfers.is_empty(), "these are listed like any transfer");
        quick(&mut app, Action::ExtractTo(vec![quick_7z.join("note.txt"), quick_7z.join("docs")]));
        settle(&mut app);
        assert_eq!(app.status, format!("Extracted to {}", d.join("quick").display()));
        assert!(d.join("quick/note.txt").is_file() && d.join("quick/docs/deep.txt").is_file() && !d.join("quick (2)").exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// What is in a trash without a record cannot be restored, and its name is taken: only Delete puts something there. A link that
    /// leads into a trash is no way around that.
    #[test]
    fn nothing_gets_into_a_trash_without_a_record() {
        let Some((d, mut app)) = window("bin", &["quick.7z", "other.7z"]) else { return eprintln!("SKIPPED: 7-Zip not installed") };
        let files = yggdrasil_trash::drive_roots(&d)[1].join("files");
        std::fs::create_dir_all(&files).unwrap();
        std::fs::rename(d.join("quick.7z"), files.join("quick.7z")).unwrap();
        std::os::unix::fs::symlink(&files, d.join("link")).unwrap();
        let mut faults = vec![];
        for (way, dir) in [("in the trash", files.clone()), ("through a link", d.join("link"))] {
            app.panes[0].cur().navigate(dir.clone(), Sort::default(), false);
            let (packed, plain) = (dir.join("quick.7z"), d.join("src/note.txt"));
            let one = packed.join("note.txt");
            for (what, copied, a) in [
                ("Extract here", None, Action::ExtractHere(vec![packed.clone()])),
                ("Extract to a new folder", None, Action::ExtractTo(vec![packed.clone()])),
                ("one file extracted", None, Action::ExtractTo(vec![one.clone()])),
                ("Compress", None, Action::Compress(vec![packed.clone()], Format::Zip)),
                ("Remove hidden info", None, Action::Privacy(privacy::Entry::RemoveHidden, packed.clone())),
                ("Scrub sounds", None, Action::Privacy(privacy::Entry::ScrubSounds, packed.clone())),
                ("New folder", None, Action::NewFolder(0)),
                ("New file", None, Action::NewFile(0)),
                ("a file pasted", Some(&plain), Action::Paste(0)),
                ("a file pasted out of an archive", Some(&one), Action::Paste(0)),
                ("a file dragged out of an archive", None, Action::Move(vec![d.join("other.7z/note.txt")], dir.clone())),
            ] {
                app.clipboard = copied.map(|p| (vec![p.clone()], false));
                app.status = "-".into();
                quick(&mut app, a);
                settle(&mut app);
                let there: Vec<_> = std::fs::read_dir(&files).unwrap().map(|e| e.unwrap().file_name()).collect();
                if there != ["quick.7z"] {
                    faults.push(format!("{what} {way}: {there:?}"));
                    for name in there.iter().filter(|n| *n != "quick.7z") {
                        let p = files.join(name);
                        let _ = std::fs::remove_file(&p).or_else(|_| std::fs::remove_dir_all(&p));
                    }
                }
                let why = ["only holds deleted items", "You can't copy items to the", "Open a regular folder first"];
                if copied.is_none() && !why.iter().any(|w| app.status.contains(w)) {
                    faults.push(format!("{what} {way} says: {}", app.status));
                }
            }
            assert!(fileops::rename(&packed, "new.7z").is_err() && packed.exists(), "{way}: its record has the old name");
            for delete in [Action::Trash(vec![one.clone()]), Action::DeleteForGood(vec![one.clone()])] {
                quick(&mut app, delete);
                assert!(app.trash_ask.take().is_none(), "it is asked about what cannot be deleted");
                assert!(app.status.starts_with("Items in an archive can't be deleted"), "{}", app.status);
            }
            app.clipboard = Some((vec![plain.clone()], true));
            quick(&mut app, Action::Paste(0));
            settle(&mut app);
            assert!(app.clipboard.is_some() && plain.exists(), "what was cut is still to be pasted elsewhere");
        }
        assert!(faults.is_empty(), "{faults:#?}");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Both looked for a free name before either was there, wrote to the same file, and the one that failed deleted it.
    #[test]
    fn two_archives_made_at_once_are_two_files() {
        let Some((d, mut app)) = window("twice", &[]) else { return eprintln!("SKIPPED: 7-Zip not installed") };
        for i in 0..200 {
            std::fs::write(d.join(format!("src/docs/{i}.txt")), format!("{i}")).unwrap();
        }
        let ctx = egui::Context::default();
        let twice = || Action::Compress(vec![d.join("src")], Format::Zip);
        app.apply(&ctx, vec![twice(), twice()]);
        settle(&mut app);
        assert!(app.status.contains("Created src"), "{}", app.status);
        for name in ["src.zip", "src (2).zip"] {
            assert_eq!(archive::list_cached(&d.join(name)).unwrap().len(), 204, "{name}");
        }
        // one that fails takes away nothing that is there
        app.apply(&ctx, vec![Action::Compress(vec![d.join("gone")], Format::Zip)]);
        std::fs::write(d.join("gone.zip"), "somebody's").unwrap();
        settle(&mut app);
        assert!(app.status.starts_with("Couldn't create the archive: ") && !app.status.contains("minos-tmp"), "{}", app.status);
        assert_eq!(std::fs::read_to_string(d.join("gone.zip")).unwrap(), "somebody's");
        let mut there: Vec<_> = std::fs::read_dir(&d).unwrap().map(|e| e.unwrap().file_name()).collect();
        there.sort();
        assert_eq!(there, ["gone.zip", "src", "src (2).zip", "src.zip", "to"]);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Closing the window waits a little for what a slow drive was asked, and for what that asks in its turn: what is let go on a
    /// link into the trash is asked about first, and then deleted.
    #[test]
    fn closing_the_window_lets_a_slow_question_and_the_next_one_finish() {
        let Some((d, mut app)) = window("closing", &[]) else { return eprintln!("SKIPPED: 7-Zip not installed") };
        let slowly = || std::thread::sleep(later::MOMENT * 2);
        let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (ctx, said) = (egui::Context::default(), done.clone());
        let c = ctx.clone();
        app.ask_drive(&ctx, "", slowly, move |app, ()| {
            app.ask_drive(&c, "", slowly, move |_, ()| said.store(true, std::sync::atomic::Ordering::Relaxed));
        });
        eframe::App::on_exit(&mut app);
        assert!(done.load(std::sync::atomic::Ordering::Relaxed), "the second one was dropped");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// What was being restored or deleted was dropped halfway.
    #[test]
    fn what_a_closed_window_was_doing_is_finished() {
        let Some((d, mut app)) = window("closed", &[]) else { return eprintln!("SKIPPED: 7-Zip not installed") };
        let (jobs, file) = (app.dev_jobs.clone(), d.join("restored"));
        let to = file.clone();
        app.dev_job(&egui::Context::default(), "Restoring".into(), move || {
            std::thread::sleep(Duration::from_millis(400));
            std::fs::write(to, "all of it").unwrap();
            DevEvent::Done(String::new(), None)
        });
        eframe::App::on_exit(&mut app);
        drop(app);
        assert!(!file.exists(), "the window does not stay for it");
        jobs.finish();
        assert!(file.exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// An archive that is gone while Minos is in it, and is there again, opens like any other. A folder that takes its name is a
    /// folder.
    #[test]
    fn an_archive_that_was_gone_can_be_entered_again() {
        let Some((d, mut app)) = window("gone", &["x.zip"]) else { return eprintln!("SKIPPED: 7-Zip not installed") };
        let (zip, kept) = (d.join("x.zip"), d.join("kept"));
        let do_it = |app: &mut App, a: Action| {
            quick(app, a);
            settle(app);
        };
        for (what, a) in
            [("a double-click", Action::Go(0, zip.clone())), ("Open", Action::OpenFile(zip.clone())), ("Enter", Action::KeyOpen(0))]
        {
            do_it(&mut app, Action::OpenTab(0, zip.clone()));
            assert_eq!(names(&mut app), ["docs", "note.txt"]);
            std::fs::rename(&zip, &kept).unwrap();
            do_it(&mut app, Action::Reload);
            assert!(app.panes[0].cur().error.is_some(), "it is gone");
            do_it(&mut app, Action::Up(0));
            std::fs::rename(&kept, &zip).unwrap();
            do_it(&mut app, Action::Reload);
            app.panes[0].cur().selected = [zip.clone()].into();
            do_it(&mut app, a);
            assert_eq!((app.panes[0].cur().error.clone(), names(&mut app)), (None, vec!["docs".into(), "note.txt".into()]), "{what}");
        }
        std::fs::remove_file(&zip).unwrap();
        std::fs::create_dir(&zip).unwrap();
        std::fs::write(zip.join("note.txt"), "real").unwrap();
        // the folder it is in is listed again
        do_it(&mut app, Action::Up(0));
        app.panes[0].cur().navigate(d.join("to"), Sort::default(), false);
        app.clipboard = Some((vec![zip.join("note.txt")], false));
        do_it(&mut app, Action::Paste(0));
        assert_eq!(std::fs::read_to_string(d.join("to/note.txt")).ok().as_deref(), Some("real"), "{}", app.status);
        do_it(&mut app, Action::Move(vec![d.join("src/docs/deep.txt")], zip.clone()));
        assert!(zip.join("deep.txt").is_file(), "{}", app.status);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// YGG-527: a file to open that Heimdall refuses has the pop-up Extract has, and Allow opens it. A file that was not fully
    /// scanned opens, with the amber note.
    #[test]
    fn a_file_to_open_is_refused_allowed_and_noted_as_an_archive_is() {
        let Some((d, mut app)) = window("guarded", &["big.zip"]) else { return eprintln!("SKIPPED: 7-Zip not installed") };
        let _one = transfers::tests::GUARD.lock();
        let body = "#!/bin/sh\nfor last; do :; done\ncase \"$*\" in *--allow-large*) mkdir \"$last\" && echo allowed > \"$last/note.txt\"; echo \"{\\\"files\\\":[{\\\"path\\\":\\\"$last/note.txt\\\",\\\"clamav\\\":\\\"not-fully-scanned\\\"}],\\\"refused\\\":null}\";; *) echo '{\"refused\":\"a file inside is bigger than 256 MiB\",\"kind\":\"bomb\",\"limit\":\"file-size\",\"value\":268435457,\"max\":268435456,\"allowable\":true}'; exit 1;; esac\n";
        transfers::tests::stand_in(&d.join("guard"), body);
        quick(&mut app, Action::OpenFile(d.join("big.zip/note.txt")));
        settle(&mut app);
        assert_eq!(app.status, "Not extracted: big.zip");
        assert_eq!(app.refusals.current(), Some(("big.zip".into(), "One file in this archive is over the 256 MB limit".into(), true)));
        assert!(!app.transfers.is_empty(), "a failure stays listed");
        app.transfers = Default::default();
        let Some(refused::Answer::Allow(again)) = app.refusals.answer(true) else { panic!("Allow") };
        app.start_extract(&egui::Context::default(), vec![again]);
        settle(&mut app);
        assert_eq!(opened("allowed\n").len(), 1, "{}", app.status);
        assert!(!app.transfers.is_empty(), "the note is there to be seen");
        std::env::remove_var("MINOS_FILEGUARD");
        let _ = std::fs::remove_dir_all(&d);
    }
}

#[cfg(test)]
mod tab_with_tests {
    use super::*;

    #[test]
    fn a_folder_already_open_is_found_in_its_tab() {
        let open = [PathBuf::from("/home/example"), PathBuf::from("/home/example/Documents")];
        assert_eq!(tab_with(&open, Path::new("/home/example/Documents")), Some(1));
        assert_eq!(tab_with(&open, Path::new("/home/example/Documents/")), Some(1), "a trailing slash");
        assert_eq!(tab_with(&open, Path::new("/home/example/./Documents")), Some(1));
        assert_eq!(tab_with(&open, Path::new("/home/example/Music")), None);
    }
}

/// What a pane's tab shows, for the status bar.
fn pane_view(pane: &Pane, hidden: bool, counts: bool) -> statusbar::View<'_> {
    let t = &pane.tabs[pane.active];
    // of a listing that is soon in nothing is said yet, not even how many there are
    let begun = t.pending.is_some() && t.entries.is_empty() && !t.waits();
    statusbar::View {
        dir: t.tab.history.current(),
        entries: &t.entries,
        results: t.results.as_deref(),
        // the search box's filter and the command bar's (YGG-169), both as the list applies them (YGG-183)
        query: &t.query,
        filter: &t.filter,
        hidden,
        selected: &t.selected,
        loading: t.waits(),
        counts: counts && !begun,
    }
}

fn start_path(arg: &str) -> PathBuf {
    if arg.starts_with("trash:") {
        let Some(root) = fileops::trash_root() else { return PathBuf::new() };
        // nothing was trashed yet at home: on another drive there can be something, which it tells of
        let _ = trash::make_home(&root);
        return root.join("files");
    }
    PathBuf::from(arg.strip_prefix("file://").unwrap_or(arg))
}

/// File-chooser mode: `minos --pick open|save|dir ...` lets a program ask for files (the portal backend runs it).
/// The chosen paths are printed one per line and it exits 0; closing it or Cancel exits 1.
struct Picker {
    save: bool,
    dir: bool,
    multiple: bool,
    name: String,
    accept: String,
    /// (label, globs such as `*.png`)
    filters: Vec<(String, Vec<String>)>,
    filter: usize,
}

impl Picker {
    /// Read the command line (everything after `--pick`); None when Minos is not asked to pick.
    fn from_args(args: &[String]) -> Option<(Picker, Option<PathBuf>, String)> {
        let i = args.iter().position(|a| a == "--pick")?;
        let mode = args.get(i + 1).map(String::as_str).unwrap_or("open");
        let mut p = Picker {
            save: mode == "save",
            dir: mode == "dir",
            multiple: false,
            name: String::new(),
            accept: String::new(),
            filters: vec![],
            filter: 0,
        };
        let (mut folder, mut title) = (None, String::new());
        let mut k = i + 2;
        while k < args.len() {
            let val = args.get(k + 1).cloned().unwrap_or_default();
            match args[k].as_str() {
                "--multiple" => p.multiple = true,
                "--title" => {
                    title = val;
                    k += 1
                }
                "--name" => {
                    p.name = val;
                    k += 1
                }
                "--accept" => {
                    p.accept = val;
                    k += 1
                }
                "--folder" => {
                    folder = Some(PathBuf::from(val));
                    k += 1
                }
                "--filter-index" => {
                    p.filter = val.parse().unwrap_or(0);
                    k += 1
                }
                "--filter" => {
                    let (label, globs) = val.split_once('|').unwrap_or((val.as_str(), ""));
                    p.filters.push((label.to_string(), globs.split(';').filter(|g| !g.is_empty()).map(str::to_string).collect()));
                    k += 1
                }
                _ => {}
            }
            k += 1;
        }
        p.filter = p.filter.min(p.filters.len().saturating_sub(1));
        Some((p, folder, title))
    }

    fn button(&self) -> String {
        if !self.accept.is_empty() {
            self.accept.replace('_', "")
        } else if self.save {
            "Save".into()
        } else if self.dir {
            "Select".into()
        } else {
            "Open".into()
        }
    }
}

/// The patterns of the chosen file type while picking, applied to the file list: as they were sent, and taken apart.
static PICK_GLOBS: std::sync::Mutex<(Vec<String>, Vec<Glob>)> = std::sync::Mutex::new((Vec::new(), Vec::new()));

/// Sets the patterns the file list goes by. Called for every picture drawn: the same ones are not taken apart again.
fn pick_by(patterns: &[String]) {
    if let Ok(mut g) = PICK_GLOBS.lock() {
        if g.0 != patterns {
            *g = (patterns.to_vec(), patterns.iter().map(|p| Glob::new(p)).collect());
        }
    }
}

/// Whether the picking filter hides this entry (folders always show).
fn pick_hides(e: &Entry) -> bool {
    !e.is_dir && PICK_GLOBS.lock().is_ok_and(|g| !g.1.is_empty() && !g.1.iter().any(|p| p.matches(&e.name)))
}

/// Print the chosen paths and leave, so the portal that started Minos can read them.
fn finish_pick(jobs: &Jobs, paths: &[PathBuf]) -> ! {
    use std::io::Write;
    let mut out = std::io::stdout().lock();
    for p in paths {
        let _ = writeln!(out, "{}", p.display());
    }
    let _ = out.flush();
    jobs.finish();
    std::process::exit(0)
}

static STARTED: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();

/// With MINOS_TIMING set, print how long after launch `what` happened.
fn since_start(what: &str) {
    if std::env::var_os("MINOS_TIMING").is_some() {
        eprintln!("minos: {} ms since launch: {what}", STARTED.get().map(|t| t.elapsed().as_millis()).unwrap_or(0));
    }
}

/// `--window FOLDER`: the folder of a tab dragged out of another Minos window.
fn window_arg(argv: &[String]) -> Option<PathBuf> {
    let i = argv.iter().position(|a| a == "--window")?;
    argv.get(i + 1).map(PathBuf::from).filter(|p| places::folder(p))
}

/// `--search TEXT`: what to look for in the home folder. Only as the first word, and what follows it is the text as it is, so one
/// that begins with a dash or reads like another option is searched for too.
fn search_arg(argv: &[String]) -> Result<Option<String>, &'static str> {
    match argv {
        [first, text] if first == "--search" && !text.trim().is_empty() => Ok(Some(text.clone())),
        [first, ..] if first == "--search" => Err("usage: minos --search TEXT"),
        _ => Ok(None),
    }
}

/// `--open-disk /dev/sdb1`, from the panel's notification about a new drive: that disk's name in /dev.
fn disk_arg(argv: &[String]) -> Result<Option<String>, &'static str> {
    let Some(i) = argv.iter().position(|a| a == "--open-disk") else { return Ok(None) };
    let plain = |n: &&str| !n.is_empty() && n.bytes().all(|b| b.is_ascii_alphanumeric() || b"/_.-".contains(&b));
    let name = argv.get(i + 1).and_then(|d| d.strip_prefix("/dev/")).filter(plain);
    name.map(|n| Some(n.into())).ok_or("usage: minos --open-disk /dev/NAME")
}

fn main() -> eframe::Result {
    STARTED.get_or_init(Instant::now);
    let mut argv: Vec<String> = std::env::args().skip(1).collect();
    let refuse = |usage| {
        eprintln!("{usage}");
        std::process::exit(2)
    };
    let mut search = search_arg(&argv).unwrap_or_else(refuse);
    if search.is_some() {
        // the text is no option, whatever it reads like
        argv.clear();
    }
    // the dock's Empty Trash: only the small ask, no Minos window
    if argv.iter().any(|a| a == "--empty-trash") {
        return trashask::run(yggdrasil_conf::PanelConf::load().layout);
    }
    let disk = disk_arg(&argv).unwrap_or_else(refuse);
    let pick = Picker::from_args(&argv);
    let title = pick.as_ref().map(|p| p.2.clone()).filter(|t| !t.is_empty()).unwrap_or_else(|| "Minos".into());
    let picking = pick.is_some();
    let mut pick = Some(pick);
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1200.0, 760.0])
            .with_min_inner_size([640.0, 400.0])
            .with_title(title)
            // Minos draws its own title bar (chrome.rs): no grey system title bar or frame.
            .with_decorations(false)
            // see-through when Settings asks for it (it can only be chosen when the window is made)
            .with_transparent(true)
            // Wayland/X11 application id: matches minos.desktop so docks and the
            // bar can find the icon. Must be a plain name; "Minos" was not.
            .with_app_id("minos"),
        ..Default::default()
    };
    tagged::keep_in(yggdrasil_tags::Tags::open());
    let jobs = Jobs::default();
    let of_window = jobs.clone();
    let result = yggdrasil_ui::drawing::run(
        "Minos",
        options,
        Box::new(|cc| {
            yggdrasil_ui::fonts::install(&cc.egui_ctx);
            since_start("window and renderer ready");
            let mut st = State::config_path().as_deref().map(State::load_from).unwrap_or_default();
            st.dark = theme::system_dark();
            st.follow_accent = true;
            theme::apply(&cc.egui_ctx, st.dark, if st.follow_accent { theme::system_accent() } else { None });
            let mut app = App::new();
            app.dev_jobs = of_window;
            // made-up transfers for the screenshots (scripts/screenshots.sh); a debug build only
            #[cfg(debug_assertions)]
            if let Some(a) = argv.iter().find(|a| a.starts_with("--demo-transfers")) {
                app.transfers.demo(a.strip_prefix("--demo-transfers=").unwrap_or(""));
            }
            #[cfg(debug_assertions)]
            if let Some(a) = argv.iter().find(|a| a.starts_with("--demo-uploads")) {
                app.demo_uploads(a.strip_prefix("--demo-uploads=").unwrap_or(""));
            }
            // `minos FOLDER` (the dock's Trash, "open with"): that folder in a new tab.
            if let Some((pk, folder, _)) = pick.take().flatten() {
                // choosing a file: no saved tabs, no saved state, starts in the folder asked for
                let start = folder.filter(|f| places::folder(f)).or_else(dirs::home_dir).unwrap_or_else(|| PathBuf::from("/"));
                let (sort, hidden) = (app.panes[0].sort, app.st.show_hidden);
                app.panes[0].tabs = vec![TabView::new(start, false, sort, hidden)];
                app.panes[0].active = 0;
                app.st.split = false;
                app.st.preview = false;
                app.st_path = None;
                pick_by(&[]);
                app.picker = Some(pk);
            } else if let Some(text) = search.take() {
                app.show_search(&cc.egui_ctx, dirs::home_dir().unwrap_or_else(|| PathBuf::from("/")), text);
            } else if let Some(p) = window_arg(&argv) {
                // a tab torn off another window: only that folder, and this window does not keep its tabs for next time
                let (sort, hidden) = (app.panes[0].sort, app.st.show_hidden);
                app.panes[0].tabs = vec![TabView::new(p, false, sort, hidden)];
                app.panes[0].active = 0;
                app.st.split = false;
                app.detached = true;
            } else if let Some(p) =
                std::env::args().nth(1).filter(|a| !a.starts_with("--")).map(|a| start_path(&a)).filter(|p| places::folder(p))
            {
                app.show_folder(p);
            } else if let Some(disk) = disk {
                app.show_disk(disk);
            }
            since_start("app built");
            Ok(Box::new(app))
        }),
    );
    jobs.finish();
    if picking {
        // the window was closed without choosing
        std::process::exit(1);
    }
    result
}

/// Which Minos windows are open and the folder each is in, so a new window can start where another is.
mod session {
    use std::path::PathBuf;

    fn dir() -> Option<PathBuf> {
        std::env::var_os("XDG_RUNTIME_DIR").map(|d| PathBuf::from(d).join("minos"))
    }

    fn alive(pid: u32) -> bool {
        std::fs::read_to_string(format!("/proc/{pid}/comm")).map(|c| c.trim() == "minos").unwrap_or(false)
    }

    /// Folders of the other open windows, most recently active first.
    pub fn others() -> Vec<PathBuf> {
        let Some(d) = dir() else { return vec![] };
        let me = std::process::id();
        let mut v: Vec<(std::time::SystemTime, PathBuf)> = std::fs::read_dir(d)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| {
                let pid: u32 = e.file_name().to_str()?.parse().ok()?;
                if pid == me || !alive(pid) {
                    let _ = if pid != me { std::fs::remove_file(e.path()) } else { Ok(()) };
                    return None;
                }
                Some((e.metadata().ok()?.modified().ok()?, PathBuf::from(std::fs::read_to_string(e.path()).ok()?.trim_end_matches('\n'))))
            })
            .collect();
        v.sort_by_key(|a| std::cmp::Reverse(a.0));
        v.into_iter().map(|x| x.1).collect()
    }

    pub fn publish(folder: &std::path::Path) {
        if let Some(d) = dir() {
            let _ = std::fs::create_dir_all(&d);
            let _ = std::fs::write(d.join(std::process::id().to_string()), folder.to_string_lossy().as_bytes());
        }
    }

    pub fn leave() {
        if let Some(d) = dir() {
            let _ = std::fs::remove_file(d.join(std::process::id().to_string()));
        }
    }
}

/// The accent for drop targets: the operating system's default (its branding), else Yggdrasil's.
/// Where an item is this frame, for a box being drawn (YGG-77). A table row's response reaches below the row (egui_extras),
/// so rows are given as their top and the table's row height.
fn record_item(ctx: &egui::Context, pi: usize, rect: Rect, path: &Path) {
    ctx.data_mut(|d| {
        d.get_temp_mut_or_default::<Vec<(Rect, PathBuf)>>(egui::Id::unique(("minos-item-rects", pi))).push((rect, path.to_path_buf()))
    });
}

// ---- box selection (YGG-77) ----

/// A box being drawn in a pane: where the press began, and the selection it adds to (Ctrl held at the start), or none.
#[derive(Clone, Debug)]
struct BoxDrag {
    start: egui::Pos2,
    base: BTreeSet<PathBuf>,
}

/// What a box covers: every item whose rectangle it touches, added to `base`.
fn box_covers(items: &[(Rect, PathBuf)], area: Rect, base: &BTreeSet<PathBuf>) -> BTreeSet<PathBuf> {
    let mut out = base.clone();
    out.extend(items.iter().filter(|(r, _)| r.intersects(area)).map(|(_, p)| p.clone()));
    out
}

/// A second tap this soon after a tap, this near it, starts a box when the finger then drags (a double tap and drag);
/// a tap is a touch shorter and stiller than these.
const DOUBLE_TAP_S: f64 = 0.4;
const DOUBLE_TAP_NEAR: f32 = 40.0;
const TAP_MAX_S: f64 = 0.35;
const TAP_STILL: f32 = 12.0;

/// The finger's taps, for the double tap and drag. `armed`: the finger now down is a second tap's, so a drag from empty
/// space draws a box instead of scrolling.
#[derive(Clone, Debug, Default)]
struct Taps {
    last_tap: Option<(f64, egui::Pos2)>,
    press: Option<(f64, egui::Pos2)>,
    armed: bool,
}

impl Taps {
    fn start(&mut self, now: f64, at: egui::Pos2) {
        self.armed = self.last_tap.is_some_and(|(t, p)| now - t <= DOUBLE_TAP_S && p.distance(at) <= DOUBLE_TAP_NEAR);
        self.press = Some((now, at));
    }
    fn end(&mut self, now: f64, at: egui::Pos2) {
        let tap = self.press.is_some_and(|(t, p)| now - t <= TAP_MAX_S && p.distance(at) <= TAP_STILL);
        // the second tap of a double tap is not the first of another
        self.last_tap = if tap && !self.armed { Some((now, at)) } else { None };
        self.press = None;
        self.armed = false;
    }
}

/// Reads this frame's touches into the tap state; whether dragging the list should scroll it: only with a finger that is
/// not drawing a box (a mouse drag on empty space draws one, even on a computer with a touchscreen).
fn drag_scrolls(ctx: &egui::Context) -> egui::containers::scroll_area::DragScroll {
    use egui::containers::scroll_area::DragScroll;
    let id = egui::Id::unique("minos-taps");
    let mut taps: Taps = ctx.data(|d| d.get_temp(id)).unwrap_or_default();
    let touching = ctx.input(|i| {
        for e in &i.events {
            if let egui::Event::Touch { phase, pos, .. } = e {
                match phase {
                    egui::TouchPhase::Start => taps.start(i.time, *pos),
                    egui::TouchPhase::End | egui::TouchPhase::Cancel => taps.end(i.time, *pos),
                    egui::TouchPhase::Move => {}
                }
            }
        }
        i.any_touches()
    });
    let armed = taps.armed;
    ctx.data_mut(|d| d.insert_temp(id, taps));
    if touching && !armed {
        DragScroll::Always
    } else {
        DragScroll::Never
    }
}

/// The accent of what is drawn over the window while something is dragged.
fn accent_colour() -> Color32 {
    theme::palette_for(theme::system_dark(), theme::system_accent()).accent
}

#[cfg(test)]
mod listing_tests {
    #[test]
    fn reading_a_folder_is_no_change_to_it() {
        use notify::event::{AccessKind, AccessMode, CreateKind, ModifyKind, RemoveKind, RenameMode};
        use notify::EventKind;
        assert!(!super::folder_changed(&EventKind::Access(AccessKind::Open(AccessMode::Any))));
        assert!(!super::folder_changed(&EventKind::Access(AccessKind::Close(AccessMode::Read))));
        assert!(super::folder_changed(&EventKind::Create(CreateKind::File)));
        assert!(super::folder_changed(&EventKind::Modify(ModifyKind::Name(RenameMode::Both))));
        assert!(super::folder_changed(&EventKind::Remove(RemoveKind::Any)));
    }

    use super::*;

    #[test]
    fn a_listing_that_comes_late_fills_the_tab_and_a_quick_one_shows_at_once() {
        let d = std::env::temp_dir().join(format!("minos-late-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("a.txt"), "x").unwrap();
        let sort = Sort::default();
        let mut t = TabView::new(d.clone(), false, sort, false);
        assert!(t.pending.is_none(), "a folder on a local disk is listed at once");
        assert_eq!(t.entries.len(), 1);
        // a drive that has not answered yet: the tab waits, and takes the listing when it comes
        let pending = |dir: PathBuf| {
            let (tx, rx) = channel();
            (tx, Some(Pending { dir, sort, rx, since: Instant::now(), stop: Default::default() }))
        };
        let tx;
        t.entries.clear();
        (tx, t.pending) = pending(d.clone());
        assert!(t.poll_listing(sort), "still on its way");
        // it is said once that took a while, and only then
        assert!(!t.waits());
        t.pending.as_mut().unwrap().since -= transfers::HUSH;
        assert!(t.waits());
        tx.send(listing::read_dir(&d).map_err(|e| e.to_string())).unwrap();
        assert!(!t.poll_listing(sort));
        assert!(t.pending.is_none());
        assert_eq!(t.entries.len(), 1);
        // the tags of a slow drive come after the list, and another folder does not wait for them
        let late = |tags: Option<&str>| {
            let (tx, rx) = channel();
            let of = tags.map(|t| [(d.join("a.txt"), vec![t.to_string()])].into());
            of.into_iter().for_each(|of| tx.send(of).unwrap());
            (tx, Some(LateTags { rx, since: Instant::now() }))
        };
        let (_waits, tags) = late(None);
        t.late_tags = tags;
        let tx;
        (tx, t.pending) = pending(d.clone());
        tx.send(listing::read_dir(&d).map_err(|e| e.to_string())).unwrap();
        assert!(t.poll_listing(sort) && t.pending.is_none(), "the list is there, the tags are not");
        (_, t.late_tags) = late(Some("Red"));
        assert!(!t.poll_listing(sort));
        assert_eq!((&t.entries[0].tags, &t.seen_tags), (&vec!["Red".to_string()], &["Red".to_string()].into()));
        // a listing for a folder the tab has left is dropped
        let tx;
        (tx, t.pending) = pending(d.join("elsewhere"));
        tx.send(Ok(vec![])).unwrap();
        assert!(!t.poll_listing(sort));
        assert_eq!(t.entries.len(), 1);
        let _ = std::fs::remove_dir_all(&d);
    }
}

#[cfg(test)]
mod drop_tests {
    use super::*;

    /// Files let go on a tab were thrown away: the tab asked first whether they are a tab, and egui drops a payload of another kind
    /// than the one asked for.
    #[test]
    fn files_let_go_on_a_tab_go_to_its_folder() {
        let ctx = egui::Context::default();
        let pal = yggdrasil_ui::theme::palette_with(true, None, false);
        let tab = |dir: &str| TabView::new(PathBuf::from(dir), false, Sort::default(), false);
        let pane = Pane {
            tabs: vec![tab("/none/here"), tab("/none/there")],
            active: 0,
            sort: Sort::default(),
            usual: Sort::default(),
            watch: None,
            unwatched: None,
        };
        let frame = |events: Vec<egui::Event>| {
            let (mut actions, mut at) = (vec![], None);
            let screen_rect = Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(900.0, 200.0)));
            let mut out = ctx.run_ui(egui::RawInput { screen_rect, events, ..Default::default() }, |ui| {
                tab_strip(ui, (0, &pane), 0.0, &pal, yggdrasil_conf::DesktopLayout::Windows, &mut actions);
            });
            out.textures_delta.clear();
            for shape in out.shapes {
                if let egui::Shape::Text(t) = shape.shape {
                    if t.galley.job.text == "there" {
                        at = Some(t.visual_bounding_rect().center());
                    }
                }
            }
            (actions, at.expect("the tab is drawn"))
        };
        let (_, at) = frame(vec![]);
        let button =
            |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        frame(vec![egui::Event::PointerMoved(pos2(500.0, 150.0)), button(true)]);
        egui::DragAndDrop::set_payload(&ctx, DragPaths(vec![PathBuf::from("/none/a.txt")]));
        frame(vec![egui::Event::PointerMoved(at)]);
        let (actions, _) = frame(vec![button(false)]);
        let moved = actions.iter().any(
            |a| matches!(a, Action::Move(files, dir) if files.as_slice() == [PathBuf::from("/none/a.txt")] && dir == Path::new("/none/there")),
        );
        assert!(moved, "nothing was moved");
    }

    /// The window buttons and the menu stood 7 points above the tabs' words, which hung below the middle of the title bar.
    #[test]
    fn all_of_the_title_bar_stands_on_one_line() {
        use undo_tests::Window;
        undo_tests::apart("drop_tests::all_of_the_title_bar_stands_on_one_line", |d| {
            std::fs::create_dir_all(d.join("home/.config/yggdrasil")).unwrap();
            for (side, percent) in [("left", 100), ("right", 100), ("left", 175), ("right", 175)] {
                let conf = format!("window_buttons = {side}\ntext_scale = {percent}\n");
                std::fs::write(d.join("home/.config/yggdrasil/panel.conf"), conf).unwrap();
                let mut w = Window::new(d);
                w.ctx.enable_accesskit();
                let mut nodes = vec![];
                for _ in 0..3 {
                    let screen_rect = Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(1000.0, 600.0)));
                    let input = egui::RawInput { screen_rect, ..Default::default() };
                    let mut out = w.ctx.run_ui(input, |ui| eframe::App::ui(&mut w.app, ui, &mut eframe::Frame::_new_kittest()));
                    out.textures_delta.clear();
                    nodes = out.platform_output.accesskit_update.expect("AccessKit is on").nodes;
                }
                assert_eq!(w.ctx.zoom_factor(), percent as f32 / 100.0);
                let bounds = |role, name: &str| {
                    let node = nodes.iter().find(|(_, n)| n.role() == role && n.label() == Some(name)).map(|(_, n)| n);
                    node.and_then(|n| n.bounds()).unwrap_or_else(|| panic!("no {name}"))
                };
                let tab = bounds(egui::Role::Tab, "Documents");
                let (top, bottom) = (tab.y0, tab.y1);
                assert!(top >= 4.0, "{side}, {percent} %: the tab begins at {top}");
                for name in ["Minimize", "Close", "Menu", "Close tab", "New tab (Ctrl+T)"] {
                    let b = bounds(egui::Role::Button, name);
                    let off = (b.y0 + b.y1 - top - bottom) / 2.0;
                    assert!(off.abs() <= 0.5, "{side}, {percent} %: {name} is {off} from the middle of the tab");
                }
                assert_eq!(bounds(egui::Role::Button, "Close").x0 < tab.x0, side == "left");
            }
        });
    }
}

#[cfg(test)]
mod clipboard_tests {
    use super::*;

    #[test]
    fn files_go_onto_the_clipboard_and_come_back() {
        let d = std::env::temp_dir().join(format!("minos-clip-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let a = d.join("HPT FTDI Drivers 2.08.zip");
        let b = d.join("ünïcode & more.txt");
        std::fs::write(&a, b"x").unwrap();
        std::fs::write(&b, b"y").unwrap();
        let text = uri_list(&[a.clone(), b.clone()]);
        assert!(text.contains("HPT%20FTDI%20Drivers%202.08.zip"), "{text}");
        assert_eq!(paths_from_clipboard(&text), vec![a.clone(), b.clone()]);
        // GNOME's form, and plain paths
        assert_eq!(paths_from_clipboard(&format!("copy\nfile://{}", a.display().to_string().replace(' ', "%20"))), vec![a.clone()]);
        assert_eq!(paths_from_clipboard(&format!("{}\n", b.display())), vec![b.clone()]);
        assert_eq!(same_text(&text), same_text(&text.replace("\r\n", "\n")), "Minos's own list comes back with \\n only");
        // ordinary text is not a list of files
        assert!(paths_from_clipboard("hello world").is_empty());
        assert!(paths_from_clipboard("file:///no/such/file").is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }
}

#[cfg(test)]
mod box_tests {
    use super::*;

    fn at(x: f32, y: f32) -> egui::Pos2 {
        pos2(x, y)
    }

    /// YGG-77: a box selects the items it touches; with Ctrl it adds to what was selected; the other way round (drawn up
    /// and to the left) covers the same.
    #[test]
    fn a_box_selects_what_it_covers() {
        let items: Vec<(Rect, PathBuf)> = (0..6)
            .map(|i| (Rect::from_min_size(at(10.0, 10.0 + 30.0 * i as f32), vec2(300.0, 28.0)), PathBuf::from(format!("/d/f{i}"))))
            .collect();
        let names = |s: &BTreeSet<PathBuf>| s.iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect::<Vec<_>>();
        let area = Rect::from_two_pos(at(400.0, 75.0), at(200.0, 130.0));
        assert_eq!(names(&box_covers(&items, area, &BTreeSet::new())), ["f2", "f3", "f4"]);
        let base: BTreeSet<PathBuf> = [PathBuf::from("/d/f0")].into();
        assert_eq!(names(&box_covers(&items, area, &base)), ["f0", "f2", "f3", "f4"]);
        assert!(box_covers(&items, Rect::from_two_pos(at(320.0, 0.0), at(400.0, 500.0)), &BTreeSet::new()).is_empty());
    }

    /// A double tap then drag draws a box: the second touch is armed only when it comes soon after a tap, near it; a long
    /// or moving touch is no tap, and a third tap starts afresh.
    #[test]
    fn a_double_tap_arms_the_box() {
        let mut t = Taps::default();
        t.start(1.0, at(100.0, 100.0));
        assert!(!t.armed);
        t.end(1.1, at(102.0, 101.0));
        t.start(1.3, at(110.0, 105.0));
        assert!(t.armed, "a second tap soon and near");
        t.end(2.0, at(300.0, 400.0));
        assert!(!t.armed);
        // too late, too far, or after a drag: not armed
        t.start(3.0, at(100.0, 100.0));
        t.end(3.1, at(100.0, 100.0));
        t.start(3.6, at(100.0, 100.0));
        assert!(!t.armed, "too late");
        t.end(3.7, at(100.0, 100.0));
        t.start(3.8, at(200.0, 100.0));
        assert!(!t.armed, "too far");
        t.end(3.85, at(200.0, 100.0));
        t.start(4.5, at(100.0, 100.0));
        t.end(4.6, at(150.0, 100.0));
        t.start(4.7, at(150.0, 100.0));
        assert!(!t.armed, "the first touch moved: no tap");
        // the touch that armed does not count as the first tap of another double tap
        let mut t = Taps::default();
        t.start(5.0, at(10.0, 10.0));
        t.end(5.1, at(10.0, 10.0));
        t.start(5.2, at(10.0, 10.0));
        t.end(5.3, at(10.0, 10.0));
        t.start(5.4, at(10.0, 10.0));
        assert!(!t.armed);
    }
}

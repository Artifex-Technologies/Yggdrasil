//! The compositor's second connection to XWayland, for what an X11 window manager does and Smithay's does not, or not at
//! once. It runs on a thread of its own, so the compositor never waits for the X server (XWayland is also a client of the
//! compositor: a blocking read here could wait on a server that waits on us); the compositor hands it jobs and waits for no
//! answer. (What a window asks for before it is shown, `_NET_WM_STATE`, which gave this file its name, Smithay's window
//! manager reads itself: xwayland.rs, map_window_request.)
//!
//! It says which X11 window is active, as EWMH window managers do: `_NET_ACTIVE_WINDOW` on the root, and the X input
//! focus on the window. Smithay sets the property only when the focus has moved, and for a "globally active" window (input
//! hint False with WM_TAKE_FOCUS: every Wine window) it only sends WM_TAKE_FOCUS and waits for the program to take the focus.
//! Wine waits for the window manager to mark its window active first, so neither moved: Fallout 4 through Proton got no keys
//! at all (found 2026-11-23). KWin sets both itself.
//!
//! Two connections set the X input focus, and the server takes each one's requests in its own order only. When a window
//! leaves the keyboard (the window switcher opening, a Wayland window or nothing taking it), Smithay releases the X focus on
//! its connection; a focus this thread gave the window, coming late, put it back on the window for good (YGG-258: an X11
//! window kept the X focus while the switcher was open). So this thread gives the focus only to the window that has the
//! keyboard when it gets to the job, and once the server has taken it, releases it again if the window has left the keyboard
//! meanwhile: the last focus each connection asks for is then the compositor's newest, whichever comes last.
//!
//! A program can move the X focus away from the window with the keyboard without a word to the window manager. One that gives it to
//! a window of its own (a menu such as dmenu's or Wine's) has it for as long as that window is there; but when the focus is left with
//! nobody, whatever is under the pointer or the root window, as after such a menu closed, it is given back here (YGG-398): the
//! compositor sees no change, and the window had no keys until another one was used. (KWin does the same.)
//!
//! It also keeps each X11 program's own icon (`_NET_WM_ICON`) for the dock, whose windows no desktop entry matches (a Windows
//! program through Wine, an X11 program that installed none): the best size of it is written as a PNG, one for each window
//! class, in the runtime folder's `yggdrasil-window-icons` (yggdrasil_conf::dirs::window_icons), where the panel looks for an
//! icon its theme does not have. The first window of a class gives it; it is read when the window is shown and again when its
//! title changes (a program that sets its icon after its window shows).
//!
//! It also asks the X server which process each window's program is (the X-Resource extension: who opened the connection, by the
//! number it has out here). What a window says of itself, `_NET_WM_PID`, is the number inside the program's own sandbox, which out here
//! is nobody or somebody else, and can be anything a program likes (YGG-787).
//!
//! It also keeps ICCCM's WM_STATE in step with minimizing: Iconic when a window is minimized, Normal when it is shown again,
//! sent at once. Wine watches it: a game that minimized itself (old DirectX 9 games do when they lose the focus) is restored
//! only when WM_STATE goes back to Normal. Smithay 0.7 wrote it only when a window was mapped or unmapped, so Wine kept the
//! game at its minimized size, and on the dock's restore only a strip of the picture showed (Dead Space 2, found 2026-11-05).
//! Smithay main's set_hidden, called just before this, writes the same value on the window manager's connection but does not
//! flush it: it goes out with that connection's next request, often at once (set_activated when the window had the keyboard),
//! but not for a window minimized from the dock while another has the keyboard. The write here is kept because it is the one
//! tried with Wine (Dead Space 2); Smithay's alone has not been. The two cannot leave a stale value: set_hidden flushes the
//! connection (its _NET_WM_STATE change) before it queues its WM_STATE, and runs before this job is sent, so an older Iconic
//! of Smithay's is always out before a newer Normal of ours, and the last value written is the newest on both.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender, TryRecvError};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use x11rb::connection::Connection;
use x11rb::protocol::res::{ClientIdMask, ClientIdSpec, ConnectionExt as _};
use x11rb::protocol::xproto::{AtomEnum, ConnectionExt, EventMask, InputFocus, NotifyDetail, NotifyMode, PropMode};
use x11rb::wrapper::ConnectionExt as _;

enum Job {
    /// this window's own icon, kept for its class (unless the class has one already)
    Icon(u32, String),
    /// this X11 window has the keyboard now (0: none has: a Wayland window or nothing has it)
    Activate(u32),
    /// WM_STATE: Iconic (minimized) or Normal
    Iconic(u32, bool),
    /// this window is shown: its program's process is asked for
    Shown(u32),
    /// it is not there any more
    Gone(u32),
}

/// The processes of the windows that are shown, by window.
type Pids = Arc<Mutex<HashMap<u32, u32>>>;

/// Where the compositor leaves jobs for the thread.
struct Outbox<T> {
    tx: Sender<T>,
    /// a byte written here wakes the thread for the job just sent
    wake: UnixStream,
}

/// The thread's end: the jobs, and what it sleeps on beside XWayland's connection.
struct Inbox<T> {
    rx: Receiver<T>,
    woken: UnixStream,
}

fn mailbox<T>() -> std::io::Result<(Outbox<T>, Inbox<T>)> {
    let (tx, rx) = channel();
    let (wake, woken) = UnixStream::pair()?;
    // Neither end ever waits. A few hundred unread bytes fill the pair: while the thread waits for an X server that hangs, the
    // compositor goes on, and a byte that finds no room is not missed, since others lie there already.
    wake.set_nonblocking(true)?;
    woken.set_nonblocking(true)?;
    Ok((Outbox { tx, wake }, Inbox { rx, woken }))
}

impl<T> Outbox<T> {
    fn send(&self, job: T) {
        if self.tx.send(job).is_ok() {
            let _ = (&self.wake).write(&[1]);
        }
    }
}

impl<T> Inbox<T> {
    /// The jobs sent so far, in their order; None once the other end is gone. The bytes are read before the jobs are looked for,
    /// so that a job which comes after the last look still has its byte, and the sleep that follows ends at once. Read after
    /// that look, the byte of a job sent in between was thrown away, and the job lay there until something else woke the
    /// thread: nothing does for a window that waits to be told it is the active one, which then had no keys (YGG-605).
    fn jobs(&self) -> Option<Vec<T>> {
        let mut bytes = [0u8; 64];
        while matches!((&self.woken).read(&mut bytes), Ok(n) if n > 0) {}
        let mut jobs = vec![];
        loop {
            match self.rx.try_recv() {
                Ok(job) => jobs.push(job),
                Err(TryRecvError::Empty) => return Some(jobs),
                Err(TryRecvError::Disconnected) => return None,
            }
        }
    }
}

/// The icon size the dock wants: the smallest offered that is at least this big, else the biggest.
const ICON_WANT: u32 = 64;
/// At most this many 32-bit values of `_NET_WM_ICON` are read (4 MB: a 1024x1024 icon and smaller ones).
const ICON_LONGS: u32 = 1 << 20;

/// The best icon in a `_NET_WM_ICON` list (width, height, then width x height ARGB pixels, for each size): its size and its
/// pixels as RGBA bytes. Sizes past the list's end or bigger than 1024 end the list.
pub fn best_icon(data: &[u32]) -> Option<(u32, u32, Vec<u8>)> {
    let mut found: Vec<(u32, u32, &[u32])> = vec![];
    let mut i = 0usize;
    while i + 2 <= data.len() {
        let (w, h) = (data[i], data[i + 1]);
        if w == 0 || h == 0 || w > 1024 || h > 1024 {
            break;
        }
        let n = (w * h) as usize;
        let Some(px) = data.get(i + 2..i + 2 + n) else { break };
        found.push((w, h, px));
        i += 2 + n;
    }
    let big_enough = found.iter().filter(|(w, h, _)| (*w).min(*h) >= ICON_WANT).min_by_key(|(w, h, _)| w * h);
    let (w, h, px) = big_enough.or_else(|| found.iter().max_by_key(|(w, h, _)| w * h))?;
    let rgba = px.iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8, (p >> 24) as u8]).collect();
    Some((*w, *h, rgba))
}

/// Writes a class's icon (RGBA pixels) as a PNG in `dir`, whole or not at all (written beside it, then moved into place).
fn keep_icon(dir: &std::path::Path, file: &str, (w, h, rgba): (u32, u32, Vec<u8>)) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let tmp = dir.join(format!(".{file}.new"));
    {
        let f = std::io::BufWriter::new(std::fs::File::create(&tmp)?);
        let mut enc = png::Encoder::new(f, w, h);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        let mut wr = enc.write_header().map_err(std::io::Error::other)?;
        wr.write_image_data(&rgba).map_err(std::io::Error::other)?;
    }
    std::fs::rename(&tmp, dir.join(file))
}

/// How long the X focus may be with nobody before it is given back: a program that closes one menu and opens the next gives it to
/// that one itself, and the X server takes no focus that is asked for with an earlier time than the last.
const BACK_AFTER: Duration = Duration::from_millis(50);
/// How often the focus is given back within `BACK_WITHIN`: a program that takes it away each time is left alone then.
const BACK_TIMES: u32 = 3;
const BACK_WITHIN: Duration = Duration::from_secs(1);

/// ICCCM's WM_STATE values.
const NORMAL_STATE: u32 = 1;
const ICONIC_STATE: u32 = 3;

/// The WM_STATE property's value: the state and no icon window.
pub fn wm_state(iconic: bool) -> [u32; 2] {
    [if iconic { ICONIC_STATE } else { NORMAL_STATE }, 0]
}

/// The thread on the second connection, which does the jobs; dropped with the compositor.
pub struct Reader {
    out: Outbox<Job>,
    /// the X11 window that has the keyboard now (0: none), set before the X focus moves on either connection
    keyboard: Arc<AtomicU32>,
    pids: Pids,
}

impl Reader {
    /// Connects to XWayland's display `:n` on a new thread. None when the thread could not be started.
    pub fn start(display: u32) -> Option<Reader> {
        // the thread sleeps until a job comes or XWayland has an event for it
        let (out, inbox) = mailbox::<Job>().ok()?;
        let keyboard = Arc::new(AtomicU32::new(0));
        let has_keyboard = keyboard.clone();
        let pids = Pids::default();
        let found = pids.clone();
        std::thread::Builder::new()
            .name("x11-asked".into())
            .spawn(move || {
                use x11rb::protocol::xproto::ChangeWindowAttributesAux;
                use x11rb::protocol::Event as XEvent;
                let Ok((conn, screen)) = x11rb::rust_connection::RustConnection::connect(Some(&format!(":{display}"))) else {
                    eprintln!("yggdrasil-compositor: no second connection to XWayland's :{display} (x11asked.rs: the active X11 window, icons, WM_STATE)");
                    return;
                };
                let root = conn.setup().roots.get(screen).map(|r| r.root).unwrap_or(0);
                let atom = |name: &str| conn.intern_atom(false, name.as_bytes()).ok().and_then(|c| c.reply().ok()).map(|r| r.atom);
                let (Some(wm_state_atom), Some(active)) = (atom("WM_STATE"), atom("_NET_ACTIVE_WINDOW")) else {
                    return;
                };
                let net_wm_icon = atom("_NET_WM_ICON");
                let icons = yggdrasil_conf::dirs::window_icons();
                // the root's properties are watched: Smithay rewrites _NET_ACTIVE_WINDOW on every focus event, with the window
                // the event was reported on (the root, for a focus set on a window), so the right one is written again. And its
                // focus events: one comes when the focus is left with nobody, the pointer or the root
                let watched = EventMask::PROPERTY_CHANGE | EventMask::FOCUS_CHANGE;
                let _ = conn.change_window_attributes(root, &ChangeWindowAttributesAux::new().event_mask(watched));
                let _ = conn.flush();
                // the window marked active (0: none), once a job has said
                let mut want: Option<u32> = None;
                let set_active = |w: u32| {
                    let now = conn
                        .get_property(false, root, active, AtomEnum::WINDOW, 0, 1)
                        .ok()
                        .and_then(|c| c.reply().ok())
                        .and_then(|r| r.value32().and_then(|mut v| v.next()));
                    if now != Some(w) {
                        let _ = conn.change_property32(PropMode::REPLACE, root, active, AtomEnum::WINDOW, &[w]);
                        let _ = conn.flush();
                    }
                };
                // The X focus for the window with the keyboard. Asked for an answer, the server has taken it by then: left the keyboard
                // meanwhile, the window may have been released on Smithay's connection before that, and is released again here.
                // (Given to another X11 window, its own job, next, gives it to that one.)
                let give_focus = |w: u32| {
                    let _ = conn.set_input_focus(InputFocus::POINTER_ROOT, w, x11rb::CURRENT_TIME);
                    let _ = conn.get_input_focus().map(|c| c.reply());
                    if has_keyboard.load(Ordering::SeqCst) == 0 {
                        let _ = conn.set_input_focus(InputFocus::NONE, x11rb::NONE, x11rb::CURRENT_TIME);
                        let _ = conn.flush();
                    }
                };
                // it goes back to the window with the keyboard, if it is really with no window now (a newer job may have moved it)
                let lost = std::cell::Cell::new(None::<Instant>);
                let mut back = (Instant::now(), 0);
                let mut give_back = || {
                    let w = has_keyboard.load(Ordering::SeqCst);
                    let now = conn.get_input_focus().ok().and_then(|c| c.reply().ok()).map(|r| r.focus);
                    let nobody = [x11rb::NONE, u32::from(InputFocus::POINTER_ROOT), root];
                    if w == 0 || !now.is_some_and(|f| nobody.contains(&f)) {
                        return;
                    }
                    if back.0.elapsed() >= BACK_WITHIN {
                        back = (Instant::now(), 0);
                    }
                    if back.1 < BACK_TIMES {
                        back.1 += 1;
                        give_focus(w);
                    }
                };
                // what XWayland sent (x11rb may also hold events it read while waiting for a reply): false when it went away
                let drain = |want: Option<u32>| -> bool {
                    loop {
                        match conn.poll_for_event() {
                            Ok(Some(XEvent::PropertyNotify(n))) if n.window == root && n.atom == active => {
                                if let Some(w) = want {
                                    set_active(w);
                                }
                            }
                            Ok(Some(XEvent::FocusIn(n)))
                                if n.event == root
                                    && !matches!(n.mode, NotifyMode::GRAB | NotifyMode::UNGRAB)
                                    && matches!(n.detail, NotifyDetail::NONE | NotifyDetail::POINTER_ROOT | NotifyDetail::INFERIOR) =>
                            {
                                lost.set(lost.get().or(Some(Instant::now())));
                            }
                            Ok(Some(_)) => {}
                            Ok(None) => return true,
                            Err(_) => return false,
                        }
                    }
                };
                loop {
                    if !drain(want) {
                        return;
                    }
                    // the jobs (ends when the compositor drops the Reader)
                    let Some(jobs) = inbox.jobs() else { return };
                    for job in jobs {
                        match job {
                            Job::Icon(w, class) => {
                                let (Some(dir), Some(file), Some(prop)) =
                                    (&icons, yggdrasil_conf::dirs::window_icon_file(&class), net_wm_icon)
                                else {
                                    continue;
                                };
                                if dir.join(&file).exists() {
                                    continue;
                                }
                                let data: Vec<u32> = conn
                                    .get_property(false, w, prop, AtomEnum::CARDINAL, 0, ICON_LONGS)
                                    .ok()
                                    .and_then(|c| c.reply().ok())
                                    .and_then(|r| r.value32().map(|v| v.collect()))
                                    .unwrap_or_default();
                                if let Some(icon) = best_icon(&data) {
                                    if let Err(e) = keep_icon(dir, &file, icon) {
                                        eprintln!("yggdrasil-compositor: {class}'s icon could not be kept: {e}");
                                    }
                                }
                            }
                            Job::Activate(w) => {
                                want = Some(w);
                                // a job this thread comes to late (the window has left the keyboard since) gives the focus to nobody
                                if w != 0 && has_keyboard.load(Ordering::SeqCst) == w {
                                    give_focus(w);
                                }
                                set_active(w);
                            }
                            Job::Iconic(w, iconic) => {
                                let _ = conn.change_property32(PropMode::REPLACE, w, wm_state_atom, wm_state_atom, &wm_state(iconic));
                                let _ = conn.flush();
                            }
                            Job::Shown(w) => {
                                let spec = ClientIdSpec { client: w, mask: ClientIdMask::LOCAL_CLIENT_PID };
                                let said = conn.res_query_client_ids(&[spec]).ok().and_then(|c| c.reply().ok());
                                let pid = said.and_then(|r| r.ids.iter().find_map(|id| id.value.first().copied())).filter(|pid| *pid > 0);
                                if let Some(pid) = pid {
                                    found.lock().unwrap_or_else(PoisonError::into_inner).insert(w, pid);
                                }
                            }
                            Job::Gone(w) => {
                                found.lock().unwrap_or_else(PoisonError::into_inner).remove(&w);
                            }
                        }
                    }
                    if lost.get().is_some_and(|at| at.elapsed() >= BACK_AFTER) {
                        lost.set(None);
                        give_back();
                    }
                    // events a reply brought in, before sleeping
                    if !drain(want) {
                        return;
                    }
                    // (a millisecond more: it is over then)
                    let sleep = lost.get().map_or(-1, |at| BACK_AFTER.saturating_sub(at.elapsed()).as_millis() as i32 + 1);
                    let mut fds = [
                        libc::pollfd { fd: conn.stream().as_raw_fd(), events: libc::POLLIN, revents: 0 },
                        libc::pollfd { fd: inbox.woken.as_raw_fd(), events: libc::POLLIN, revents: 0 },
                    ];
                    // SAFETY: two valid pollfd entries on the stack, for as long as the call
                    if unsafe { libc::poll(fds.as_mut_ptr(), 2, sleep) } < 0
                        && std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted
                    {
                        return;
                    }
                }
            })
            .ok()?;
        Some(Reader { out, keyboard, pids })
    }

    /// This window is shown now: `pid` knows its process soon.
    pub fn shown(&self, window: u32) {
        self.out.send(Job::Shown(window));
    }

    /// This window is not there any more (after `shown`, so in this order for the thread too).
    pub fn gone(&self, window: u32) {
        self.out.send(Job::Gone(window));
    }

    /// The process that this window's program is, as the X server knows it; None while it has not said.
    pub fn pid(&self, window: u32) -> Option<u32> {
        self.pids.lock().unwrap_or_else(PoisonError::into_inner).get(&window).copied()
    }

    /// Keep this window's own icon for its class (`class`), unless the class has one already.
    pub fn icon(&self, window: u32, class: &str) {
        self.out.send(Job::Icon(window, class.to_string()));
    }

    /// Mark this window minimized (Iconic) or shown again (Normal) in WM_STATE.
    pub fn iconic(&self, window: u32, iconic: bool) {
        self.out.send(Job::Iconic(window, iconic));
    }

    /// This X11 window has the keyboard (0: no X11 window has): marked active and given the X input focus.
    pub fn activate(&self, window: u32) {
        self.keyboard.store(window, Ordering::SeqCst);
        self.out.send(Job::Activate(window));
    }

    /// The X11 window that had the keyboard has left it: the X focus this thread may still give it is not given, or taken back.
    /// Called before Smithay's leave, which releases the X focus on its own connection.
    pub fn left(&self) {
        self.keyboard.store(0, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_best_icon_is_picked_from_the_list() {
        // a 2x2 red one, then a 64x64 blue one: the 64 is the dock's
        let mut data = vec![2, 2];
        data.extend([0xffff0000u32; 4]);
        data.extend([64, 64]);
        data.extend(std::iter::repeat_n(0x800000ffu32, 64 * 64));
        let (w, h, px) = best_icon(&data).unwrap();
        assert_eq!((w, h), (64, 64));
        assert_eq!(&px[..4], &[0, 0, 255, 128], "ARGB to RGBA, alpha kept");
        // only small ones: the biggest
        assert_eq!(best_icon(&data[..6]).map(|(w, h, _)| (w, h)), Some((2, 2)));
        // a list that ends early, or says a size it cannot hold: what came before it, or nothing
        let mut cut = data.clone();
        cut.truncate(6 + 2 + 100);
        assert_eq!(best_icon(&cut).map(|(w, h, _)| (w, h)), Some((2, 2)));
        assert_eq!(best_icon(&[5000, 5000, 1, 2, 3]), None);
        assert_eq!(best_icon(&[]), None);
        assert_eq!(best_icon(&[0, 0]), None);
    }

    /// Would the thread's sleep end within this time?
    fn wakes<T>(inbox: &Inbox<T>, ms: i32) -> bool {
        let mut fd = libc::pollfd { fd: inbox.woken.as_raw_fd(), events: libc::POLLIN, revents: 0 };
        // SAFETY: one valid pollfd on the stack, for as long as the call
        unsafe { libc::poll(&mut fd, 1, ms) > 0 }
    }

    /// Two jobs, the second a little later each time, so that it also comes right after the thread's last look: it always ends
    /// the thread's next sleep (YGG-605).
    #[test]
    fn a_job_sent_while_the_thread_goes_to_sleep_still_wakes_it() {
        const ROUNDS: u32 = 20_000;
        let (out, inbox) = mailbox::<u32>().unwrap();
        let done = Arc::new(AtomicU32::new(0));
        let theirs = done.clone();
        let sender = std::thread::spawn(move || {
            for round in 0..ROUNDS {
                out.send(2 * round + 1);
                for _ in 0..round % 400 {
                    std::hint::spin_loop();
                }
                out.send(2 * round + 2);
                while theirs.load(Ordering::SeqCst) < 2 * round + 2 {
                    std::thread::yield_now();
                }
            }
        });
        let mut last = 0;
        while last < 2 * ROUNDS {
            assert!(wakes(&inbox, 5_000), "job {} lies there, and the thread sleeps", last + 1);
            for job in inbox.jobs().unwrap() {
                assert_eq!(job, last + 1, "in their order");
                last = job;
            }
            done.store(last, Ordering::SeqCst);
        }
        sender.join().unwrap();
        assert!(inbox.jobs().is_none(), "the other end is gone");
    }

    /// While nobody reads, sending never waits (the compositor would stand still with an X server that hangs), and nothing is lost.
    #[test]
    fn sending_never_waits_for_the_thread() {
        let (out, inbox) = mailbox::<u32>().unwrap();
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            (0..10_000).for_each(|n| out.send(n));
            let _ = tx.send(out);
        });
        let _out = rx.recv_timeout(std::time::Duration::from_secs(20)).expect("sending waits for the thread");
        assert!(wakes(&inbox, 0));
        assert!(inbox.jobs().unwrap().into_iter().eq(0..10_000));
        assert!(!wakes(&inbox, 0), "nothing left: it sleeps");
        assert!(inbox.jobs().unwrap().is_empty());
    }

    #[test]
    fn wm_state_says_minimized_or_not() {
        assert_eq!(wm_state(true), [3, 0], "IconicState, no icon window");
        assert_eq!(wm_state(false), [1, 0], "NormalState");
    }
}

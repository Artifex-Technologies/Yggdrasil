//! The session lock (ext-session-lock-v1): who holds it, what is shown and who has the keyboard while it is on, when the locker
//! is told `locked`, and what happens when the locker goes.
//!
//! - **Locked at once**: from the request on nothing of the session is drawn or gets input (`App::locked`).
//! - **`locked` is sent later**, once every screen that is on has shown a frame made after the request (`Waiting`): the locker
//!   may let the computer sleep when it hears it (yggdrasil-idle does), and what the screens showed last is what they show on
//!   waking. The backends tell which frames were really shown (`lock_frame`, `lock_frame_shown`): the hardware one at the
//!   frame's page flip, and once a screen that is switched off is dark. A screen that is gone or another terminal's shows
//!   nothing of the session and is not waited for; one that never answers is not waited for longer than `ANSWER`.
//! - **One locker**: while it lives, waiting for its answer or holding the lock, any other is refused. One that dies leaves the
//!   session locked, and the next one that asks takes over; only the unlock of a confirmed lock opens the session (Smithay
//!   refuses any other), or a lock given up before its answer in a session that was not locked before it.
//! - **A session locked with no locker** cannot be unlocked by anyone. yggdrasil-idle starts its own lock screen again when that
//!   ends without the password; for any other locker the compositor asks logind to lock the session again, which yggdrasil-idle
//!   answers with ours (`ask_for_locker`).
//! - **A locker that hangs** is as good as none. When somebody presses something it is asked for a sign of life (`locker_heard`);
//!   after `HANGS` without one its connection is ended, and it has gone like any other.

use std::time::Duration;

use smithay::backend::input::{ButtonState, InputTime};
use smithay::input::pointer::{ButtonEvent, MotionEvent};
use smithay::output::Output;
use smithay::reexports::calloop::timer::{TimeoutAction, Timer};
use smithay::reexports::calloop::RegistrationToken;
use smithay::reexports::wayland_protocols::ext::session_lock::v1::server::ext_session_lock_v1::ExtSessionLockV1;
use smithay::reexports::wayland_server::backend::protocol::ProtocolError;
use smithay::reexports::wayland_server::protocol::{wl_output::WlOutput, wl_surface::WlSurface};
use smithay::reexports::wayland_server::Resource;
use smithay::utils::{Logical, Serial, Size, SERIAL_COUNTER};
use smithay::wayland::compositor::with_states;
use smithay::wayland::session_lock::{
    LockSurface, LockSurfaceAttributes, LockSurfaceData, SessionLockHandler, SessionLockManagerState, SessionLocker,
};

use super::{logical_size, App, KbFocus};

/// How long a lock waits for the screens before it is confirmed without them. The locker takes no keys before `locked`,
/// yggdrasil-idle waits 3 s for it before the computer sleeps, and logind lets it wait 5.
const ANSWER: Duration = Duration::from_secs(1);

/// How long a locked session is without a locker before logind is asked for one: yggdrasil-idle has its own running again well
/// before that. Twice as long after each time asked, at most `ASK_AT_MOST`.
const ASK_AFTER: Duration = Duration::from_secs(3);
const ASK_AT_MOST: Duration = Duration::from_secs(60);

/// A locker that has not answered for so many looks, `LOOK` apart, hangs: ten seconds, longer than any picture takes to paint. Looks
/// are counted and not the time, so that seconds in which the compositor itself stood still are not held against the locker.
const HANGS: u32 = 20;
const LOOK: Duration = Duration::from_millis(500);

/// How long to wait before asking logind for a lock screen, `asked` times asked already since the session was locked.
fn ask_pause(asked: u32) -> Duration {
    ASK_AFTER.saturating_mul(1 << asked.min(16)).min(ASK_AT_MOST)
}

/// Whether a lock surface's role object was destroyed while its wl_surface lives: Smithay forgets then what sizes it was sent and
/// answered, of which one with its role has at least the first (`new_surface`).
fn given_up(l: &LockSurface) -> bool {
    with_states(l.wl_surface(), |s| {
        let role = s.data_map.get::<LockSurfaceData>().map(|d| d.lock().unwrap());
        role.is_some_and(|r| r.pending_configures.is_empty() && r.last_acked.is_none())
    })
}

/// The session lock's state.
#[derive(Default)]
pub struct Lock {
    surfaces: Vec<(Output, LockSurface)>,
    /// The lock object of the program that holds the lock or waits for its answer. None while locked: its locker went.
    owner: Option<ExtSessionLockV1>,
    /// the lock not confirmed yet
    waiting: Option<Waiting>,
    /// Counts the locks: a frame is known by it to be made after the lock that waits (`App::lock_frame`).
    count: u64,
    /// Where the session is ours to have locked through logind (the hardware backend; headless with its own bus, never the
    /// nested window, whose logind session is the desktop around it).
    pub asks_logind: bool,
    /// the timer until logind is asked for a lock screen, and how often it was since the session was locked
    ask_timer: Option<RegistrationToken>,
    asked: u32,
    /// The locker was asked for a sign of life, and a timer looks for it.
    questioned: Option<RegistrationToken>,
}

/// Asks a lock surface's program for a sign of life: it is told the size it has once more, which it must acknowledge. None when it
/// gave the surface up.
fn question(l: &LockSurface) -> Option<Serial> {
    if !l.alive() || given_up(l) {
        return None;
    }
    // Smithay sends no size twice, so what was acknowledged is put aside while it is sent
    let role = |f: &mut dyn FnMut(&mut LockSurfaceAttributes)| {
        with_states(l.wl_surface(), |s| f(&mut s.data_map.get::<LockSurfaceData>().unwrap().lock().unwrap()))
    };
    let (mut acked, mut serial) = (None, None);
    role(&mut |r| serial = r.pending_configures.last().map(|c| c.serial));
    if serial.is_some() {
        return serial; // (a size it has not answered yet is question enough)
    }
    let size = l.with_pending_state(|s| s.size);
    role(&mut |r| {
        acked = r.last_acked.take();
        r.server_pending = None;
    });
    l.with_pending_state(|s| s.size = size);
    l.send_configure();
    role(&mut |r| {
        r.last_acked = acked.take();
        serial = r.pending_configures.last().map(|c| c.serial);
    });
    serial
}

/// Whether the program has not acknowledged the size `serial` yet.
fn owes(l: &LockSurface, serial: Serial) -> bool {
    l.alive()
        && with_states(l.wl_surface(), |s| {
            let role = s.data_map.get::<LockSurfaceData>().map(|d| d.lock().unwrap());
            role.is_some_and(|r| r.pending_configures.iter().any(|c| c.serial == serial))
        })
}

/// A lock the screens have not all shown yet.
struct Waiting {
    confirmation: SessionLocker,
    /// The session was locked before it (its locker had died): given up, it leaves the session locked.
    was_locked: bool,
    /// the screens that have shown a frame made after it
    shown: Vec<Output>,
    /// the end of `ANSWER`
    timer: Option<RegistrationToken>,
}

impl SessionLockHandler for App {
    fn lock_state(&mut self) -> &mut SessionLockManagerState {
        &mut self.lock_state
    }

    fn lock(&mut self, confirmation: SessionLocker) {
        self.wake();
        // A second locker while the first is running is refused (dropping the confirmation tells it "finished"), also while the
        // first waits for its answer. One whose locker died may be taken over by a new one, which can then unlock.
        if self.locker().is_some() {
            return;
        }
        let was_locked = self.locked;
        if self.lock.owner.is_some() {
            self.locker_went();
        }
        self.stop_asking();
        self.lock.owner = Some(confirmation.ext_session_lock().clone());
        self.lock.count += 1;
        // from now on nothing of the session is drawn or receives input (what waits for the X server came before)
        self.let_input_go(true);
        self.locked = true;
        self.locked_hint(true);
        self.let_go_of_input();
        // the keyboard is the lock's now (and the window used last's after it)
        self.lock_keyboard();
        let timer = self.loop_handle.insert_source(Timer::from_duration(ANSWER), |_, _, app| {
            // spent: dropped here
            if let Some(w) = app.lock.waiting.as_mut() {
                w.timer = None;
            }
            eprintln!(
                "yggdrasil-compositor: locked, but not every screen has shown it after {} s: {} (the locker is told it is locked all the same)",
                ANSWER.as_secs(),
                app.unanswered().join(", ")
            );
            app.confirm_lock();
            TimeoutAction::Drop
        });
        self.lock.waiting = Some(Waiting { confirmation, was_locked, shown: vec![], timer: timer.ok() });
        // with no screen that shows anything there is none to wait for
        self.settle_lock();
    }

    /// The locker that holds a confirmed lock unlocks: Smithay lets no other do it.
    fn unlock(&mut self) {
        self.wake();
        self.locked = false;
        self.locked_hint(false);
        self.lock.surfaces.clear();
        self.lock.owner = None;
        self.lock.asked = 0;
        self.let_go_of_input();
        // the keyboard goes back to the window used last (it was the lock's while locked)
        self.focus_back();
    }

    /// A lock its program gave up before it was confirmed (giving up a confirmed one is a protocol error, and the session stays
    /// locked; a refused one is not told here). The session is unlocked again only when this lock is what locked it: in one
    /// whose earlier locker died it was asked for in place of a password, and the session stays locked.
    fn lock_destroyed(&mut self, lock: &ExtSessionLockV1) {
        if self.lock.waiting.as_ref().is_none_or(|w| w.confirmation.ext_session_lock() != lock) {
            return;
        }
        match self.stop_waiting() {
            Some(w) if !w.was_locked => self.unlock(),
            _ => self.locker_went(),
        }
    }

    /// One lock surface per screen, as big as it. Only the surfaces of the lock that holds the session or waits for it are taken:
    /// showing another program's would put up its lock screen in place of the real one, with the keyboard and so the password.
    /// Smithay passes on no surface of a lock it refused (sent `finished`), but it leaves the match to us while a lock waits for
    /// its answer. A screen that went as the locker asked for it gets none: nothing would show it.
    fn new_surface(&mut self, surface: LockSurface, output: WlOutput) {
        if self.lock.owner.as_ref() != Some(surface.ext_session_lock()) {
            return;
        }
        let Some(output) = Output::from_resource(&output).filter(|o| self.space.outputs().any(|x| x == o)) else { return };
        let size = logical_size(&output);
        surface.with_pending_state(|s| s.size = Some((size.w as u32, size.h as u32).into()));
        surface.send_configure();
        let main = output == self.output;
        // (one that was another screen's, given up there and taken again at once, is this one's alone)
        self.lock.surfaces.retain(|(o, l)| o != &output && *l != surface);
        self.lock.surfaces.push((output, surface.clone()));
        if main {
            let kb = self.keyboard.clone();
            kb.set_focus(self, Some(KbFocus::Wl(surface.wl_surface().clone())), SERIAL_COUNTER.next_serial());
        }
        self.lock_focus();
    }
}

impl App {
    /// The lock of the program that holds it or waits for its answer, while that program lives.
    pub fn locker(&self) -> Option<&ExtSessionLockV1> {
        self.lock.owner.as_ref().filter(|l| l.is_alive())
    }

    /// Whether the session is locked and whether anybody can unlock it, in a word (wmctl.rs has them: `locker`).
    pub fn locker_word(&self) -> &'static str {
        match (self.locked, self.locker(), &self.lock.waiting) {
            (false, ..) => "unlocked",
            (true, None, _) => "missing",
            (true, Some(_), Some(_)) => "waiting",
            (true, Some(_), None) => "locked",
        }
    }

    /// The session was just locked or unlocked: what a button, a pen, a finger or a key held down keeps going ends here. The
    /// program under it hears the pointer leave and its fingers cancelled, a drag is cancelled, a window being moved or resized
    /// stays where it is, the window switcher and a hint close, a shortcut repeats no more. Nothing of it starts again: a
    /// button still down is let go unheard later (`App::button`), as a release would finish its click, and a finger's slot is
    /// nobody's. The pointer is then on what it is over now: the lock screen, or a window.
    fn let_go_of_input(&mut self) {
        self.touch_cancel();
        self.pen_lets_go();
        let (pointer, location) = (self.pointer.clone(), self.pointer_location);
        let (serial, time) = (SERIAL_COUNTER.next_serial(), InputTime::now());
        // off everything first: a grab that ends gives the pointer back to what it was last told is under it
        pointer.motion(self, None, &MotionEvent { location, serial, time });
        pointer.unset_grab(self, serial, time);
        // nor does Smithay count them as down: a click made meanwhile would not end before they are up
        for i in 0..self.buttons.len() {
            if !std::mem::replace(&mut self.buttons[i].1, true) {
                let button = self.buttons[i].0;
                pointer.button(self, &ButtonEvent { button, state: ButtonState::Released, serial, time });
            }
        }
        pointer.frame(self);
        (self.tap, self.repeating) = (None, None);
        (self.switcher, self.switcher_back) = (None, None);
        self.end_hint();
        self.pointer_moved_to(location);
    }

    /// The lock surfaces changed, or their screens did: the keyboard is on one of them, and the pointer on the one that is under
    /// it now, though the mouse did not move, so that a click counts at once.
    fn lock_focus(&mut self) {
        self.lock_keyboard();
        self.pointer_moved_to(self.pointer_location);
    }

    /// While locked the keyboard is on a lock surface whenever there is one: where it is already, else the main screen's, else
    /// the first; with none nobody has it.
    fn lock_keyboard(&mut self) {
        let has = self.focused_surface();
        if has.is_some_and(|s| self.lock_surface_screen(&s).is_some()) {
            return;
        }
        let next = self.lock_surface_on(&self.output).or_else(|| self.lock_surfaces().next().map(|(_, s)| s));
        let next = next.map(|s| KbFocus::Wl(s.clone()));
        let kb = self.keyboard.clone();
        kb.set_focus(self, next, SERIAL_COUNTER.next_serial());
    }

    /// The lock surfaces, each with its screen.
    pub fn lock_surfaces(&self) -> impl Iterator<Item = (&Output, &WlSurface)> {
        self.lock.surfaces.iter().map(|(o, l)| (o, l.wl_surface()))
    }

    /// The screen a lock surface is on.
    pub fn lock_surface_screen(&self, surface: &WlSurface) -> Option<Output> {
        self.lock_surfaces().find(|(_, s)| *s == surface).map(|(o, _)| o.clone())
    }

    /// The lock surface of a screen.
    pub fn lock_surface_on(&self, output: &Output) -> Option<&WlSurface> {
        self.lock_surfaces().find(|(o, _)| *o == output).map(|(_, s)| s)
    }

    /// The lock surfaces: their output and the size the locker drew at (None until it has).
    pub fn lock_infos(&self) -> Vec<(Output, Option<Size<u32, Logical>>)> {
        self.lock.surfaces.iter().map(|(o, l)| (o.clone(), l.with_committed_state(|c| c.and_then(|c| c.size)))).collect()
    }

    /// The screens changed (their size, their scale, where they are): each lock surface is as big as its screen.
    pub fn resize_lock_surfaces(&mut self) {
        if !self.locked {
            return;
        }
        // (one without its role would pass for one that has it again)
        for (o, ls) in self.lock.surfaces.iter().filter(|(_, ls)| !given_up(ls)) {
            let size = logical_size(o);
            ls.with_pending_state(|s| s.size = Some((size.w as u32, size.h as u32).into()));
            ls.send_configure();
        }
        self.lock_focus();
    }

    /// A lock surface is gone, its own surface or its role alone destroyed: its screen shows black, and the keyboard goes to
    /// another one.
    pub fn lock_surface_gone(&mut self, surface: &WlSurface) {
        if self.lock_surface_screen(surface).is_some() {
            self.lock.surfaces.retain(|(_, l)| l.wl_surface() != surface);
            self.lock_focus();
            self.wake();
        }
    }

    /// A screen went while locked, its lock surface with it.
    pub fn lock_screen_gone(&mut self, o: &Output) {
        self.lock.surfaces.retain(|(x, _)| x != o);
        self.lock_keyboard();
    }

    /// What a frame drawn now is of the lock: Some while locked (which lock's: `lock_frame_shown` takes it back once the frame
    /// is on the screen), None when it shows the session.
    pub fn lock_frame(&self) -> Option<u64> {
        self.locked.then_some(self.lock.count)
    }

    /// The screen `o` shows a frame that was drawn as `made` says (`lock_frame`), or shows already what such a frame would, or is
    /// switched off and dark.
    pub fn lock_frame_shown(&mut self, o: &Output, made: Option<u64>) {
        let count = self.lock.count;
        let Some(w) = self.lock.waiting.as_mut().filter(|_| made == Some(count)) else { return };
        if !w.shown.contains(o) {
            w.shown.push(o.clone());
        }
        self.settle_lock();
    }

    /// The screens the lock still waits for: those that have not shown a frame made after it (nor gone dark). One whose link went
    /// (kept a moment, the last one longer: outputs.rs) and all of them while another terminal has them show nothing of the
    /// session. Nor is a virtual one waited for: nothing is on it but the copies asked for, and each is drawn then, locked.
    fn unanswered(&self) -> Vec<String> {
        let Some(w) = self.lock.waiting.as_ref().filter(|_| !self.session_paused) else { return vec![] };
        let leaving = self.leaving_outputs();
        let lit = self.space.outputs().chain(self.copies().map(|(copy, _)| copy));
        let missing = lit.filter(|o| !leaving.contains(o) && !w.shown.contains(o) && !self.is_virtual(&o.name()));
        missing.map(|o| o.name()).collect()
    }

    /// Confirms the lock that waits when no screen is missing: after a frame was shown, and when a screen came or went, which
    /// changes which ones count.
    pub fn settle_lock(&mut self) {
        if self.lock.waiting.is_some() && self.unanswered().is_empty() {
            self.confirm_lock();
        }
    }

    fn confirm_lock(&mut self) {
        // (a locker that has just died is told nothing: the end of this turn of the loop sees that it went)
        if let Some(w) = self.stop_waiting().filter(|w| w.confirmation.ext_session_lock().is_alive()) {
            w.confirmation.lock();
        }
    }

    /// The lock waits no longer: its timer ends.
    fn stop_waiting(&mut self) -> Option<Waiting> {
        let mut w = self.lock.waiting.take()?;
        if let Some(t) = w.timer.take() {
            self.loop_handle.remove(t);
        }
        Some(w)
    }

    /// After every turn of the loop, on every backend: the pointer is on what is under it now, input that waited for the X server
    /// goes on, the X server is told the order the windows are drawn in, what the programs are to be told goes out, and a locker
    /// that went (it ended, or a protocol error ended it) is noticed, as is a lock surface it gave up by its role alone: Smithay
    /// tells the compositor nothing of either.
    pub fn turn_done(&mut self) {
        let given: Vec<WlSurface> = self.lock.surfaces.iter().filter(|(_, l)| given_up(l)).map(|(_, l)| l.wl_surface().clone()).collect();
        given.iter().for_each(|s| self.lock_surface_gone(s));
        self.renew_pointer(false);
        self.let_input_go(false);
        self.x11_stack();
        let _ = self.display_handle.flush_clients();
        if self.lock.owner.as_ref().is_some_and(|l| !l.is_alive()) {
            self.locker_went();
        }
        self.note_shown();
    }

    /// Somebody pressed something. While locked it is the locker's to answer, so it is asked for a sign of life, once at a time; at
    /// rest nobody is, and nothing runs. One that gives none, or has put up nothing by then to be asked with, hangs: its connection
    /// is ended, and yggdrasil-idle, asked for a lock screen, ends the program and starts another.
    pub fn locker_heard(&mut self) {
        if !self.locked || self.lock.questioned.is_some() || self.session_paused {
            return;
        }
        let Some(lock) = self.locker().cloned() else { return };
        if self.space.outputs().next().is_none() {
            return;
        }
        let asked: Vec<(LockSurface, Serial)> = self.lock.surfaces.iter().filter_map(|(_, l)| Some((l.clone(), question(l)?))).collect();
        let mut looks = 0;
        let timer = self.loop_handle.insert_source(Timer::from_duration(LOOK), move |_, _, app| {
            looks += 1;
            // (its surfaces are answered for one by one, but one answer is a sign of life)
            let silent = match asked.is_empty() {
                true => app.lock.surfaces.is_empty(),
                false => asked.iter().all(|(l, serial)| owes(l, *serial)),
            };
            if app.locker() != Some(&lock) || !silent {
                app.lock.questioned = None;
                return TimeoutAction::Drop;
            }
            if looks < HANGS {
                return TimeoutAction::ToDuration(LOOK);
            }
            app.lock.questioned = None;
            eprintln!("yggdrasil-compositor: the lock screen has not answered for {} s: it is ended", (LOOK * HANGS).as_secs());
            if let Some(c) = lock.client() {
                let interface = lock.id().interface().name.to_string();
                let message = "the lock screen does not answer".to_string();
                c.kill(&app.display_handle, ProtocolError { code: 0, object_id: 0, object_interface: interface, message });
            }
            TimeoutAction::Drop
        });
        self.lock.questioned = timer.ok();
    }

    /// The program that held the lock, or waited for its answer, is gone: the session stays locked, all black, and one that
    /// takes over is waited for.
    fn locker_went(&mut self) {
        self.stop_waiting();
        self.lock.owner = None;
        self.lock.surfaces.clear();
        self.lock_focus();
        self.wake();
        self.ask_for_locker();
    }

    /// A timer that asks logind to lock the session again when no locker holds it by then, as Super+L does: yggdrasil-idle hears
    /// it and starts our lock screen. It asks again, less and less often, until a locker comes.
    fn ask_for_locker(&mut self) {
        if !self.lock.asks_logind || self.lock.ask_timer.is_some() {
            return;
        }
        let timer = self.loop_handle.insert_source(Timer::from_duration(ask_pause(self.lock.asked)), |_, _, app| {
            app.lock.ask_timer = None;
            eprintln!("yggdrasil-compositor: the session is locked and its lock screen is gone: logind is asked to lock it again");
            app.lock.asked += 1;
            app.spawn("loginctl lock-session");
            app.ask_for_locker();
            TimeoutAction::Drop
        });
        self.lock.ask_timer = timer.ok();
    }

    /// A locker came: nothing is asked for.
    fn stop_asking(&mut self) {
        if let Some(t) = self.lock.ask_timer.take() {
            self.loop_handle.remove(t);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{ask_pause, ANSWER, ASK_AFTER};
    use std::time::Duration;

    #[test]
    fn logind_is_asked_for_a_lock_screen_less_and_less_often() {
        let s: Vec<u64> = (0..7).map(|n| ask_pause(n).as_secs()).collect();
        assert_eq!(s, [3, 6, 12, 24, 48, 60, 60]);
        assert_eq!(ask_pause(u32::MAX), Duration::from_secs(60), "however long it goes on");
        // the locker hears `locked` before yggdrasil-idle (3 s) and logind (5 s) stop waiting for it
        assert!(ANSWER < Duration::from_secs(3) && ASK_AFTER > ANSWER);
    }
}

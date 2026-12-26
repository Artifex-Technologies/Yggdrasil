//! The programs the panel starts and leaves alone: an app, a page of Settings, the player of a notification's sound. Each is
//! collected the moment it ends. One that is not keeps its place in the list of processes for as long as the panel runs: 325 of
//! them stood there on a computer that had been on for ten days.

use std::process::{Child, Command};
use std::sync::OnceLock;

use calloop::channel::{Event, Sender};
use calloop::generic::Generic;
use calloop::{Interest, LoopHandle, Mode, PostAction};
use rustix::process::{pidfd_open, Pid, PidfdFlags};

/// The way to the loop that collects them.
static LOOP: OnceLock<Sender<Child>> = OnceLock::new();

/// Starts a program and leaves it alone (nothing happens when it is not installed).
pub fn start(cmd: &mut Command) {
    if let Ok(child) = cmd.spawn() {
        leave(child);
    }
}

/// Leaves a program alone that was started already.
pub fn leave(child: Child) {
    let sent = match LOOP.get() {
        Some(l) => l.send(child).map_err(|e| e.0),
        None => Err(child),
    };
    if let Err(child) = sent {
        wait_beside(child);
    }
}

/// From now on this loop collects them, without a thread for each: some run all day.
pub fn collect_in<D: 'static>(handle: &LoopHandle<'static, D>) {
    let (tx, rx) = calloop::channel::channel();
    let h = handle.downgrade();
    let there = handle.insert_source(rx, move |e, _, _| {
        if let (Event::Msg(child), Some(h)) = (e, h.upgrade()) {
            watch(&h, child);
        }
    });
    if there.is_ok() {
        let _ = LOOP.set(tx);
    }
}

/// Wakes the loop once, when the program ends.
fn watch<D: 'static>(handle: &LoopHandle<'static, D>, mut child: Child) {
    let Ok(ended) = pidfd_open(Pid::from_child(&child), PidfdFlags::empty()) else { return wait_beside(child) };
    let _ = handle.insert_source(Generic::new(ended, Interest::READ, Mode::Level), move |_, _, _| {
        Ok(if matches!(child.try_wait(), Ok(None)) { PostAction::Continue } else { PostAction::Remove })
    });
}

/// Without a loop (it has not begun or is over) or a free descriptor.
fn wait_beside(mut child: Child) {
    let _ = std::thread::Builder::new().spawn(move || child.wait());
}

#[cfg(test)]
mod tests {
    use super::*;
    use calloop::EventLoop;
    use std::time::{Duration, Instant};

    fn begun(cmd: &[&str]) -> (u32, Child) {
        let child = Command::new(cmd[0]).args(&cmd[1..]).spawn().unwrap();
        (child.id(), child)
    }

    fn in_the_list(id: u32) -> bool {
        std::path::Path::new(&format!("/proc/{id}")).exists()
    }

    fn until_collected(l: &mut EventLoop<()>, ids: &[u32]) {
        let since = Instant::now();
        while ids.iter().any(|id| in_the_list(*id)) {
            assert!(since.elapsed() < Duration::from_secs(20), "{ids:?}");
            l.dispatch(Duration::from_millis(20), &mut ()).unwrap();
        }
    }

    #[test]
    fn what_ended_is_collected_and_what_runs_goes_on() {
        let mut l = EventLoop::<()>::try_new().unwrap();
        // before the loop is there
        let (early, child) = begun(&["true"]);
        leave(child);
        until_collected(&mut l, &[early]);

        collect_in(&l.handle());
        let (long, child) = begun(&["sleep", "60"]);
        leave(child);
        let short = [&["true"][..], &["false"], &["sh", "-c", "exit 3"]].map(|cmd| {
            let (id, child) = begun(cmd);
            leave(child);
            id
        });
        until_collected(&mut l, &short);
        assert!(in_the_list(long));
        let sleep = Pid::from_raw(long as i32).unwrap();
        rustix::process::kill_process(sleep, rustix::process::Signal::KILL).unwrap();
        until_collected(&mut l, &[long]);

        // and after it
        drop(l);
        let (late, child) = begun(&["true"]);
        leave(child);
        until_collected(&mut EventLoop::try_new().unwrap(), &[late]);
    }
}

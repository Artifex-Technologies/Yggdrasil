//! What the compositor sends the lock screen, read on a thread of its own. The compositor keeps little for a program that does not
//! read (4 kB, the moves of half a second with a fast mouse) and then ends its connection, and painting every screen can take
//! longer than that. Read here at once, the events wait in the lock screen's own queue until its loop comes to them.

use std::sync::mpsc::TrySendError;

use calloop::channel::{sync_channel, Channel};
use rustix::event::{poll, PollFd, PollFlags};
use rustix::io::Errno;
use wayland_client::backend::WaylandError;
use wayland_client::Connection;

/// Starts the thread. A message in the channel says that there are events to dispatch, one message however many they are; the
/// connection's end (the compositor's, or a protocol error) closes it. From here on nobody else may read the connection or wait
/// for an answer on it with `roundtrip`: this thread takes whatever comes.
pub fn read(conn: Connection) -> std::io::Result<Channel<()>> {
    let (come, events) = sync_channel(1);
    std::thread::Builder::new().name("Wayland events".into()).spawn(move || {
        while next(&conn).is_ok() {
            // (full: the loop has not come to the last message yet, and finds these events with it)
            if let Err(TrySendError::Disconnected(())) = come.try_send(()) {
                return;
            }
        }
    })?;
    Ok(events)
}

/// Waits for the compositor to send something and hands it to the queue.
fn next(conn: &Connection) -> Result<(), WaylandError> {
    // (always given: only libwayland's backend can say that events wait undispatched)
    let Some(guard) = conn.prepare_read() else { return Ok(()) };
    loop {
        match poll(&mut [PollFd::new(&guard.connection_fd(), PollFlags::IN)], None) {
            Ok(_) => break,
            Err(Errno::INTR) => {}
            Err(e) => return Err(WaylandError::Io(e.into())),
        }
    }
    match guard.read() {
        Err(WaylandError::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => Ok(()),
        read => read.map(drop),
    }
}

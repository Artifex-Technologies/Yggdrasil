//! Two pictures of a screen's size in one shared-memory file: one on the screen, one that is drawn into. For what moves (the start
//! screen, the screensaver, the lock screen's falling characters), where a new file for every frame would cost too much.

use std::os::fd::AsFd;

use memmap2::MmapMut;
use wayland_client::protocol::{
    wl_buffer::WlBuffer,
    wl_shm::{self, WlShm},
    wl_shm_pool::WlShmPool,
};
use wayland_client::{Dispatch, QueueHandle};

/// One of the two, and whether the compositor still has it. Destroyed when dropped: when the screen changes size both are replaced,
/// and a proxy that is only dropped leaves the buffer, and its mapping of the memory, in the compositor (the screensaver can run for
/// hours). Destroying one the compositor still shows is allowed, since its memory is never written again; it also stops a late release
/// of the old buffer from marking the new one at its place as free.
struct Buf(WlBuffer, bool);

impl Drop for Buf {
    fn drop(&mut self) {
        self.0.destroy();
    }
}

pub struct Pair {
    bufs: [Buf; 2],
    map: MmapMut,
}

impl Pair {
    /// `id` is what the events of the first and the second come with.
    pub fn new<D, I>(shm: &WlShm, qh: &QueueHandle<D>, (w, h): (u32, u32), id: impl Fn(usize) -> I) -> Option<Pair>
    where
        D: Dispatch<WlBuffer, I> + Dispatch<WlShmPool, ()> + 'static,
        I: Send + Sync + 'static,
    {
        let one = w as usize * h as usize * 4;
        let fd = rustix::fs::memfd_create(c"yggdrasil-frames", rustix::fs::MemfdFlags::CLOEXEC).ok()?;
        rustix::fs::ftruncate(&fd, one as u64 * 2).ok()?;
        let file = std::fs::File::from(fd);
        // SAFETY: nobody else writes into this file or makes it shorter: it has no name, and the compositor only reads it
        let map = unsafe { MmapMut::map_mut(&file) }.ok()?;
        let pool = shm.create_pool(file.as_fd(), i32::try_from(one * 2).ok()?, qh, ());
        let bufs = [0, 1].map(|k| {
            let format = wl_shm::Format::Argb8888;
            Buf(pool.create_buffer((k * one) as i32, w as i32, h as i32, w as i32 * 4, format, qh, id(k)), false)
        });
        pool.destroy();
        Some(Pair { bufs, map })
    }

    /// The compositor is done with this one.
    pub fn released(&mut self, k: usize) {
        self.bufs[k].1 = false;
    }

    /// One to draw into, with its bytes (B, G, R, A), taken for the compositor, and which of the two it is: it still holds what was
    /// drawn there last. None while the compositor has both.
    pub fn take(&mut self) -> Option<(&WlBuffer, &mut [u8], usize)> {
        let k = self.bufs.iter().position(|b| !b.1)?;
        self.bufs[k].1 = true;
        let one = self.map.len() / 2;
        Some((&self.bufs[k].0, &mut self.map[k * one..(k + 1) * one], k))
    }
}

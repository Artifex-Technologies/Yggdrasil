//! wlr-screencopy (version 3): a program asks for a copy of an output, or of a part of it, in a shared-memory buffer of its own.
//! grim (and with it yggdrasil-shot and the colour picker) and Sunshine take screenshots and stream the screen this way.
//! Smithay does not ship this protocol, so it is written here, like wlr-foreign-toplevel in toplevels.rs.
//!
//! The headless backend fills the copies from its pictures in memory (headless.rs), the hardware backend draws them again on the
//! GPU (readback.rs); the nested window offers none. While the session is locked the picture is the lock screen's, so a copy
//! never shows what the lock hides. Copies go in XRGB8888 (ARGB8888 is accepted too) in shared memory, and on the hardware
//! backend with OpenGL ES also in a GPU buffer (version 3's linux_dmabuf, for a whole screen: `Screencopy::dmabuf`). The pointer
//! is painted into shared memory when the program asks (overlay_cursor: grim -c).

use std::collections::HashSet;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use smithay::output::Output;
use smithay::reexports::wayland_server::backend::ClientId;
use smithay::reexports::wayland_server::protocol::{wl_buffer::WlBuffer, wl_shm};
use smithay::reexports::wayland_server::{Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource};
use smithay::utils::{Physical, Rectangle};
use wayland_protocols_wlr::screencopy::v1::server::{
    zwlr_screencopy_frame_v1::{self, ZwlrScreencopyFrameV1},
    zwlr_screencopy_manager_v1::{self, ZwlrScreencopyManagerV1},
};

use crate::state::App;

/// One copy asked for and not yet made: made after the next frame is drawn (headless.rs).
pub struct Copy {
    pub frame: ZwlrScreencopyFrameV1,
    pub buffer: WlBuffer,
    pub output: Output,
    /// the part of the output's picture, in its pixels
    pub region: Rectangle<i32, Physical>,
    /// copy_with_damage: wait until something on the output changed (except for the first copy of a program)
    pub with_damage: bool,
    /// the pointer painted in
    pub cursor: bool,
}

/// A program that has asked for two copies of a screen within this time records or streams it. (A screenshot is a program of its
/// own that asks once.) Longer than the compositor itself may stand still for a flip that the driver lost, 20 s: no program can ask
/// meanwhile, and none has stopped.
const RECORDS: Duration = Duration::from_secs(60);

/// When a program asked for its last copy of a screen, and for the one before.
struct Asked<C> {
    by: C,
    screen: String,
    last: Instant,
    before: Option<Instant>,
}

/// Who asked for copies of which screen in the last `RECORDS`.
pub struct Askers<C>(Vec<Asked<C>>);

impl<C: PartialEq> Askers<C> {
    fn asked(&mut self, by: C, screen: String, now: Instant) {
        self.0.retain(|a| now.saturating_duration_since(a.last) < RECORDS);
        match self.0.iter_mut().find(|a| a.by == by && a.screen == screen) {
            Some(a) => (a.before, a.last) = (Some(a.last), now),
            None => self.0.push(Asked { by, screen, last: now, before: None }),
        }
    }

    fn record(&self, screen: &str, now: Instant) -> bool {
        self.0.iter().any(|a| a.screen == screen && a.before.is_some_and(|b| now.saturating_duration_since(b) < RECORDS))
    }
}

impl<C> Default for Askers<C> {
    fn default() -> Self {
        Askers(Vec::new())
    }
}

#[derive(Default)]
pub struct Screencopy {
    pub pending: Vec<Copy>,
    /// (program, output) pairs that have had a copy: their next copy_with_damage waits for a change
    pub seen: HashSet<(ClientId, String)>,
    /// the GPU buffer formats a whole screen's copy may go in (the hardware backend with OpenGL ES); empty: shared memory only
    pub dmabuf: Vec<smithay::backend::allocator::Fourcc>,
    askers: Askers<ClientId>,
}

impl Screencopy {
    /// Whether a program records or streams the screen: it took more than one copy lately, or waits for the next change.
    pub fn records(&self, o: &Output, now: Instant) -> bool {
        self.pending.iter().any(|c| c.with_damage && c.output == *o) || self.askers.record(&o.name(), now)
    }

    /// A program's first copy of an output was made. The pairs of programs that have gone are let go when a new pair comes:
    /// every screenshot or colour picker run is a new program, and its pairs stayed for good.
    pub fn saw(&mut self, dh: &DisplayHandle, key: (ClientId, String)) {
        if self.seen.insert(key) {
            self.seen.retain(|(c, _)| dh.backend_handle().get_client_data(c.clone()).is_ok());
        }
    }
}

/// What a frame object knows: the output and part asked for, and whether a copy was already asked of it.
pub struct FrameData {
    output: Option<Output>,
    region: Rectangle<i32, Physical>,
    cursor: bool,
    used: Mutex<bool>,
}

pub fn create_global(dh: &DisplayHandle) {
    dh.create_global::<App, ZwlrScreencopyManagerV1, ()>(3, ());
}

/// The part of an output's picture that a logical rectangle (relative to the output's corner) covers, cut to the picture.
pub fn physical_region(output: &Output, logical: Option<(i32, i32, i32, i32)>) -> Option<Rectangle<i32, Physical>> {
    let mode = output.current_mode()?.size;
    let whole = Rectangle::<i32, Physical>::from_size((mode.w, mode.h).into());
    let Some((x, y, w, h)) = logical else { return Some(whole) };
    if w <= 0 || h <= 0 {
        return None;
    }
    let s = output.current_scale().fractional_scale();
    let (x0, y0) = ((x as f64 * s).round() as i32, (y as f64 * s).round() as i32);
    let (x1, y1) = (((x + w) as f64 * s).round() as i32, ((y + h) as f64 * s).round() as i32);
    Rectangle::<i32, Physical>::new((x0, y0).into(), (x1 - x0, y1 - y0).into()).intersection(whole).filter(|r| !r.is_empty())
}

impl App {
    fn new_frame(
        &mut self,
        init: &mut DataInit<'_, Self>,
        frame: New<ZwlrScreencopyFrameV1>,
        output: Option<Output>,
        logical: Option<(i32, i32, i32, i32)>,
        cursor: bool,
    ) {
        let region = output.as_ref().and_then(|o| physical_region(o, logical));
        let data = FrameData { output: output.clone(), region: region.unwrap_or_default(), cursor, used: Mutex::new(false) };
        let frame = init.init(frame, data);
        let Some(region) = region.filter(|_| output.is_some()) else {
            frame.failed();
            return;
        };
        let (w, h) = (region.size.w as u32, region.size.h as u32);
        frame.buffer(wl_shm::Format::Xrgb8888, w, h, w * 4);
        if frame.version() >= 3 {
            // a whole screen may also go in a GPU buffer (a part of one: shared memory only)
            if logical.is_none() {
                for f in &self.screencopy.dmabuf {
                    frame.linux_dmabuf(*f as u32, w, h);
                }
            }
            frame.buffer_done();
        }
    }
}

impl GlobalDispatch<ZwlrScreencopyManagerV1, ()> for App {
    /// Not for a sandboxed client (YGG-158).
    fn can_view(client: Client, _: &()) -> bool {
        crate::state::privileged(&client)
    }

    fn bind(_: &mut Self, _: &DisplayHandle, _: &Client, resource: New<ZwlrScreencopyManagerV1>, _: &(), init: &mut DataInit<'_, Self>) {
        init.init(resource, ());
    }
}

impl Dispatch<ZwlrScreencopyManagerV1, ()> for App {
    fn request(
        state: &mut Self,
        _: &Client,
        _: &ZwlrScreencopyManagerV1,
        request: zwlr_screencopy_manager_v1::Request,
        _: &(),
        _: &DisplayHandle,
        init: &mut DataInit<'_, Self>,
    ) {
        use zwlr_screencopy_manager_v1::Request as R;
        match request {
            R::CaptureOutput { frame, output, overlay_cursor } => {
                let o = Output::from_resource(&output);
                state.new_frame(init, frame, o, None, overlay_cursor != 0);
            }
            R::CaptureOutputRegion { frame, output, x, y, width, height, overlay_cursor } => {
                let o = Output::from_resource(&output);
                state.new_frame(init, frame, o, Some((x, y, width, height)), overlay_cursor != 0);
            }
            _ => {}
        }
    }
}

impl Dispatch<ZwlrScreencopyFrameV1, FrameData> for App {
    fn request(
        state: &mut Self,
        client: &Client,
        frame: &ZwlrScreencopyFrameV1,
        request: zwlr_screencopy_frame_v1::Request,
        data: &FrameData,
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        use zwlr_screencopy_frame_v1::Request as R;
        let (buffer, with_damage) = match request {
            R::Copy { buffer } => (buffer, false),
            R::CopyWithDamage { buffer } => (buffer, true),
            _ => return,
        };
        {
            let mut used = data.used.lock().unwrap();
            if *used {
                frame.post_error(zwlr_screencopy_frame_v1::Error::AlreadyUsed, "a frame copies once");
                return;
            }
            *used = true;
        }
        let Some(output) = data.output.clone() else {
            frame.failed();
            return;
        };
        let r = data.region;
        let fits = smithay::wayland::shm::with_buffer_contents(&buffer, |_, len, b| {
            matches!(b.format, wl_shm::Format::Xrgb8888 | wl_shm::Format::Argb8888)
                && b.width == r.size.w
                && b.height == r.size.h
                && b.stride >= r.size.w * 4
                && b.offset >= 0
                && (b.offset as usize + b.stride as usize * b.height as usize) <= len
        });
        let whole = output.current_mode().is_some_and(|m| m.size == r.size && r.loc == (0, 0).into());
        let gpu_fits = whole
            && smithay::wayland::dmabuf::get_dmabuf(&buffer).is_ok_and(|d| {
                use smithay::backend::allocator::Buffer;
                state.screencopy.dmabuf.contains(&d.format().code) && (d.width() as i32, d.height() as i32) == (r.size.w, r.size.h)
            });
        if !matches!(fits, Ok(true)) && !gpu_fits {
            frame.post_error(
                zwlr_screencopy_frame_v1::Error::InvalidBuffer,
                "the buffer must be shared memory, XRGB8888, of the size given (or a GPU buffer of a format offered)",
            );
            return;
        }
        state.screencopy.askers.asked(client.id(), output.name(), Instant::now());
        state.screencopy.pending.push(Copy { frame: frame.clone(), buffer, output, region: r, with_damage, cursor: data.cursor });
        state.wake();
    }

    fn destroyed(state: &mut Self, _: ClientId, frame: &ZwlrScreencopyFrameV1, _: &FrameData) {
        state.screencopy.pending.retain(|c| &c.frame != frame);
    }
}

/// Fill a copy from an output's picture (XRGB8888 rows `stride` bytes apart), the pointer painted in when given (its picture and
/// its top-left corner in the output's pixels), and tell the program it is ready.
pub fn fill(
    copy: &Copy,
    picture: &[u8],
    stride: usize,
    pointer: Option<(&crate::pointer::Picture, (i32, i32))>,
    when: std::time::Duration,
) {
    let r = copy.region;
    let done = smithay::wayland::shm::with_buffer_contents_mut(&copy.buffer, |ptr, len, b| {
        let (w, h, dst_stride, offset) = (r.size.w as usize, r.size.h as usize, b.stride as usize, b.offset as usize);
        if offset + dst_stride * h > len {
            return false;
        }
        for row in 0..h {
            let from = (r.loc.y as usize + row) * stride + r.loc.x as usize * 4;
            let Some(src) = picture.get(from..from + w * 4) else { return false };
            // SAFETY: the destination row lies inside the pool (checked above); the program may write to its own memory meanwhile,
            // which only spoils its own picture
            unsafe { std::ptr::copy_nonoverlapping(src.as_ptr(), ptr.add(offset + row * dst_stride), w * 4) };
        }
        if let Some((pic, at)) = pointer {
            // SAFETY: as above, the rows lie inside the pool
            let dst = unsafe { std::slice::from_raw_parts_mut(ptr.add(offset), dst_stride * h) };
            crate::pointer::blend(dst, dst_stride, (w as u32, h as u32), pic, (at.0 - r.loc.x, at.1 - r.loc.y));
        }
        true
    });
    if !matches!(done, Ok(true)) {
        copy.frame.failed();
        return;
    }
    ready(copy, when);
}

/// Tell the program its copy is ready (all of it changed, for copy_with_damage).
pub fn ready(copy: &Copy, when: std::time::Duration) {
    let r = copy.region;
    copy.frame.flags(zwlr_screencopy_frame_v1::Flags::empty());
    if copy.with_damage && copy.frame.version() >= 2 {
        copy.frame.damage(0, 0, r.size.w as u32, r.size.h as u32);
    }
    let secs = when.as_secs();
    copy.frame.ready((secs >> 32) as u32, secs as u32, when.subsec_nanos());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_that_takes_picture_after_picture_records_the_screen() {
        let (start, mut a) = (Instant::now(), Askers::default());
        let at = |s: u64| start + Duration::from_secs(s);
        // a screenshot, and one of another program
        a.asked(1, "DP-1".into(), at(0));
        a.asked(2, "DP-1".into(), at(1));
        assert!(!a.record("DP-1", at(1)));
        // the same program again, and only that screen
        a.asked(1, "DP-1".into(), at(3));
        assert!(a.record("DP-1", at(3)) && a.record("DP-1", at(59)) && !a.record("DP-2", at(3)));
        // no longer once the one before is a minute old; and two screenshots far apart are no recording
        assert!(!a.record("DP-1", at(60)));
        a.asked(1, "DP-1".into(), at(63));
        assert!(!a.record("DP-1", at(63)));
        // one that goes on after the compositor stood still for the driver has never stopped
        a.asked(1, "DP-1".into(), at(83));
        assert!(a.record("DP-1", at(83)));
        // whoever asked long ago is let go
        a.asked(3, "DP-2".into(), at(200));
        assert_eq!(a.0.len(), 1);
    }
}

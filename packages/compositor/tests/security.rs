//! Sandboxed clients (YGG-158): a sandbox (Flatpak, Limbo) makes a socket of its own through wp_security_context_v1, and a
//! client that comes in through it sees none of the privileged globals and cannot bind one by its number; the ordinary
//! socket's clients see them all, and the sandboxed one still gets what a window needs.
mod common;

use std::os::fd::AsFd;
use std::os::unix::net::{UnixListener, UnixStream};

use common::*;
use wayland_client::globals::{registry_queue_init, GlobalListContents};
use wayland_client::protocol::wl_registry::{self, WlRegistry};
use wayland_client::{Connection, Dispatch, QueueHandle};
use wayland_protocols::wp::security_context::v1::client::wp_security_context_manager_v1::WpSecurityContextManagerV1;
use wayland_protocols::wp::security_context::v1::client::wp_security_context_v1::WpSecurityContextV1;
use wayland_protocols_wlr::screencopy::v1::client::zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1;

/// What a sandboxed client must not see: screen capture, the window list, workspace, output, power and colour control,
/// layers over other windows, the lock, making a sandbox of its own, typing as a keyboard (YGG-159), and the clipboard while
/// another program has the keyboard (YGG-719).
const PRIVILEGED: [&str; 14] = [
    "zwlr_screencopy_manager_v1",
    "ext_output_image_capture_source_manager_v1",
    "ext_foreign_toplevel_image_capture_source_manager_v1",
    "ext_image_copy_capture_manager_v1",
    "zwlr_foreign_toplevel_manager_v1",
    "ext_workspace_manager_v1",
    "zwlr_output_manager_v1",
    "zwlr_output_power_manager_v1",
    "hyprland_ctm_control_manager_v1",
    "zwlr_layer_shell_v1",
    "ext_session_lock_manager_v1",
    "wp_security_context_manager_v1",
    "zwp_virtual_keyboard_manager_v1",
    "ext_data_control_manager_v1",
];

/// What a window needs, sandboxed or not.
// with the timing protocols a game or a video player in a sandbox (Flatpak) needs (YGG-154), and tearing control (YGG-157)
const ORDINARY: [&str; 8] = [
    "wl_compositor",
    "wl_shm",
    "xdg_wm_base",
    "wl_seat",
    "wp_presentation",
    "wp_fifo_manager_v1",
    "wp_commit_timing_manager_v1",
    "wp_tearing_control_manager_v1",
];

struct Plain;

impl Dispatch<WlRegistry, GlobalListContents> for Plain {
    fn event(_: &mut Self, _: &WlRegistry, _: wl_registry::Event, _: &GlobalListContents, _: &Connection, _: &QueueHandle<Self>) {}
}
impl Dispatch<WpSecurityContextManagerV1, ()> for Plain {
    fn event(
        _: &mut Self,
        _: &WpSecurityContextManagerV1,
        _: <WpSecurityContextManagerV1 as wayland_client::Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}
impl Dispatch<WpSecurityContextV1, ()> for Plain {
    fn event(
        _: &mut Self,
        _: &WpSecurityContextV1,
        _: <WpSecurityContextV1 as wayland_client::Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}
impl Dispatch<ZwlrScreencopyManagerV1, ()> for Plain {
    fn event(
        _: &mut Self,
        _: &ZwlrScreencopyManagerV1,
        _: <ZwlrScreencopyManagerV1 as wayland_client::Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}
impl Dispatch<WlRegistry, ()> for Plain {
    fn event(_: &mut Self, _: &WlRegistry, _: wl_registry::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}

/// The globals a connection on `stream` is offered: (name, interface).
fn offered(stream: UnixStream) -> (Connection, wayland_client::globals::GlobalList, wayland_client::EventQueue<Plain>, Vec<(u32, String)>) {
    let conn = Connection::from_socket(stream).unwrap();
    let (globals, queue) = registry_queue_init::<Plain>(&conn).unwrap();
    let list = globals.contents().clone_list().into_iter().map(|g| (g.name, g.interface)).collect();
    (conn, globals, queue, list)
}

fn has(list: &[(u32, String)], iface: &str) -> bool {
    list.iter().any(|(_, i)| i == iface)
}

#[test]
fn a_sandboxed_client_sees_no_privileged_global_and_cannot_bind_one() {
    let _l = limit(60, "security context");
    let comp = Compositor::start(&["--size", "1280x720"]);

    // the ordinary socket: everything, the security-context manager among it
    let (_conn, globals, mut queue, list) = offered(UnixStream::connect(&comp.wayland).unwrap());
    for g in PRIVILEGED.iter().chain(ORDINARY.iter()) {
        assert!(has(&list, g), "the ordinary socket offers {g}: {list:?}");
    }
    let qh = queue.handle();

    // the sandbox's own socket, made the way Flatpak and Limbo make it: a listening socket, and a pipe whose other end
    // the sandbox keeps (the compositor stops listening when it is closed)
    let path = comp.dir.join("sandbox.sock");
    let listener = UnixListener::bind(&path).unwrap();
    let (close_read, close_write) = std::io::pipe().unwrap();
    let mgr: WpSecurityContextManagerV1 = globals.bind(&qh, 1..=1, ()).unwrap();
    let ctx = mgr.create_listener(listener.as_fd(), close_read.as_fd(), &qh, ());
    ctx.set_sandbox_engine("org.example.sandbox".into());
    ctx.set_app_id("org.example.App".into());
    ctx.set_instance_id("1".into());
    ctx.commit();
    queue.roundtrip(&mut Plain).unwrap();

    let (sconn, _sglobals, mut squeue, slist) = offered(UnixStream::connect(&path).unwrap());
    for g in PRIVILEGED {
        assert!(!has(&slist, g), "a sandboxed client is not offered {g}: {slist:?}");
    }
    for g in ORDINARY {
        assert!(has(&slist, g), "a sandboxed client still gets {g}: {slist:?}");
    }

    // binding a privileged global by the number the ordinary socket gave: the ordinary client may, the sandboxed one is
    // refused (its connection is ended)
    let (screencopy, _) = list.iter().find(|(_, i)| i == "zwlr_screencopy_manager_v1").unwrap();
    let _: ZwlrScreencopyManagerV1 = globals.registry().bind(*screencopy, 1, &qh, ());
    queue.roundtrip(&mut Plain).expect("the ordinary client binds screencopy");
    let sqh = squeue.handle();
    let reg: WlRegistry = sconn.display().get_registry(&sqh, ());
    let _: ZwlrScreencopyManagerV1 = reg.bind(*screencopy, 1, &sqh, ());
    assert!(squeue.roundtrip(&mut Plain).is_err(), "the sandboxed client's bind is refused");

    // the ordinary socket's clients are not affected
    let (_c2, _g2, _q2, again) = offered(UnixStream::connect(&comp.wayland).unwrap());
    assert!(has(&again, "zwlr_screencopy_manager_v1"));
    drop(close_write);
}

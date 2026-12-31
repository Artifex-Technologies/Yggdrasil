//! A program behind a socket that Limbo made for a guest.

use std::os::fd::AsFd;
use std::os::unix::net::UnixListener;

use super::*;
use wayland_client::globals::{registry_queue_init, GlobalListContents};
use wayland_client::protocol::wl_registry::{self, WlRegistry};
use wayland_protocols::wp::security_context::v1::client::wp_security_context_manager_v1::WpSecurityContextManagerV1;
use wayland_protocols::wp::security_context::v1::client::wp_security_context_v1::WpSecurityContextV1;

struct Plain;

impl Dispatch<WlRegistry, GlobalListContents> for Plain {
    fn event(_: &mut Self, _: &WlRegistry, _: wl_registry::Event, _: &GlobalListContents, _: &Connection, _: &QueueHandle<Self>) {}
}
macro_rules! says_nothing {
    ($($t:ty),*) => {$(impl Dispatch<$t, ()> for Plain {
        fn event(_: &mut Self, _: &$t, _: <$t as wayland_client::Proxy>::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
    })*};
}
says_nothing!(WpSecurityContextManagerV1, WpSecurityContextV1);

/// A program behind a socket made as Limbo makes it for a guest; it lives as long as what comes with it.
pub fn guest(comp: &Compositor, app_id: &str) -> (Client, std::io::PipeWriter) {
    let path = comp.dir.join(format!("{}.sock", app_id.replace('/', "-")));
    let listener = UnixListener::bind(&path).unwrap();
    let (close_read, close_write) = std::io::pipe().unwrap();
    let conn = Connection::from_socket(std::os::unix::net::UnixStream::connect(&comp.wayland).unwrap()).unwrap();
    let (globals, mut queue) = registry_queue_init::<Plain>(&conn).unwrap();
    let qh = queue.handle();
    let mgr: WpSecurityContextManagerV1 = globals.bind(&qh, 1..=1, ()).unwrap();
    let ctx = mgr.create_listener(listener.as_fd(), close_read.as_fd(), &qh, ());
    ctx.set_sandbox_engine("io.github.artifex_technologies.limbo".into());
    ctx.set_app_id(app_id.into());
    ctx.set_instance_id("1".into());
    ctx.commit();
    queue.roundtrip(&mut Plain).unwrap();
    (Client::connect(&path), close_write)
}

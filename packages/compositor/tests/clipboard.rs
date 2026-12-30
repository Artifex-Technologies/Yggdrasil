//! The clipboard for tools without a window (ext-data-control-v1, YGG-719): the clipboard history sees what is copied, and a tool
//! puts something there, whichever program has the keyboard. With a small tool of the test's own, and with the real wl-copy and
//! wl-paste (wl-clipboard) that the clipboard history, the screenshots and the color picker use, where they are installed.

mod common;

use std::io::{BufRead, BufReader, Read, Write};
use std::os::fd::AsFd;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{channel, Receiver as Lines};
use std::time::{Duration, Instant};

use common::dnd::*;
use common::*;
use wayland_client::globals::{registry_queue_init, GlobalListContents};
use wayland_client::protocol::wl_data_device::WlDataDevice;
use wayland_client::protocol::wl_data_device_manager::WlDataDeviceManager;
use wayland_client::protocol::wl_data_source::WlDataSource;
use wayland_client::protocol::wl_registry::{self, WlRegistry};
use wayland_client::protocol::wl_seat::{self, WlSeat};
use wayland_client::{event_created_child, Connection, Dispatch, EventQueue, Proxy, QueueHandle};
use wayland_protocols::ext::data_control::v1::client::ext_data_control_device_v1::{self, ExtDataControlDeviceV1};
use wayland_protocols::ext::data_control::v1::client::ext_data_control_manager_v1::{self, ExtDataControlManagerV1};
use wayland_protocols::ext::data_control::v1::client::ext_data_control_offer_v1::{self, ExtDataControlOfferV1};
use wayland_protocols::ext::data_control::v1::client::ext_data_control_source_v1::{self, ExtDataControlSourceV1};

const TOOLS: &[u8] = b"put there by a tool";

/// What the tool was told.
#[derive(Default)]
struct Told {
    types: Vec<String>,
    selection: Option<ExtDataControlOfferV1>,
}

impl Dispatch<WlRegistry, GlobalListContents> for Told {
    fn event(_: &mut Self, _: &WlRegistry, _: wl_registry::Event, _: &GlobalListContents, _: &Connection, _: &QueueHandle<Self>) {}
}
impl Dispatch<WlSeat, ()> for Told {
    fn event(_: &mut Self, _: &WlSeat, _: wl_seat::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}
impl Dispatch<ExtDataControlManagerV1, ()> for Told {
    fn event(
        _: &mut Self,
        _: &ExtDataControlManagerV1,
        _: ext_data_control_manager_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}
impl Dispatch<ExtDataControlDeviceV1, ()> for Told {
    fn event(
        told: &mut Self,
        _: &ExtDataControlDeviceV1,
        event: ext_data_control_device_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            ext_data_control_device_v1::Event::DataOffer { .. } => told.types.clear(),
            ext_data_control_device_v1::Event::Selection { id } => told.selection = id,
            _ => {}
        }
    }

    event_created_child!(Told, ExtDataControlDeviceV1, [
        ext_data_control_device_v1::EVT_DATA_OFFER_OPCODE => (ExtDataControlOfferV1, ()),
    ]);
}
impl Dispatch<ExtDataControlOfferV1, ()> for Told {
    fn event(
        told: &mut Self,
        _: &ExtDataControlOfferV1,
        event: ext_data_control_offer_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let ext_data_control_offer_v1::Event::Offer { mime_type } = event {
            told.types.push(mime_type);
        }
    }
}
impl Dispatch<ExtDataControlSourceV1, ()> for Told {
    fn event(
        _: &mut Self,
        _: &ExtDataControlSourceV1,
        event: ext_data_control_source_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let ext_data_control_source_v1::Event::Send { fd, .. } = event {
            let _ = std::fs::File::from(fd).write_all(TOOLS);
        }
    }
}

/// A tool without a window.
struct Tool {
    told: Told,
    queue: EventQueue<Told>,
    manager: ExtDataControlManagerV1,
    device: ExtDataControlDeviceV1,
}

impl Tool {
    fn new(socket: &Path) -> Tool {
        let conn = Connection::from_socket(UnixStream::connect(socket).unwrap()).unwrap();
        let (globals, queue) = registry_queue_init::<Told>(&conn).unwrap();
        let qh = queue.handle();
        let seat: WlSeat = globals.bind(&qh, 1..=1, ()).unwrap();
        let manager: ExtDataControlManagerV1 = globals.bind(&qh, 1..=1, ()).expect("ext_data_control_manager_v1");
        let device = manager.get_data_device(&seat, &qh, ());
        Tool { told: Told::default(), queue, manager, device }
    }

    fn until(&mut self, what: &str, done: impl Fn(&Told) -> bool) {
        let start = Instant::now();
        while !done(&self.told) {
            self.queue.roundtrip(&mut self.told).unwrap();
            assert!(start.elapsed() < Duration::from_secs(5), "{what}: {:?}", self.told.types);
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

/// A program with a window and the keyboard.
fn program(comp: &Compositor) -> (Client, WlDataDevice) {
    let mut c = comp.connect();
    let _ = c.input();
    let w = c.window("test.clipboard", "Clipboard");
    c.draw(&w, (300, 200), 0xff0000ff);
    c.until("the keyboard on the program", |st| st.kb_focus == Some(w.surface.id()));
    let device = data_device(&mut c);
    (c, device)
}

fn copies(c: &mut Client, device: &WlDataDevice) {
    let m: WlDataDeviceManager = c.globals.bind(&c.qh, 3..=3, ()).unwrap();
    let source: WlDataSource = m.create_data_source(&c.qh, Dragged);
    source.offer(MIME.into());
    device.set_selection(Some(&source), 0);
    c.roundtrip();
}

#[test]
fn a_tool_without_a_window_sees_what_is_copied_and_can_copy() {
    let _l = limit(60, "a tool and the clipboard");
    let comp = Compositor::start(&["--size", "1000x600"]);
    let mut tool = Tool::new(&comp.wayland);
    let (mut c, device) = program(&comp);

    copies(&mut c, &device);
    tool.until("the tool is told of the copy", |t| t.selection.is_some() && t.types.iter().any(|m| m == MIME));
    let (mut read, write) = std::io::pipe().unwrap();
    tool.told.selection.as_ref().unwrap().receive(MIME.into(), write.as_fd());
    drop(write);
    tool.queue.roundtrip(&mut tool.told).unwrap();
    c.roundtrip();
    let mut got = vec![];
    read.read_to_end(&mut got).unwrap();
    assert_eq!(got, WORDS);

    // the other way: the program with the keyboard is offered what the tool copied
    log(|l| (l.mimes.clear(), l.clipboard = None));
    let source = tool.manager.create_data_source(&tool.queue.handle(), ());
    source.offer("text/x-tool".into());
    tool.device.set_selection(Some(&source));
    tool.queue.roundtrip(&mut tool.told).unwrap();
    until(&mut [&mut c], "the program is offered it", |l| l.clipboard.is_some() && l.mimes.iter().any(|m| m == "text/x-tool"));
    let (mut read, write) = std::io::pipe().unwrap();
    log(|l| l.clipboard.clone()).unwrap().receive("text/x-tool".into(), write.as_fd());
    drop(write);
    c.roundtrip();
    tool.queue.roundtrip(&mut tool.told).unwrap();
    let mut got = vec![];
    read.read_to_end(&mut got).unwrap();
    assert_eq!(got, TOOLS);
}

/// Ended with the test.
struct Runs(Child);
impl Drop for Runs {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn wl(comp: &Compositor, program: &str) -> Command {
    let mut c = Command::new(program);
    c.env("XDG_RUNTIME_DIR", comp.wayland.parent().unwrap())
        .env("WAYLAND_DISPLAY", comp.wayland.file_name().unwrap())
        .env_remove("DISPLAY");
    c
}

fn next(lines: &Lines<String>, what: &str) -> String {
    lines.recv_timeout(Duration::from_secs(10)).unwrap_or_else(|e| panic!("{what}: {e}"))
}

#[test]
fn wl_paste_watches_and_wl_copy_copies() {
    if !["/usr/bin/wl-paste", "/usr/bin/wl-copy"].iter().all(|p| Path::new(p).exists()) {
        eprintln!("skipped: wl-clipboard is not installed");
        return;
    }
    let _l = limit(60, "wl-paste and wl-copy");
    let comp = Compositor::start(&["--size", "1000x600"]);
    let (mut c, device) = program(&comp);
    // as the clipboard history does it: a line for every copy
    let mut watch = wl(&comp, "/usr/bin/wl-paste");
    watch.args(["--watch", "sh", "-c", "cat; echo"]).stdin(Stdio::null()).stdout(Stdio::piped());
    let mut watch = Runs(watch.spawn().unwrap());
    let (tx, lines) = channel();
    let out = BufReader::new(watch.0.stdout.take().unwrap());
    std::thread::spawn(move || out.lines().map_while(Result::ok).for_each(|l| drop(tx.send(l))));

    let mut copy = wl(&comp, "/usr/bin/wl-copy");
    let mut copy = Runs(copy.args(["--foreground", "from wl-copy"]).stdin(Stdio::null()).spawn().unwrap());
    // (an empty clipboard may be told of first)
    let mut line = next(&lines, "the copy of wl-copy");
    while line.is_empty() {
        line = next(&lines, "the copy of wl-copy");
    }
    assert_eq!(line, "from wl-copy");
    assert_eq!(comp.window("test.clipboard").map(|w| w.app_id).as_deref(), Some("test.clipboard"));

    copies(&mut c, &device);
    let start = Instant::now();
    let line = loop {
        // the program answers for what it copied
        c.roundtrip();
        if let Ok(l) = lines.try_recv() {
            break l;
        }
        assert!(start.elapsed() < Duration::from_secs(10), "the program's copy did not come to wl-paste");
        std::thread::sleep(Duration::from_millis(10));
    };
    assert_eq!(line.as_bytes(), WORDS);
    assert!(copy.0.wait().is_ok_and(|s| s.success()), "wl-copy ends once something else is copied");
    assert!(matches!(watch.0.try_wait(), Ok(None)), "wl-paste goes on");
}

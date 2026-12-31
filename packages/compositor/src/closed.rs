//! The clipboard of a throwaway guest (YGG-770, for Limbo's LIM-73): there is none. What such a guest's programs copy or drag
//! reaches nobody, and they are not told what others copy, or drag over their windows.
//!
//! GTK gives a program no mouse and no keyboard on a compositor without `wl_data_device_manager`, so these programs get one, and
//! it does nothing (`Closed`). All others get Smithay's. The primary selection's global they do not see, and those that read the
//! clipboard without a window no sandboxed program does (`state::privileged`).
//!
//! `yggdrasil_closed_selection_v1` is the sign that all this is so: only these programs see it, and Limbo looks for it before it
//! shows such a guest's windows.

use smithay::wayland::selection::data_device::DataDeviceState;
use smithay::wayland::{Dispatch2, GlobalData, GlobalDispatch2};
use wayland_server::protocol::wl_data_device::{self, WlDataDevice};
use wayland_server::protocol::wl_data_device_manager::{self, WlDataDeviceManager};
use wayland_server::protocol::wl_data_source::{self, WlDataSource};
use wayland_server::{Client, DataInit, DisplayHandle, New};

use crate::guests::closed;
use crate::state::App;

#[allow(dead_code, non_camel_case_types, non_upper_case_globals, non_snake_case, unused_imports, missing_docs, clippy::all)]
mod proto {
    use wayland_server;
    use wayland_server::protocol::*;
    pub mod __interfaces {
        use wayland_server::protocol::__interfaces::*;
        wayland_scanner::generate_interfaces!("protocols/yggdrasil-closed-selection-v1.xml");
    }
    use self::__interfaces::*;
    wayland_scanner::generate_server_code!("protocols/yggdrasil-closed-selection-v1.xml");
}
use proto::yggdrasil_closed_selection_v1::{self, YggdrasilClosedSelectionV1};

/// Smithay's clipboard and drags, with a global that asks who binds it in place of Smithay's own, and the sign.
pub fn data_devices(dh: &DisplayHandle) -> DataDeviceState {
    let state = DataDeviceState::new::<App>(dh);
    dh.remove_global::<App>(state.global());
    dh.create_global::<App, WlDataDeviceManager, _>(3, ByClient);
    dh.create_global::<App, YggdrasilClosedSelectionV1, _>(1, Closed);
    state
}

/// The clipboard's global: what a program gets of it depends on the program.
struct ByClient;

impl GlobalDispatch2<WlDataDeviceManager, App> for ByClient {
    fn bind(&self, _: &mut App, _: &DisplayHandle, client: &Client, new: New<WlDataDeviceManager>, init: &mut DataInit<'_, App>) {
        if closed(client) {
            init.init(new, Closed);
        } else {
            init.init(new, GlobalData);
        }
    }
}

/// What a throwaway guest's program holds of the clipboard. Smithay knows nothing of it.
struct Closed;

impl GlobalDispatch2<YggdrasilClosedSelectionV1, App> for Closed {
    fn can_view(&self, client: &Client) -> bool {
        closed(client)
    }

    fn bind(&self, _: &mut App, _: &DisplayHandle, _: &Client, new: New<YggdrasilClosedSelectionV1>, init: &mut DataInit<'_, App>) {
        init.init(new, Closed);
    }
}

impl Dispatch2<YggdrasilClosedSelectionV1, App> for Closed {
    fn request(
        &self,
        _: &mut App,
        _: &Client,
        _: &YggdrasilClosedSelectionV1,
        _: yggdrasil_closed_selection_v1::Request,
        _: &DisplayHandle,
        _: &mut DataInit<'_, App>,
    ) {
    }
}

impl Dispatch2<WlDataDeviceManager, App> for Closed {
    fn request(
        &self,
        _: &mut App,
        _: &Client,
        _: &WlDataDeviceManager,
        request: wl_data_device_manager::Request,
        _: &DisplayHandle,
        init: &mut DataInit<'_, App>,
    ) {
        match request {
            wl_data_device_manager::Request::CreateDataSource { id } => {
                init.init(id, Closed);
            }
            wl_data_device_manager::Request::GetDataDevice { id, .. } => {
                init.init(id, Closed);
            }
            _ => {}
        }
    }
}

impl Dispatch2<WlDataSource, App> for Closed {
    fn request(&self, _: &mut App, _: &Client, _: &WlDataSource, _: wl_data_source::Request, _: &DisplayHandle, _: &mut DataInit<'_, App>) {
    }
}

impl Dispatch2<WlDataDevice, App> for Closed {
    /// A drag ends at once. What is copied is not said to be gone: the program can then still paste it itself.
    fn request(
        &self,
        _: &mut App,
        _: &Client,
        _: &WlDataDevice,
        request: wl_data_device::Request,
        _: &DisplayHandle,
        _: &mut DataInit<'_, App>,
    ) {
        if let wl_data_device::Request::StartDrag { source: Some(source), .. } = request {
            source.cancelled();
        }
    }
}

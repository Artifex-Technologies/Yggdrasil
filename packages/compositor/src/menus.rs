//! A program's menus end when something else is pressed or takes the keyboard (YGG-712). A program asks for it as it opens one
//! (xdg_popup.grab) and waits to be told (popup_done): GTK's menus stay open for good without it.
//!
//! The rest of a grab the toolkits do themselves: presses on the program's own windows go to it as always, and it closes its menu or
//! not; the keys go to its window, which hands them to the menu. A press elsewhere closes the menu and still does what it does there,
//! as on Windows.

use smithay::desktop::{find_popup_root_surface, PopupKind};
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::reexports::wayland_server::Resource;
use smithay::utils::{Logical, Point};
use smithay::wayland::shell::xdg::PopupSurface;

use crate::state::App;

impl App {
    pub fn menu_opened(&mut self, menu: PopupSurface) {
        // nothing opens under the lock, and only one program's menus are open at a time
        if self.locked {
            return menu.send_popup_done();
        }
        if self.menus.iter().any(|m| !m.wl_surface().id().same_client_as(&menu.wl_surface().id())) {
            self.close_menus();
        }
        self.menus.push(menu);
    }

    /// Something was pressed at `pos`. The on-screen keyboard closes no menu: it types into one that has a field.
    pub fn menus_see_press(&mut self, pos: Point<f64, Logical>) {
        self.menus.retain(PopupSurface::alive);
        let Some(menu) = self.menus.first() else { return };
        let on = self.target_under(pos).map(|(f, _)| f.surface().clone());
        let own = on.as_ref().is_some_and(|s| s.id().same_client_as(&menu.wl_surface().id()));
        let types = on.and_then(|s| s.client()).is_some_and(|c| self.vkeys.clients.iter().any(|(_, k)| *k == c.id()));
        if !own && !types {
            self.close_menus();
        }
    }

    /// The keyboard went to `to`: another window came up, the switcher opened, the desktop changed, the session was locked.
    pub fn menus_see_keyboard(&mut self, to: Option<&WlSurface>) {
        self.menus.retain(PopupSurface::alive);
        let Some(menu) = self.menus.first() else { return };
        if find_popup_root_surface(&PopupKind::Xdg(menu.clone())).ok().as_ref() != to {
            self.close_menus();
        }
    }

    /// The last one opened first, as the protocol wants it.
    fn close_menus(&mut self) {
        for menu in self.menus.drain(..).rev().filter(PopupSurface::alive) {
            menu.send_popup_done();
        }
    }
}

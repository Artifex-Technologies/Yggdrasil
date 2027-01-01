//! The compositor for the panel, through yggdrasil-wm (packages/wm): the bar's desktops, the focused screen, and the program
//! behind a window. The dock's minimize and activate are wlr-foreign-toplevel's (shell.rs). All of it waits for the compositor: it is
//! asked through `State::asks` (asks.rs), not on the thread that draws.

use std::time::Instant;

use yggdrasil_wm::{Desk, Window};

/// The screen that has the focus: its name.
pub fn focused_monitor() -> Option<String> {
    Desk::detect()?.focused_screen().map(|s| s.name)
}

/// Since when this screen shows the desktop: just now, while it is dark or something covers it, or when no answer came
/// (`Desk::shown_for`). None: the compositor cannot tell.
pub fn shown_since(screen: &str) -> Option<Instant> {
    let shown = Desk::detect()?.shown_for(screen)?;
    Instant::now().checked_sub(shown)
}

/// Whether the window in front at `place` (logical pixels in the space of all screens) is full screen. None: the compositor cannot
/// be asked.
pub fn full_screen_at(place: (i32, i32)) -> Option<bool> {
    let d = Desk::detect()?;
    Some(full_in_front(&d.try_windows()?, d.desktops().current(), place))
}

/// Of `windows`, listed from the back to the front, with desktop `shown` on the screens: is the one in front at `place` full screen?
fn full_in_front(windows: &[Window], shown: Option<i64>, (x, y): (i32, i32)) -> bool {
    let there = |w: &&Window| {
        let (Some(at), Some(size)) = (w.at, w.size) else { return false };
        let (right, down) = (x as f64 - at.0, y as f64 - at.1);
        !w.minimized && w.workspace == shown && (0.0..size.0).contains(&right) && (0.0..size.1).contains(&down)
    };
    windows.iter().rfind(there).is_some_and(|w| w.fullscreen)
}

/// The Steam game number of the program behind a window with this app id (from the compositor's window list, which has the
/// program's process id), for a window no desktop entry matches; see `apps::steam_game_in`.
pub fn steam_game_of(app_id: &str) -> Option<String> {
    let pid = Desk::detect()?.windows().into_iter().find(|w| w.class.eq_ignore_ascii_case(app_id))?.pid?;
    crate::apps::steam_game_in(&std::fs::read(format!("/proc/{pid}/environ")).ok()?)
}

/// Shows desktop `id`.
pub fn show_desktop(id: &str) {
    if let Some(d) = Desk::detect() {
        d.show_desktop(id);
    }
}

/// Shows the desktop at this place.
pub fn show_desktop_at(i: usize) {
    if let Some(d) = Desk::detect() {
        d.desktops().ids.get(i).iter().for_each(|id| d.show_desktop(&id.to_string()));
    }
}

/// Shows a new desktop after the last one there is now.
pub fn new_desktop() {
    let Some(d) = Desk::detect() else { return };
    let last = d.desktops().ids.into_iter().max().unwrap_or(0);
    if last < d.max_desktops().min(crate::status::MAX_DESKTOPS) as i64 {
        d.show_desktop(&(last + 1).to_string());
    }
}

/// Removes desktop `id` the way the bar always did: its windows move to the desktop before it (the one after, for the first),
/// and the emptied workspace goes away by itself once it is not shown.
pub fn remove_desktop(id: &str, desktops: &[crate::status::Desktop]) {
    let Some(i) = desktops.iter().position(|d| d.id == id) else { return };
    let to = if i > 0 {
        desktops[i - 1].id.clone()
    } else if desktops.len() > 1 {
        desktops[1].id.clone()
    } else {
        return;
    };
    let Some(d) = Desk::detect() else { return };
    for w in windows_on(&d.windows(), id) {
        d.send_to_desktop(&w, &to);
    }
    d.show_desktop(&to);
}

fn windows_on(windows: &[Window], id: &str) -> Vec<String> {
    let id: i64 = id.parse().unwrap_or(0);
    windows.iter().filter(|w| w.workspace == Some(id)).map(|w| w.id.clone()).collect()
}

#[cfg(test)]
mod tests {
    use yggdrasil_wm::own::parse_client;

    #[test]
    fn the_window_in_front_at_a_place_decides_whether_it_is_full_screen() {
        let film = "1\tfilm\t\t0,0\t1600x900\t1\tfloating,fullscreen\tA\t0";
        let mail = "2\tmail\t\t100,100\t800x600\t1\tactive,floating\tA\t0";
        let other_screen = "3\tmail\t\t1700,100\t800x600\t1\tactive,floating\tB\t0";
        let corner = (1400, 750);
        let at = |lines: &[&str], shown: i64, place| {
            let windows: Vec<_> = lines.iter().map(|l| parse_client(l).expect(l)).collect();
            super::full_in_front(&windows, Some(shown), place)
        };
        assert!(at(&[film], 1, corner));
        assert!(at(&[film, other_screen], 1, corner), "the keyboard is on the other screen");
        assert!(!at(&[film], 1, (1700, 750)), "that is the other screen");
        assert!(at(&[film, mail], 1, corner), "the window in front does not reach there");
        assert!(!at(&[film, mail], 1, (400, 400)), "it does here");
        assert!(at(&[mail, film], 1, (400, 400)), "behind the film");
        assert!(!at(&[film], 2, corner), "on another desktop");
        assert!(!at(&[&film.replace("fullscreen", "fullscreen,minimized")], 1, corner));
        assert!(!at(&[&film.replace(",fullscreen", "")], 1, corner), "the film ended");
        assert!(!at(&[], 1, corner));
    }

    #[test]
    fn the_windows_of_a_desktop_are_found() {
        // the compositor's `clients` lines: id, app id, title, place, size, workspace, states, output, process id
        let c: Vec<yggdrasil_wm::Window> = [("11", 2), ("12", 1), ("13", 2)]
            .iter()
            .filter_map(|(id, ws)| parse_client(&format!("{id}\ta\t\t0,0\t800x600\t{ws}\tfloating\tDP-1\t0")))
            .collect();
        assert_eq!(super::windows_on(&c, "2"), ["11", "13"]);
    }
}

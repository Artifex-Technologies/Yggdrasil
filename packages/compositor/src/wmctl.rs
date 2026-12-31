//! The desktop commands of the control socket: what Yggdrasil's own tools ask of the compositor and tell it to do, through the
//! library `yggdrasil-wm` (packages/wm), which speaks these commands.
//! Unlike the test commands of headless.rs (input made inside the compositor, screenshots, output sizes, quit), none of them
//! makes input or reaches outside the compositor: they read the windows, the workspaces and the screens, and move, close,
//! minimize, maximize, place and activate windows, which any program can already ask for its own windows (xdg-shell) or the
//! panel for every window (wlr-foreign-toplevel).
//!
//!   clients                     one line per window: id, app id, title, place, size, workspace (1-based), states, output,
//!                               process id (0: not known) (tab separated; states as `windows`, comma separated)
//!   active                      the window with the keyboard, as a `clients` line (no line when none has it)
//!   workspaces                  one line per workspace: number (1-based), how many windows it holds, "shown" or "-"
//!   workspace N                 show workspace N
//!   watch                       keep the connection: a line "desktops" now and each time the workspaces change (the one shown,
//!                               how many windows each holds); nothing while they do not (served by the socket's loop)
//!   activate ID                 bring a window forward (from minimized or another workspace too) and give it the keyboard
//!   close ID                    ask a window to close
//!   minimize ID
//!   maximize ID on|off|toggle
//!   send ID N                   move a window to workspace N
//!   place ID X Y W H            a plain floating window at X,Y (logical, in the space of all outputs), W x H
//!   finger-move ID              the window follows the finger down on it until it lifts, as when its program asks for a move with
//!                               that finger (xdg_toplevel.move): for our own programs, whose toolkit asks with the pointer's
//!                               press only; refused when no finger is down on it, or it is full screen (YGG-500)
//!   cursor                      where the pointer is: X Y
//!   screens                     one line per output: name, place, mode size (pixels), scale, the strips panels reserve
//!                               (left, top, right, bottom) and "focused" or "-" (tab separated)
//!   screens all                 every screen, switched-off ones too (Settings > Displays), as `screens` and then the refresh
//!                               rate (Hz), the modes it offers (comma separated, each as 2560x1440@59.95Hz)
//!                               and "on" or "off", then the monitor's maker and model (Settings > Displays' main display)
//!   pointer-timeout [SECONDS]   how long the pointer may rest before it is hidden (0: never); with a number, set it
//!   zoom [FACTOR]               the magnifier: the screen under the pointer drawn FACTOR times larger about it (1: off, up to
//!                               8, as yggdrasil-zoom steps it); with a number, set it
//!   modifiers                   the modifier keys held now: super, ctrl, alt, shift (one line, space separated)
//!   layers                      one line per panel or background: output, namespace, layer, place, size and what it asks of
//!                               the keyboard: none, exclusive or on-demand (tab separated)
//!   binds                       one line per shortcut: modifier mask (Shift 1, Ctrl 4, Alt 8, Super 64), key, what it does,
//!                               its kind (release, repeat, locked, comma separated; - for none); the mouse's two last
//!   shortcuts                   the same as Settings changes them: keys and action as shortcuts.conf has them, what it does, its
//!                               kind, and where it comes from (shortcuts.rs `listed_all`); without the mouse's
//!   key-names N...              one line per key (the kernel's number): it and what it types on the layout in use ("A"), or its
//!                               symbol's name
//!   reload                      read the config files again when they changed: workspaces.conf, shortcuts.conf, opaque.conf,
//!                               the look's, the tiling screens, Settings > Displays' monitors.lua, Settings > Peripherals'
//!                               input.conf and the system's keyboard
//!   paste ctrl|ctrl+shift       press Ctrl+V (or Ctrl+Shift+V, a terminal's) in the window with the keyboard: the clipboard's
//!                               paste; refused while the screen is locked
//!   cursor-theme [NAME SIZE]    the pointer's theme and size (ygg-theme cursor); the pointer is drawn with it from now on
//!   keyboard [LAYOUT [VARIANT]] the keyboard layout from now on (xkb names); without one, the one in use
//!   devices                     the mice and keyboards: name and "pointer" or "keyboard" (tab separated); headless the virtual
//!                               ones the control socket moves (Settings > Peripherals offers settings per mouse by these names)
//!   pointer-held                what a game's constraint does to the pointer now: locked, confined or free (constraints.rs)
//!   locker                      the session's lock and its lock screen: unlocked, missing (locked, and no lock screen is
//!                               there to unlock it), waiting (a lock screen asked for the lock, and not every screen has
//!                               shown it yet) or locked (state/lock.rs); yggdrasil-idle starts a lock screen by it
//!   ctm                         each screen's colour matrix (Night Light, ctm.rs): its name and nine numbers, row by row
//!   ctm set M0 .. M8 | clear    the desktop's tint for every screen, those plugged in later too (Night Light; YGG-219)
//!   transform [NAME N]          a screen's turn (wl_output's numbers: 0 upright, 1 to 3 turned 90° counter-clockwise each
//!                               step, 4 to 7 mirrored); without them each screen's name and turn (tab separated)
//!   mounted                     each built-in panel mounted turned in its case (a tablet's, a handheld's: its connector's
//!                               "panel orientation") and that turn (tab separated); none headless
//!   copies                      each screen that shows a copy of another, and that one (tab separated); `screens all` has the
//!                               copy as off, since it is no part of the desktop
//!   varies                      the screens that can vary their refresh rate; none headless
//!   exit                        end the session (yggdrasil-logout, once every window has closed)
//! ID is a number from `clients`, or `active` for the window with the keyboard.

use smithay::desktop::Window;
use smithay::reexports::wayland_protocols::xdg::shell::server::xdg_toplevel;
use smithay::utils::Rectangle;

use crate::state::{self, App, WORKSPACES};

/// A window's number for the control socket: given the first time it is asked for, kept as long as the window lives, never
/// given twice.
struct WinId(u64);

pub fn window_id(w: &Window) -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    w.user_data().insert_if_missing(|| WinId(NEXT.fetch_add(1, Ordering::Relaxed)));
    w.user_data().get::<WinId>().map(|i| i.0).unwrap_or(0)
}

/// Text that goes into a tab-separated line: no tabs, line breaks or other control characters (a window's title is the
/// program's to choose, and must not be able to add a line or a field to the answer).
pub fn field(s: &str) -> String {
    s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect()
}

/// A desktop command, or None when `words` is not one (headless.rs then tries its own).
pub fn command(words: &[&str], app: &mut App) -> Option<Result<Vec<String>, String>> {
    let r = match words {
        ["clients"] => Ok(clients(app).into_iter().map(|(_, line)| line).collect()),
        ["active"] => {
            let focus = app.focused_surface();
            Ok(clients(app)
                .into_iter()
                .filter(|(w, _)| focus.as_ref().is_some_and(|f| state::is_window_of(w, f)))
                .map(|(_, line)| line)
                .collect())
        }
        ["workspaces"] => {
            let infos = app.window_infos();
            Ok((0..app.workspace_count())
                .map(|ws| {
                    let n = infos.iter().filter(|i| i.workspace == ws).count();
                    format!("{}\t{n}\t{}", ws + 1, if ws == app.workspace() { "shown" } else { "-" })
                })
                .collect())
        }
        ["workspace", n] => workspace_number(n).map(|n| {
            app.switch_workspace(n);
            vec![]
        }),
        ["activate", id] => find(app, id).map(|(_, s)| {
            app.activate_surface(&s);
            vec![]
        }),
        ["ctm"] => Ok(app.ctm_lines()),
        ["ctm", "clear"] => {
            app.set_own_ctm(None);
            Ok(vec![])
        }
        ["ctm", "set", m @ ..] => crate::ctm::parse_matrix(m).map(|m| {
            app.set_own_ctm(Some(m));
            vec![]
        }),
        ["pointer-held"] => Ok(vec![app.pointer_held().unwrap_or("free").to_string()]),
        ["locker"] => Ok(vec![app.locker_word().to_string()]),
        ["transform"] => Ok(app.transforms()),
        ["mounted"] => Ok(app.mounted()),
        ["copies"] => Ok(app.copies().map(|(copy, of)| format!("{}\t{}", field(&copy.name()), field(&of.name()))).collect()),
        ["varies"] => Ok(app.varies()),
        ["transform", name, n] => n
            .parse::<u32>()
            .ok()
            .and_then(crate::outputs::transform_from)
            .ok_or_else(|| format!("{n}: a turn from 0 to 7"))
            .and_then(|t| app.set_transform(name, t).map(|_| vec![])),
        ["close", id] => find(app, id).map(|(_, s)| {
            app.close_surface(&s);
            vec![]
        }),
        ["minimize", id] => find(app, id).map(|(_, s)| {
            app.minimize_surface(&s);
            vec![]
        }),
        ["maximize", id, how] => find(app, id).and_then(|(w, s)| {
            let on = match *how {
                "on" => true,
                "off" => false,
                "toggle" => !state::win_has(&w, xdg_toplevel::State::Maximized),
                v => return Err(format!("{v}: on, off or toggle")),
            };
            app.set_maximized(&s, on);
            Ok(vec![])
        }),
        ["send", id, n] => find(app, id).and_then(|(_, s)| {
            let n = workspace_number(n)?;
            app.move_to_workspace(&s, n);
            Ok(vec![])
        }),
        ["place", id, x, y, w, h] => find(app, id).and_then(|(win, _)| {
            let num = |v: &str| v.parse::<i32>().map_err(|_| format!("{v}: a whole number"));
            let (x, y, w, h) = (num(x)?, num(y)?, num(w)?, num(h)?);
            if !(1..=16384).contains(&w) || !(1..=16384).contains(&h) || x.abs() > 65536 || y.abs() > 65536 {
                return Err("place: the size must be 1 to 16384, the place within 65536 of the origin".into());
            }
            if app.place_window(&win, Rectangle::new((x, y).into(), (w, h).into())) {
                Ok(vec![])
            } else {
                Err("place: the window is not on the workspace showing".into())
            }
        }),
        ["finger-move", id] => find(app, id).and_then(|(w, s)| {
            if app.move_with_finger(w, &s) {
                Ok(vec![])
            } else {
                Err("finger-move: no finger is down on the window, or it is full screen".into())
            }
        }),
        ["cursor"] => Ok(vec![format!("{} {}", app.pointer_location.x, app.pointer_location.y)]),
        ["screens"] => Ok(screens(app)),
        ["screens", "all"] => Ok(screens_all(app)),
        ["zoom"] => Ok(vec![app.zoom.to_string()]),
        ["zoom", f] => match f.parse::<f64>() {
            Ok(v) if (1.0..=8.0).contains(&v) => {
                app.zoom = v;
                app.wake();
                Ok(vec![])
            }
            _ => Err(format!("{f}: a zoom from 1 (off) to 8")),
        },
        ["pointer-timeout"] => Ok(vec![app.pointer_timeout.to_string()]),
        ["pointer-timeout", secs] => match secs.parse::<f64>() {
            Ok(v) if v.is_finite() && (0.0..=86_400.0).contains(&v) => {
                app.pointer_timeout = v;
                // a pointer already resting past it hides with the timer's frame
                app.arm_pointer_hide();
                Ok(vec![])
            }
            _ => Err(format!("{secs}: seconds, 0 to 86400")),
        },
        ["modifiers"] => {
            let m = app.keyboard.modifier_state();
            let held: Vec<&str> = [(m.logo, "super"), (m.ctrl, "ctrl"), (m.alt, "alt"), (m.shift, "shift")]
                .into_iter()
                .filter(|h| h.0)
                .map(|h| h.1)
                .collect();
            Ok(vec![held.join(" ")])
        }
        ["layers"] => {
            let mut lines = vec![];
            for o in app.space.outputs() {
                let map = smithay::desktop::layer_map_for_output(o);
                for l in map.layers() {
                    use smithay::wayland::shell::wlr_layer::KeyboardInteractivity as K;
                    let geo = map.layer_geometry(l).unwrap_or_default();
                    let keyboard = match l.cached_state().keyboard_interactivity {
                        K::None => "none",
                        K::Exclusive => "exclusive",
                        K::OnDemand => "on-demand",
                    };
                    lines.push(format!(
                        "{}\t{}\t{:?}\t{},{}\t{}x{}\t{keyboard}",
                        field(&o.name()),
                        field(l.namespace()),
                        l.layer(),
                        geo.loc.x,
                        geo.loc.y,
                        geo.size.w,
                        geo.size.h
                    ));
                }
            }
            Ok(lines)
        }
        ["binds"] => Ok(app
            .bindings
            .iter()
            .map(|b| {
                let (mask, key, what, kind) = crate::shortcuts::listed(b);
                format!("{mask}\t{}\t{}\t{kind}", field(&key), field(&what))
            })
            .chain(crate::shortcuts::MOUSE.iter().map(|(mask, key, what)| format!("{mask}\t{key}\t{what}\t-")))
            .collect()),
        ["shortcuts"] => {
            let text = std::fs::read_to_string(crate::shortcuts::config_path()).unwrap_or_default();
            Ok(crate::shortcuts::listed_all(&app.bindings, &text).iter().map(|l| l.each_ref().map(|t| field(t)).join("\t")).collect())
        }
        ["key-names", keys @ ..] => keys
            .iter()
            .map(|k| match k.parse::<u32>() {
                Ok(n) if yggdrasil_wm::acting::KEYS.contains(&n) => Ok(format!("{n}\t{}", field(&app.key_types(n)))),
                _ => Err(format!("{k:?} is no key's number")),
            })
            .collect(),
        ["reload"] => {
            app.reload_config();
            Ok(vec![])
        }
        ["paste", how] => {
            let keys: &[u32] = match *how {
                "ctrl" => &[29, 47],
                "ctrl+shift" => &[29, 42, 47],
                v => return Some(Err(format!("{v}: ctrl or ctrl+shift"))),
            };
            if app.locked {
                return Some(Err("the screen is locked".into()));
            }
            if app.focused_surface().and_then(|f| app.window_for(&f)).is_none() {
                return Some(Err("no window has the keyboard".into()));
            }
            let t = smithay::backend::input::InputTime::now();
            for k in keys {
                app.key_heard((k + 8).into(), smithay::backend::input::KeyState::Pressed, t);
            }
            for k in keys.iter().rev() {
                app.key_heard(
                    (k + 8).into(),
                    smithay::backend::input::KeyState::Released,
                    smithay::backend::input::InputTime::from_micros(t.micros() + 1000),
                );
            }
            Ok(vec![])
        }
        // the hardware backend's devices (touchpads and TrackPoints are pointers), else the headless ones
        ["devices"] if !app.input_devices.is_empty() => Ok(app
            .input_devices
            .iter()
            .map(|d| format!("{}\t{}", d.name, if d.kind.points() { "pointer" } else { d.kind.word() }))
            .collect()),
        ["devices"] => {
            Ok(vec![format!("{}\tpointer", crate::input::HEADLESS_MOUSE), format!("{}\tkeyboard", crate::input::HEADLESS_KEYBOARD)])
        }
        ["cursor-theme"] => Ok(app.cursor_theme.iter().map(|(n, s)| format!("{n} {s}")).collect()),
        ["cursor-theme", name, size] => {
            let size = size.parse::<u32>().ok().filter(|s| (8..=256).contains(s));
            match size {
                Some(size) if plain(name) && crate::pointer::plain(name) => {
                    app.cursor_theme = Some((name.to_string(), size));
                    app.x11_resources(false);
                    app.wake();
                    Ok(vec![])
                }
                _ => Err("cursor-theme NAME SIZE: a theme's name and a size from 8 to 256".into()),
            }
        }
        ["keyboard"] => Ok(app.kb_layout.iter().map(|(l, v)| format!("{l} {v}").trim_end().to_string()).collect()),
        ["keyboard", layout, variant @ ..] if variant.len() <= 1 => {
            let variant = variant.first().copied().unwrap_or("");
            let ok = |s: &str| s.len() <= 64 && s.chars().all(|c| c.is_ascii_alphanumeric() || "_-,".contains(c));
            if layout.is_empty() || !ok(layout) || !ok(variant) {
                return Some(Err("keyboard LAYOUT [VARIANT]: xkb names".into()));
            }
            let config = smithay::input::keyboard::XkbConfig { layout, variant, ..Default::default() };
            let kb = app.keyboard.clone();
            app.keymap_configured();
            match app.keeping_locks(|app| kb.set_xkb_config(app, config)) {
                Ok(()) => {
                    app.kb_layout = Some((layout.to_string(), variant.to_string()));
                    Ok(vec![])
                }
                Err(e) => Err(format!("that layout could not be loaded ({e:?})")),
            }
        }
        ["exit"] => {
            app.quit();
            Ok(vec![])
        }
        _ => return None,
    };
    Some(r)
}

/// A name that may be kept as it is: letters, digits and `._-+`.
fn plain(s: &str) -> bool {
    !s.is_empty() && s.len() <= 128 && s.chars().all(|c| c.is_ascii_alphanumeric() || "._-+".contains(c))
}

/// The process of a window (its client's, or the X11 window's _NET_WM_PID); 0 when not known.
pub fn pid(app: &App, w: &Window) -> u32 {
    if let Some(x) = w.x11_surface() {
        return x.pid().unwrap_or(0);
    }
    state::surface_of(w)
        .and_then(|s| smithay::reexports::wayland_server::Resource::client(&s))
        .and_then(|c| c.get_credentials(&app.display_handle).ok())
        .map(|c| c.pid.max(0) as u32)
        .unwrap_or(0)
}

/// "1" to "9": the 0-based workspace (one past the last there is is made when it is shown or a window is sent there).
fn workspace_number(n: &str) -> Result<usize, String> {
    n.parse::<usize>()
        .ok()
        .filter(|n| (1..=WORKSPACES).contains(n))
        .map(|n| n - 1)
        .ok_or_else(|| format!("{n}: a workspace from 1 to {WORKSPACES}"))
}

/// The window an ID names (a number from `clients`, or `active`), and its surface.
fn find(app: &App, id: &str) -> Result<(Window, smithay::reexports::wayland_server::protocol::wl_surface::WlSurface), String> {
    let found = if id == "active" {
        app.focused_surface().and_then(|f| app.window_for(&f))
    } else {
        let n: u64 = id.parse().map_err(|_| format!("{id}: a window number from clients, or active"))?;
        app.all_windows().into_iter().map(|(w, _)| w).find(|w| window_id(w) == n)
    };
    let w = found.ok_or_else(|| format!("no window {id}"))?;
    let s = state::surface_of(&w).ok_or_else(|| format!("window {id} has no surface yet"))?;
    Ok((w, s))
}

/// Every window with its `clients` line.
fn clients(app: &App) -> Vec<(Window, String)> {
    app.window_infos()
        .into_iter()
        .map(|i| {
            let (title, app_id) = state::title_app(&i.window);
            let size = state::window_size(&i.window);
            let output = state::surface_of(&i.window).map(|s| app.output_of(&s)).unwrap_or_else(|| app.output.clone());
            let line = format!(
                "{}\t{}\t{}\t{},{}\t{}x{}\t{}\t{}\t{}\t{}",
                window_id(&i.window),
                field(&app_id),
                field(&title),
                i.at.x,
                i.at.y,
                size.w,
                size.h,
                i.workspace + 1,
                i.states.join(","),
                field(&output.name()),
                pid(app, &i.window)
            );
            (i.window, line)
        })
        .collect()
}

/// The outputs, with the strips the panels reserve and which one has the focus: the output of the window with the keyboard,
/// else the one under the pointer.
fn screens(app: &App) -> Vec<String> {
    let focused = app
        .focused_surface()
        .and_then(|f| app.window_for(&f))
        .and_then(|w| state::surface_of(&w))
        .map(|s| app.output_of(&s))
        .unwrap_or_else(|| app.output_at(app.pointer_location));
    app.space
        .outputs()
        .map(|o| {
            let r = state::output_rect(o);
            let free = app.free_area(o);
            let mode = o.current_mode().map(|m| m.size).unwrap_or_default();
            let (l, t) = (free.loc.x - r.loc.x, free.loc.y - r.loc.y);
            let (rr, b) = ((r.loc.x + r.size.w) - (free.loc.x + free.size.w), (r.loc.y + r.size.h) - (free.loc.y + free.size.h));
            format!(
                "{}\t{},{}\t{}x{}\t{}\t{l},{t},{rr},{b}\t{}",
                field(&o.name()),
                r.loc.x,
                r.loc.y,
                mode.w,
                mode.h,
                o.current_scale().fractional_scale(),
                if *o == focused { "focused" } else { "-" }
            )
        })
        .collect()
}

/// A mode as `screens all` lists it (Settings > Displays reads it so): 2560x1440@59.95Hz.
fn listed_mode(m: &smithay::output::Mode) -> String {
    format!("{}x{}@{:.2}Hz", m.size.w, m.size.h, m.refresh as f64 / 1000.0)
}

/// `screens` for the screens that are on, and a line for each that is off, each with its rate, its modes and on or off.
fn screens_all(app: &App) -> Vec<String> {
    let on = screens(app);
    let extra = |o: &smithay::output::Output| {
        let rate = o.current_mode().map(|m| m.refresh as f64 / 1000.0).unwrap_or(60.0);
        format!("{rate:.2}\t{}", o.modes().iter().map(listed_mode).collect::<Vec<_>>().join(","))
    };
    // the maker and model, last (an older yggdrasil-wm reads the lines without them)
    let named = |o: &smithay::output::Output| {
        let p = o.physical_properties();
        format!("{}\t{}", field(&p.make), field(&p.model))
    };
    if app.heads.list.is_empty() {
        return app.space.outputs().zip(on).map(|(o, l)| format!("{l}\t{}\ton\t{}", extra(o), named(o))).collect();
    }
    app.heads
        .list
        .iter()
        .filter_map(|h| {
            let o = &h.output;
            if h.enabled {
                let i = app.space.outputs().position(|x| x == o)?;
                return Some(format!("{}\t{}\ton\t{}", on.get(i)?, extra(o), named(o)));
            }
            let (at, mode) = (o.current_location(), o.current_mode().map(|m| m.size).unwrap_or_default());
            Some(format!(
                "{}\t{},{}\t{}x{}\t{}\t0,0,0,0\t-\t{}\toff\t{}",
                field(&o.name()),
                at.x,
                at.y,
                mode.w,
                mode.h,
                o.current_scale().fractional_scale(),
                extra(o),
                named(o)
            ))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_title_cannot_add_a_line_or_a_field() {
        assert_eq!(super::field("a\tb\nok\r"), "a b ok ");
        assert_eq!(super::field("Ünïcode – fine"), "Ünïcode – fine");
    }
}

//! What an app's window is drawn with: the graphics card, or the processor when Settings > Displays says so, and when the card's driver
//! cannot open a window (then the app starts itself once more). On a computer with no card Mesa draws on the processor by itself.

use eframe::egui_wgpu::{wgpu, WgpuSetup};
use std::ffi::OsString;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::process::CommandExt;
use std::panic::{catch_unwind, resume_unwind, AssertUnwindSafe};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// Set for an app that starts itself once more, since the card's driver failed: to the name the kernel calls it by.
const AGAIN: &str = "YGGDRASIL_DRAWING_AGAIN";
const CALLED: &str = "/proc/self/comm";
/// Mesa's own word for drawing on the processor.
const SOFTWARE: &str = "LIBGL_ALWAYS_SOFTWARE";
/// Which EGL libraries there are: Mesa's alone, else NVIDIA's may take the window.
const VENDORS: &str = "__EGL_VENDOR_LIBRARY_FILENAMES";
const MESA: &str = "/usr/share/glvnd/egl_vendor.d/50_mesa.json";
/// What else would have Mesa draw on the card.
const DRIVERS: [&str; 2] = ["GALLIUM_DRIVER", "MESA_LOADER_DRIVER_OVERRIDE"];

/// `eframe::run_native`, drawn as the head of this file says. The app is started with the same arguments once more when the driver fails,
/// so nothing may have been read from its input before.
pub fn run(name: &str, options: eframe::NativeOptions, app: eframe::AppCreator<'_>) -> eframe::Result {
    open(name, options, app, true)
}

/// As `run`, for an app that has read from its input already: it does not start once more.
pub fn run_once(name: &str, options: eframe::NativeOptions, app: eframe::AppCreator<'_>) -> eframe::Result {
    open(name, options, app, false)
}

fn open(name: &str, mut options: eframe::NativeOptions, app: eframe::AppCreator<'_>, starts_again: bool) -> eframe::Result {
    let again = std::env::var_os(AGAIN);
    if let Some(called) = &again {
        // (the second start would be called "exe", and Minos finds its other windows by their name)
        let _ = std::fs::write(CALLED, called.as_bytes());
    }
    let software = again.is_some() || yggdrasil_conf::appearance::software_drawing();
    let mut before = vec![(AGAIN, None)];
    if software {
        if let WgpuSetup::CreateNew(new) = &mut options.wgpu_options.wgpu_setup {
            new.instance_descriptor.backends = wgpu::Backends::GL;
        }
        before.extend([SOFTWARE, VENDORS].into_iter().chain(DRIVERS).map(|k| (k, std::env::var_os(k))));
        set(&[(SOFTWARE, Some("1".into())), (VENDORS, Path::new(MESA).exists().then(|| MESA.into()))]);
        set(&DRIVERS.map(|k| (k, None)));
    }
    let opened = Arc::new(AtomicBool::new(false));
    let open = opened.clone();
    let window = || {
        let app: eframe::AppCreator<'_> = Box::new(move |cc| {
            open.store(true, Ordering::Relaxed);
            // (the driver is loaded: what this app starts, a game perhaps, draws as it likes)
            set(&before);
            app(cc)
        });
        eframe::run_native(name, options, app)
    };
    if software || !starts_again {
        return window();
    }
    let end = catch_unwind(AssertUnwindSafe(window));
    if let Some(why) = no_window(&end, opened.load(Ordering::Relaxed)) {
        eprintln!("{name}: the graphics driver opened no window ({why}): drawing on the processor");
        let called = std::fs::read_to_string(CALLED).unwrap_or_default();
        let mut args = std::env::args_os();
        let mut next = std::process::Command::new("/proc/self/exe");
        next.arg0(args.next().unwrap_or_default()).args(args).env(AGAIN, called.trim_end());
        return Err(eframe::Error::AppCreation(next.exec().into()));
    }
    end.unwrap_or_else(|panic| resume_unwind(panic))
}

/// Why the driver opened no window, when it is the driver's fault: an error of wgpu's, or a panic before the app was there (a card that
/// takes the window and then cannot make pictures for it; wgpu has no error for that).
fn no_window(end: &std::thread::Result<eframe::Result>, opened: bool) -> Option<String> {
    match end {
        _ if opened => None,
        Ok(Err(eframe::Error::Wgpu(why))) => Some(why.to_string()),
        Err(_) => Some("it gave up".to_string()),
        Ok(_) => None,
    }
}

/// Sets environment variables, None: away with it.
fn set(vars: &[(&str, Option<OsString>)]) {
    for (k, v) in vars {
        // SAFETY: another thread may read the environment meanwhile, which glibc allows (since 2.41, January 2025)
        unsafe {
            match v {
                Some(v) => std::env::set_var(k, v),
                None => std::env::remove_var(k),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_driver_s_failure_before_the_window_starts_the_app_once_more() {
        let wgpu = || Ok(Err(eframe::Error::Wgpu(eframe::egui_wgpu::WgpuError::NoSurfaceFormatsAvailable)));
        assert!(no_window(&wgpu(), false).is_some());
        assert!(no_window(&Err(Box::new("a panic")), false).is_some());
        assert_eq!(no_window(&wgpu(), true), None, "the window was there");
        assert_eq!(no_window(&Err(Box::new("the app's own panic")), true), None);
        assert_eq!(no_window(&Ok(Ok(())), false), None);
        assert_eq!(no_window(&Ok(Err(eframe::Error::AppCreation("the app's own".into()))), false), None);
    }
}

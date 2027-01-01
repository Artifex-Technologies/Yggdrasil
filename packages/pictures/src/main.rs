//! Picture Viewer (yggdrasil-pictures): one picture in a window, and the others of its folder.
//!
//!   yggdrasil-pictures [FILE]
//!   yggdrasil-pictures --save-as NEW FILE      the picture as a new JPEG or PNG, without a window (src/save.rs)
//!
//! Each picture is read by a process of its own that is locked in (src/seal.rs).
//!
//! Keys: Left/Right, Page Up/Down, Space and Backspace the picture before and after, Home/End the first and the last, + and - (or the
//! wheel) larger and smaller, 0 the whole picture, 1 its real size, R and Shift+R a turn, F or F11 full screen, P stops and starts a
//! moving one, I its details, Delete moves it to the trash, Ctrl+Z brings it back, Ctrl+C copies it, Ctrl+O opens another, T finds the words in it
//! (Shift and the arrows choose, Ctrl+A chooses all, Ctrl+C copies them), Escape leaves the words and the full screen.

use eframe::egui;
use yggdrasil_pictures::window::{App, APP_ID, NAME, SIZES};
use yggdrasil_pictures::{picker, reader, save};

fn main() -> eframe::Result {
    let args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    // before anything else: this is the process that reads one, and it has nothing to do with a window
    if args.first().is_some_and(|a| a == reader::READ) {
        reader::main(args.get(1).and_then(|a| a.to_str()));
    }
    if let [what, new, file] = args.as_slice() {
        if what == save::SAVE {
            let done = save::save("/proc/self/exe".as_ref(), new.as_ref(), file.as_ref());
            std::process::exit(done.map_or_else(
                |why| {
                    eprintln!("{why}");
                    1
                },
                |()| 0,
            ));
        }
    }
    let start = args.into_iter().find(|a| a != "--").map(picker::path_of);
    let window = egui::ViewportBuilder::default().with_title(NAME).with_app_id(APP_ID).with_drag_and_drop(true).with_decorations(false);
    let options = eframe::NativeOptions { viewport: SIZES.open(window), ..Default::default() };
    yggdrasil_ui::drawing::run(
        NAME,
        options,
        Box::new(move |cc| {
            yggdrasil_ui::fonts::install(&cc.egui_ctx);
            // (also after an update has replaced the file: it is the program that runs)
            let mut app = App::new("/proc/self/exe".into(), start, &cc.egui_ctx);
            app.look_for_reader(&cc.egui_ctx);
            Ok(Box::new(app))
        }),
    )
}

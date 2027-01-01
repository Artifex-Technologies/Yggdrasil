//! The Python script's tests (helpers/tests/test_bootscreen.py), carried over: GRUB's kernel options, the OS's own
//! animation (its own tests, and the mkinitcpio drop-ins' with them, are in yggdrasil-conf), a picture decoded only from plain
//! formats. Then `set` on a made-up GRUB system and a made-up systemd-boot one (no program is run: a stand-in writes each one
//! down), and what `ready` reads on systemd-boot.

use std::cell::RefCell;
use std::os::unix::fs::PermissionsExt;
use std::rc::Rc;

use super::*;
use crate::testutil::TempDir;

fn paths(d: &TempDir) -> Paths {
    Paths {
        themes: d.p("themes"),
        integrations: d.p("int"),
        dropin: d.p("dropin.conf"),
        nvidia_dropin: d.p("nvidia.conf"),
        grub_default: d.p("grub"),
        root: d.p("root"),
    }
}

#[test]
fn test_splash_is_added_once_and_quotes_kept() {
    let g = "GRUB_TIMEOUT=5\nGRUB_CMDLINE_LINUX_DEFAULT='quiet loglevel=3'\nGRUB_CMDLINE_LINUX=\"\"\n";
    let once = grub_splash(g);
    assert!(once.contains("GRUB_CMDLINE_LINUX_DEFAULT='quiet loglevel=3 splash'"));
    assert!(once.contains("GRUB_CMDLINE_LINUX=\"\""), "the other line stays");
    assert_eq!(grub_splash(&once), once, "not twice");
    assert_eq!(with_splash("GRUB_CMDLINE_LINUX_DEFAULT=\"quiet\""), "GRUB_CMDLINE_LINUX_DEFAULT=\"quiet splash\"");
}

#[test]
fn test_the_os_names_its_own_animation() {
    let d = TempDir::new();
    std::fs::create_dir_all(d.0.join("themes/labyrinth-rain")).unwrap();
    std::fs::create_dir_all(d.0.join("int")).unwrap();
    let p = paths(&d);
    assert_eq!(os_theme(&p).unwrap(), "spinner", "no branding: Plymouth's own");
    std::fs::write(d.0.join("int/x-branding.conf"), "kind = branding\nboot_theme = labyrinth-rain\n").unwrap();
    assert_eq!(os_theme(&p).unwrap(), "labyrinth-rain");
    std::fs::write(d.0.join("int/x-branding.conf"), "kind = branding\nboot_theme = not-installed\n").unwrap();
    assert_eq!(os_theme(&p).unwrap(), "spinner", "a theme that is not there");
    // a file that is not UTF-8: the script stopped there, with Python's own words and no errno
    std::fs::write(d.0.join("int/c.conf"), b"kind = branding\xff\n").unwrap();
    let Err(crash) = os_theme(&p) else { panic!("a conf that is not UTF-8 must stop") };
    assert!(crash.0.starts_with("UnicodeDecodeError: "), "{}", crash.0);
}

#[test]
fn test_choices() {
    assert_eq!(choice_of("details"), "messages");
    assert_eq!(choice_of("yggdrasil-picture"), "picture");
    assert_eq!(choice_of("labyrinth-rain"), "animation");
}

#[test]
fn test_a_picture_is_decoded_only_from_plain_formats() {
    let d = TempDir::new();
    let p = paths(&d);
    // an EPS named .png: Pillow would have handed it to Ghostscript, as root
    let eps = d.p("trap.png");
    std::fs::write(&eps, "%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 10 10\nshowpage\n").unwrap();
    let e = make_picture_theme(&p, &eps).unwrap_err();
    assert!(e.0.contains("UnidentifiedImageError"), "{e:?}");
    let png = d.p("ok.png");
    image::RgbImage::new(8, 8).save(&png).unwrap();
    make_picture_theme(&p, &png).unwrap();
    assert!(d.0.join("themes/yggdrasil-picture/picture.png").exists());
}

// ---- more

#[test]
fn other_formats_are_refused_whatever_their_name() {
    let d = TempDir::new();
    let p = paths(&d);
    for (name, bytes) in [
        ("a.jpg", b"GIF89a\x01\x00\x01\x00\x00\x00\x00;".to_vec()),
        ("b.png", b"BM\x1e\x00\x00\x00\x00\x00\x00\x00\x1a\x00\x00\x00".to_vec()),
        ("c.webp", b"II*\x00\x08\x00\x00\x00".to_vec()),
        ("d.png", b"<svg xmlns='http://www.w3.org/2000/svg'/>".to_vec()),
        ("e.png", vec![]),
    ] {
        let f = d.p(name);
        std::fs::write(&f, bytes).unwrap();
        assert!(make_picture_theme(&p, &f).is_err(), "{name}");
    }
    assert!(!d.0.join("themes/yggdrasil-picture/picture.png").exists());
}

#[test]
fn a_large_picture_is_made_screen_sized_as_pillow_did() {
    for ((w, h), want) in [
        ((7680, 4320), Some((3840, 2160))),
        ((5000, 1000), Some((3840, 768))),
        ((1000, 5000), Some((432, 2160))),
        ((3841, 2161), Some((3839, 2160))),
        ((3000, 3000), Some((2160, 2160))),
        ((4000, 2251), Some((3838, 2160))),
        ((100, 100), None),
        ((3840, 2160), None),
        ((3841, 10), Some((3840, 10))),
        ((10, 2161), Some((10, 2160))),
        ((12345, 6789), Some((3840, 2112))),
    ] {
        assert_eq!(thumbnail_size(w, h, 3840, 2160), want, "{w}x{h}");
    }
    let d = TempDir::new();
    let p = paths(&d);
    let png = d.p("wide.png");
    image::RgbImage::new(5000, 1000).save(&png).unwrap();
    make_picture_theme(&p, &png).unwrap();
    let out = image::open(d.0.join("themes/yggdrasil-picture/picture.png")).unwrap();
    assert_eq!((out.width(), out.height()), (3840, 768));
    assert!(matches!(out, image::DynamicImage::ImageRgba8(_)), "RGBA, as convert(\"RGBA\") wrote it");
    let theme = std::fs::read_to_string(d.0.join("themes/yggdrasil-picture/yggdrasil-picture.plymouth")).unwrap();
    assert!(theme.contains(&format!("ImageDir={}/themes/yggdrasil-picture\n", d.0.display())));
}

#[test]
fn grub_lines_as_the_script_wrote_them() {
    // a value with an opening quote and no closing one keeps it, as value[1:-1] was not taken
    assert_eq!(with_splash("GRUB_CMDLINE_LINUX_DEFAULT='quiet"), "GRUB_CMDLINE_LINUX_DEFAULT=''quiet splash'");
    assert_eq!(with_splash("GRUB_CMDLINE_LINUX_DEFAULT="), "GRUB_CMDLINE_LINUX_DEFAULT=splash");
    assert_eq!(with_splash("GRUB_CMDLINE_LINUX_DEFAULT='"), "GRUB_CMDLINE_LINUX_DEFAULT='splash'");
    assert_eq!(with_splash("GRUB_CMDLINE_LINUX_DEFAULT=\"a  b\tc\""), "GRUB_CMDLINE_LINUX_DEFAULT=\"a b c splash\"");
    assert_eq!(with_splash("GRUB_CMDLINE_LINUX_DEFAULT='splash quiet'"), "GRUB_CMDLINE_LINUX_DEFAULT='splash quiet'");
    assert_eq!(
        grub_splash("# GRUB_CMDLINE_LINUX_DEFAULT=x\n GRUB_CMDLINE_LINUX_DEFAULT=y"),
        "# GRUB_CMDLINE_LINUX_DEFAULT=x\n GRUB_CMDLINE_LINUX_DEFAULT=y"
    );
}

/// YGG-73, run by hand (`cargo test --release --lib -- --ignored a_12_mp_photo_peak --nocapture`): the peak memory of
/// making the picture theme from a 12 MP photo (4000 x 3000 JPEG), from a peak reset just before it (/proc/self/clear_refs).
#[test]
#[ignore = "a measurement: run by hand, in release"]
fn a_12_mp_photo_peak() {
    let d = std::env::temp_dir().join(format!("bootscreen-peak-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(d.join("themes")).unwrap();
    let photo = d.join("photo.jpg");
    {
        let img =
            image::RgbImage::from_fn(4000, 3000, |x, y| image::Rgb([(x * 7 + y) as u8, ((y * 5) ^ x) as u8, ((x / 9) * (y / 7)) as u8]));
        img.save_with_format(&photo, image::ImageFormat::Jpeg).unwrap();
    }
    let p = Paths {
        themes: d.join("themes").to_string_lossy().into_owned(),
        integrations: String::new(),
        dropin: String::new(),
        nvidia_dropin: String::new(),
        grub_default: String::new(),
        root: String::new(),
    };
    let hwm = || std::fs::read_to_string("/proc/self/status").unwrap().lines().find(|l| l.starts_with("VmHWM")).unwrap().to_string();
    std::fs::write("/proc/self/clear_refs", "5").unwrap();
    let before = hwm();
    make_picture_theme(&p, &photo.to_string_lossy()).unwrap();
    let after = hwm();
    let out = image::open(d.join("themes/yggdrasil-picture/picture.png")).unwrap();
    eprintln!("PEAK before {before} | after {after} | picture {}x{} {:?}", out.width(), out.height(), out.color());
    let _ = std::fs::remove_dir_all(&d);
}

/// YGG-73: the row-at-a-time resize gives image's Catmull-Rom resize, to one level (float sums in another order), for an RGB
/// and an RGBA picture, shrinking both ways and one way only.
#[test]
fn the_shrink_matches_images_resize() {
    let rgb = image::DynamicImage::ImageRgb8(image::RgbImage::from_fn(301, 199, |x, y| {
        image::Rgb([(x * 13 + y * 3) as u8, (x ^ y) as u8, ((x * y) % 251) as u8])
    }));
    let rgba = image::DynamicImage::ImageRgba8(image::RgbaImage::from_fn(120, 333, |x, y| {
        image::Rgba([(x * 5) as u8, (y * 7) as u8, ((x + y) * 3) as u8, ((x * y) % 256) as u8])
    }));
    for (img, w, h) in [(&rgb, 97, 64), (&rgb, 301, 50), (&rgba, 31, 87), (&rgba, 40, 333)] {
        let ours = shrink(img.clone(), w, h);
        let theirs = img.resize_exact(w, h, image::imageops::FilterType::CatmullRom).into_rgba8();
        assert_eq!(ours.dimensions(), theirs.dimensions());
        let worst = ours.as_raw().iter().zip(theirs.as_raw()).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
        assert!(worst <= 1, "{w}x{h}: off by {worst}");
    }
}

// ---- set, on GRUB and on systemd-boot

const GRUB: &str = "GRUB_TIMEOUT=5\nGRUB_CMDLINE_LINUX_DEFAULT='quiet loglevel=3'\nGRUB_CMDLINE_LINUX=\"\"\n";
/// What the installer writes to /etc/kernel/cmdline on systemd-boot (no "splash")
const BASE: &str = "quiet root=UUID=3118e509 rootflags=subvol=@ rw\n";

type Calls = Rc<RefCell<Vec<Vec<String>>>>;

/// A stand-in for the system that runs nothing: each program is written down in `calls` and answers with exit code 0, or
/// with 1 and "NAME failed" on standard error when its name is in `fail`.
fn host(calls: &Calls, fail: &[&str]) -> Host {
    let (calls, fail) = (calls.clone(), fail.iter().map(|f| f.to_string()).collect::<Vec<_>>());
    Host {
        run: Box::new(move |argv| {
            calls.borrow_mut().push(argv.iter().map(|a| a.to_string()).collect());
            Ok(if fail.iter().any(|f| f == argv[0]) {
                py::Output { code: 1, stdout: String::new(), stderr: format!("{} failed\n", argv[0]) }
            } else {
                py::Output::default()
            })
        }),
        is_root: true,
    }
}

/// A made-up system for `set`: no branding (Plymouth's spinner is the animation), GRUB's settings without "splash" (on a
/// systemd-boot system too: the grub package left them), and on systemd-boot the installer's kernel options file.
fn world(d: &TempDir, systemd_boot: bool) -> Paths {
    std::fs::create_dir_all(d.0.join("themes")).unwrap();
    std::fs::create_dir_all(d.0.join("int")).unwrap();
    std::fs::create_dir_all(d.0.join("root/etc")).unwrap();
    std::fs::write(d.0.join("grub"), GRUB).unwrap();
    if systemd_boot {
        std::fs::create_dir_all(d.0.join("root/etc/kernel")).unwrap();
        std::fs::write(d.0.join("root/etc/kernel/cmdline"), BASE).unwrap();
    }
    paths(d)
}

fn argv(words: &[&str]) -> Vec<String> {
    words.iter().map(|w| w.to_string()).collect()
}

fn mode(path: &str) -> u32 {
    std::fs::metadata(path).unwrap().permissions().mode() & 0o7777
}

#[test]
fn an_update_makes_nvidias_modules_optional_in_a_file_nobody_changed() {
    let d = TempDir::new();
    let p = paths(&d);
    update(&p).unwrap();
    assert!(!Path::new(&p.nvidia_dropin).exists(), "none is made where there was none");
    std::fs::write(&p.nvidia_dropin, NVIDIA_DROPIN_TEXT_BEFORE).unwrap();
    update(&p).unwrap();
    assert_eq!(std::fs::read_to_string(&p.nvidia_dropin).unwrap(), NVIDIA_DROPIN_TEXT);
    let own = format!("{NVIDIA_DROPIN_TEXT_BEFORE}MODULES+=(vfio)\n");
    std::fs::write(&p.nvidia_dropin, &own).unwrap();
    update(&p).unwrap();
    assert_eq!(std::fs::read_to_string(&p.nvidia_dropin).unwrap(), own, "changed by hand: it stays");
}

#[test]
fn set_on_grub_is_what_it_was() {
    let d = TempDir::new();
    let p = world(&d, false);
    let calls = Calls::default();
    assert_eq!(
        set(&p, &host(&calls, &[]), "animation", None).unwrap(),
        Ok("boot screen: animation (spinner); shows from the next start".into())
    );
    let grub = std::fs::read_to_string(&p.grub_default).unwrap();
    // "splash" only, for the animation too: the firmware's serial console (systemd-stub's console=) does not reach a kernel
    // GRUB starts, so plymouth.ignore-serial-consoles is the systemd-boot drop-in's alone
    assert_eq!(grub, "GRUB_TIMEOUT=5\nGRUB_CMDLINE_LINUX_DEFAULT='quiet loglevel=3 splash'\nGRUB_CMDLINE_LINUX=\"\"\n");
    assert_eq!(std::fs::read_to_string(d.p("grub.before-bootscreen")).unwrap(), GRUB, "the old file kept");
    assert_eq!(std::fs::read_to_string(&p.dropin).unwrap(), DROPIN_TEXT, "Plymouth in the start-up image");
    assert!(!Path::new(&p.nvidia_dropin).exists(), "no NVIDIA driver loaded");
    assert_eq!(
        *calls.borrow(),
        [
            argv(&["grub-mkconfig", "-o", "/boot/grub/grub.cfg"]),
            argv(&["plymouth-set-default-theme", "spinner"]),
            argv(&["mkinitcpio", "-P"])
        ]
    );
    assert!(!d.0.join("root/etc/cmdline.d").exists(), "no drop-in for the kernel's command line on GRUB");

    // "splash" is there now: GRUB is left alone, the backup too
    calls.borrow_mut().clear();
    std::fs::write(d.p("grub.before-bootscreen"), "older\n").unwrap();
    assert_eq!(
        set(&p, &host(&calls, &[]), "messages", None).unwrap(),
        Ok("boot screen: messages (details); shows from the next start".into())
    );
    assert_eq!(std::fs::read_to_string(&p.grub_default).unwrap(), grub);
    assert_eq!(std::fs::read_to_string(d.p("grub.before-bootscreen")).unwrap(), "older\n");
    assert_eq!(*calls.borrow(), [argv(&["plymouth-set-default-theme", "details"]), argv(&["mkinitcpio", "-P"])]);

    // a change while a kept file is there: that file stays as it is (only the first change keeps one)
    std::fs::write(&p.grub_default, GRUB).unwrap();
    calls.borrow_mut().clear();
    assert_eq!(
        set(&p, &host(&calls, &[]), "animation", None).unwrap(),
        Ok("boot screen: animation (spinner); shows from the next start".into())
    );
    assert_eq!(std::fs::read_to_string(&p.grub_default).unwrap(), grub);
    assert_eq!(std::fs::read_to_string(d.p("grub.before-bootscreen")).unwrap(), "older\n", "kept once");
    assert_eq!(
        *calls.borrow(),
        [
            argv(&["grub-mkconfig", "-o", "/boot/grub/grub.cfg"]),
            argv(&["plymouth-set-default-theme", "spinner"]),
            argv(&["mkinitcpio", "-P"])
        ]
    );

    // grub-mkconfig fails: GRUB's settings put back from the kept file, nothing else run
    std::fs::write(&p.grub_default, GRUB).unwrap();
    std::fs::remove_file(d.p("grub.before-bootscreen")).unwrap();
    calls.borrow_mut().clear();
    assert_eq!(
        set(&p, &host(&calls, &["grub-mkconfig"]), "animation", None).unwrap(),
        Err("couldn't update GRUB, so nothing was changed: grub-mkconfig failed".into())
    );
    assert_eq!(std::fs::read_to_string(&p.grub_default).unwrap(), GRUB);
    assert_eq!(*calls.borrow(), [argv(&["grub-mkconfig", "-o", "/boot/grub/grub.cfg"])]);

    // mkinitcpio fails: the same message as before
    calls.borrow_mut().clear();
    assert_eq!(
        set(&p, &host(&calls, &["mkinitcpio"]), "messages", None).unwrap(),
        Err("couldn't rebuild the startup image: mkinitcpio failed".into())
    );

    // not root: nothing is run
    calls.borrow_mut().clear();
    let mut h = host(&calls, &[]);
    h.is_root = false;
    assert_eq!(set(&p, &h, "animation", None).unwrap(), Err("bootscreen set needs root (Settings runs it with pkexec)".into()));
    assert!(calls.borrow().is_empty());
}

/// The drop-in's words as mkinitcpio puts them on the command line (`grep -ha -- '^[^#]' FILES | tr -s '\n' ' '`): the lines
/// that do not start with "#", split at blanks.
fn kernel_words(text: &str) -> Vec<&str> {
    text.lines().filter(|l| !l.starts_with('#')).flat_map(|l| l.split_ascii_whitespace()).collect()
}

/// The drop-in for the messages, spelled out here and not taken from the code's constant, so that a change to the words
/// fails a test.
const WANT_MESSAGES: &str = "# Yggdrasil (Settings > Appearance > Boot screen): Plymouth shows the boot screen\nsplash\n";
/// The drop-in for the animation and the picture, spelled out the same way.
const WANT_GRAPHICAL: &str = "# Yggdrasil (Settings > Appearance > Boot screen): Plymouth shows the boot screen\n\
     # plymouth.ignore-serial-consoles: the animation or picture, not the text view, also when the firmware has a serial console\n\
     splash plymouth.ignore-serial-consoles\n";

#[test]
fn the_drop_ins_words_for_each_choice() {
    assert_eq!(CMDLINE_TEXT_MESSAGES, WANT_MESSAGES);
    assert_eq!(CMDLINE_TEXT_GRAPHICAL, WANT_GRAPHICAL);
    assert_eq!(kernel_words(WANT_MESSAGES), ["splash"], "the messages: the text view, on serial consoles too");
    // Plymouth's own spelling (src/daemon/plymouthd.c, create_devices: ply_kernel_command_line_has_argument), a word of its own
    assert_eq!(kernel_words(WANT_GRAPHICAL), ["splash", "plymouth.ignore-serial-consoles"], "the animation and the picture");
}

#[test]
fn set_on_systemd_boot_writes_the_drop_in_and_never_touches_grub() {
    let d = TempDir::new();
    let p = world(&d, true);
    let picture = d.p("mine.png");
    image::RgbImage::new(8, 8).save(&picture).unwrap();
    let dropin = d.p("root/etc/cmdline.d/yggdrasil-bootscreen.conf");
    // every choice adds "splash" on GRUB, and none takes it away: each one writes the drop-in here, the animation and the
    // picture with plymouth.ignore-serial-consoles
    for (what, arg, theme, want) in [
        ("animation", None, "spinner", WANT_GRAPHICAL),
        ("messages", None, "details", WANT_MESSAGES),
        ("picture", Some(picture.as_str()), "yggdrasil-picture", WANT_GRAPHICAL),
    ] {
        let calls = Calls::default();
        let _ = std::fs::remove_file(&dropin);
        assert_eq!(
            set(&p, &host(&calls, &[]), what, arg).unwrap(),
            Ok(format!("boot screen: {what} ({theme}); shows from the next start"))
        );
        assert_eq!(std::fs::read_to_string(&dropin).unwrap(), want, "{what}");
        assert_eq!(mode(&dropin), 0o644, "{what}");
        assert_eq!(mode(&d.p("root/etc/cmdline.d")), 0o755, "{what}");
        assert_eq!(
            *calls.borrow(),
            [argv(&["plymouth-set-default-theme", theme]), argv(&["mkinitcpio", "-P"])],
            "{what}: no grub-mkconfig"
        );
        assert_eq!(std::fs::read_to_string(&p.grub_default).unwrap(), GRUB, "{what}: the grub package's file is not touched");
        assert!(!d.0.join("grub.before-bootscreen").exists(), "{what}");
        assert_eq!(std::fs::read_to_string(&p.dropin).unwrap(), DROPIN_TEXT, "{what}: Plymouth in the start-up image");
    }
    assert_eq!(std::fs::read_to_string(d.p("root/etc/kernel/cmdline")).unwrap(), BASE, "the installer's file is not touched");
    assert_eq!(std::fs::read_dir(d.p("root/etc/cmdline.d")).unwrap().count(), 1, "no temporary file left");
}

/// A switch rewrites the drop-in with the new choice's words: plymouth.ignore-serial-consoles comes with the animation and
/// the picture and goes with the messages, whatever came before (a drop-in an earlier version wrote, with "splash" only,
/// among them), and the file is whole each time, the word never twice.
#[test]
fn a_switch_on_systemd_boot_rewrites_the_drop_in() {
    let d = TempDir::new();
    let p = world(&d, true);
    let picture = d.p("mine.png");
    image::RgbImage::new(8, 8).save(&picture).unwrap();
    let dropin = d.p("root/etc/cmdline.d/yggdrasil-bootscreen.conf");
    let arg = |what: &str| if what == "picture" { Some(picture.clone()) } else { None };
    let want = |what: &str| if what == "messages" { WANT_MESSAGES } else { WANT_GRAPHICAL };
    // every ordered pair of different choices, from a drop-in the first one wrote
    for from in ["animation", "messages", "picture"] {
        for to in ["animation", "messages", "picture"] {
            if from == to {
                continue;
            }
            let calls = Calls::default();
            assert!(set(&p, &host(&calls, &[]), from, arg(from).as_deref()).unwrap().is_ok(), "{from}");
            assert_eq!(std::fs::read_to_string(&dropin).unwrap(), want(from), "{from}");
            assert!(set(&p, &host(&calls, &[]), to, arg(to).as_deref()).unwrap().is_ok(), "{from} to {to}");
            assert_eq!(std::fs::read_to_string(&dropin).unwrap(), want(to), "{from} to {to}");
            assert_eq!(std::fs::read_dir(d.p("root/etc/cmdline.d")).unwrap().count(), 1, "{from} to {to}: no temporary file left");
        }
    }
    // a drop-in from before the choices had words of their own ("splash" only): the animation and the picture add the word
    for what in ["animation", "picture"] {
        std::fs::write(&dropin, WANT_MESSAGES).unwrap();
        assert!(set(&p, &host(&Calls::default(), &[]), what, arg(what).as_deref()).unwrap().is_ok(), "{what}");
        assert_eq!(std::fs::read_to_string(&dropin).unwrap(), WANT_GRAPHICAL, "{what} over an older drop-in");
    }
    // the same choice again (Settings' "Apply again"): the same file
    for what in ["animation", "messages", "picture"] {
        for _ in 0..2 {
            assert!(set(&p, &host(&Calls::default(), &[]), what, arg(what).as_deref()).unwrap().is_ok(), "{what}");
        }
        assert_eq!(std::fs::read_to_string(&dropin).unwrap(), want(what), "{what} twice");
    }
    // the boot screen reads as set up after each of them: "splash" is a word of its own in both texts
    std::fs::write(&p.dropin, DROPIN_TEXT).unwrap();
    for text in [WANT_MESSAGES, WANT_GRAPHICAL] {
        std::fs::write(&dropin, text).unwrap();
        assert!(ready(&p).unwrap(), "{text:?}");
    }
}

/// A theme Plymouth refuses leaves the drop-in as it was: its words stay those of the theme Plymouth keeps, and the
/// rebuild does not run.
#[test]
fn a_refused_theme_on_systemd_boot_leaves_the_drop_in_alone() {
    let d = TempDir::new();
    let p = world(&d, true);
    let dropin = d.p("root/etc/cmdline.d/yggdrasil-bootscreen.conf");
    for (before, what, kept) in [("messages", "animation", WANT_MESSAGES), ("animation", "messages", WANT_GRAPHICAL)] {
        assert!(set(&p, &host(&Calls::default(), &[]), before, None).unwrap().is_ok(), "{before}");
        let calls = Calls::default();
        assert_eq!(
            set(&p, &host(&calls, &["plymouth-set-default-theme"]), what, None).unwrap(),
            Err("Plymouth didn't accept the theme: plymouth-set-default-theme failed".into())
        );
        assert_eq!(std::fs::read_to_string(&dropin).unwrap(), kept, "{before}, then {what} refused");
        assert_eq!(calls.borrow().len(), 1, "{before}, then {what} refused: no rebuild");
    }
    // the first choice refused: no drop-in at all, so the boot screen does not read as set up
    std::fs::remove_dir_all(d.p("root/etc/cmdline.d")).unwrap();
    assert!(set(&p, &host(&Calls::default(), &["plymouth-set-default-theme"]), "animation", None).unwrap().is_err());
    assert!(!d.0.join("root/etc/cmdline.d/yggdrasil-bootscreen.conf").exists());
    assert!(!ready(&p).unwrap());
}

/// `set picture` with no file (Settings' "Apply again" with the picture): the picture set before stays as it is, and this
/// version's script and theme file are written around it (YGG-492: a picture set before the prompts were drawn gets them this
/// way); with no picture set before it is refused, as a missing file is, and nothing is run.
#[test]
fn the_picture_again_keeps_the_picture_and_writes_this_versions_script() {
    let d = TempDir::new();
    let p = world(&d, true);
    let calls = Calls::default();
    let refused = Err("couldn't find the picture".to_string());
    assert_eq!(set(&p, &host(&calls, &[]), "picture", None).unwrap(), refused, "no picture set before");
    assert!(calls.borrow().is_empty());
    let picture = d.p("mine.png");
    image::RgbImage::from_pixel(8, 8, image::Rgb([200, 30, 30])).save(&picture).unwrap();
    assert!(set(&p, &host(&calls, &[]), "picture", Some(&picture)).unwrap().is_ok());
    let dir = d.0.join("themes/yggdrasil-picture");
    let png = std::fs::read(dir.join("picture.png")).unwrap();
    let theme = std::fs::read_to_string(dir.join("yggdrasil-picture.plymouth")).unwrap();
    // what an earlier version left: the picture alone, and its file no longer where it was
    std::fs::write(dir.join("yggdrasil-picture.script"), "s = Sprite(Image(\"picture.png\"));\n").unwrap();
    std::fs::remove_file(dir.join("yggdrasil-picture.plymouth")).unwrap();
    std::fs::remove_file(&picture).unwrap();
    std::fs::remove_file(d.p("root/etc/cmdline.d/yggdrasil-bootscreen.conf")).unwrap();
    calls.borrow_mut().clear();
    assert_eq!(
        set(&p, &host(&calls, &[]), "picture", None).unwrap(),
        Ok("boot screen: picture (yggdrasil-picture); shows from the next start".into())
    );
    assert_eq!(std::fs::read(dir.join("picture.png")).unwrap(), png, "the picture as it was");
    assert_eq!(std::fs::read_to_string(dir.join("yggdrasil-picture.script")).unwrap(), PICTURE_SCRIPT);
    assert_eq!(std::fs::read_to_string(dir.join("yggdrasil-picture.plymouth")).unwrap(), theme);
    assert_eq!(*calls.borrow(), [argv(&["plymouth-set-default-theme", "yggdrasil-picture"]), argv(&["mkinitcpio", "-P"])]);
    assert_eq!(std::fs::read_to_string(d.p("root/etc/cmdline.d/yggdrasil-bootscreen.conf")).unwrap(), WANT_GRAPHICAL);
    // an empty name is a missing file, not "no file"
    calls.borrow_mut().clear();
    assert_eq!(set(&p, &host(&calls, &[]), "picture", Some("")).unwrap(), refused);
    assert!(calls.borrow().is_empty());
}

#[test]
fn a_failed_rebuild_on_systemd_boot_keeps_the_drop_in() {
    let d = TempDir::new();
    let p = world(&d, true);
    for (what, want, theme) in [("animation", WANT_GRAPHICAL, "spinner"), ("messages", WANT_MESSAGES, "details")] {
        let calls = Calls::default();
        assert_eq!(
            set(&p, &host(&calls, &["mkinitcpio"]), what, None).unwrap(),
            Err(
                "couldn't rebuild the startup image (the boot screen's kernel option was kept in /etc/cmdline.d/yggdrasil-bootscreen.conf \
                 for the next build): mkinitcpio failed"
                    .into()
            )
        );
        assert_eq!(std::fs::read_to_string(d.p("root/etc/cmdline.d/yggdrasil-bootscreen.conf")).unwrap(), want, "{what}");
        assert_eq!(*calls.borrow(), [argv(&["plymouth-set-default-theme", theme]), argv(&["mkinitcpio", "-P"])]);
        assert_eq!(std::fs::read_to_string(&p.grub_default).unwrap(), GRUB);
    }
}

#[test]
fn the_drop_in_is_never_written_through_a_link() {
    let d = TempDir::new();
    let p = world(&d, true);
    let victim = d.p("victim");
    std::fs::write(&victim, "mine\n").unwrap();
    std::fs::create_dir_all(d.p("root/etc/cmdline.d")).unwrap();
    std::fs::set_permissions(d.p("root/etc/cmdline.d"), std::fs::Permissions::from_mode(0o700)).unwrap();
    for name in ["yggdrasil-bootscreen.conf", ".yggdrasil-bootscreen.conf.tmp"] {
        std::os::unix::fs::symlink(&victim, d.p(&format!("root/etc/cmdline.d/{name}"))).unwrap();
    }
    let calls = Calls::default();
    assert!(set(&p, &host(&calls, &[]), "animation", None).unwrap().is_ok());
    assert_eq!(std::fs::read_to_string(&victim).unwrap(), "mine\n");
    let dropin = d.p("root/etc/cmdline.d/yggdrasil-bootscreen.conf");
    assert!(std::fs::symlink_metadata(&dropin).unwrap().file_type().is_file(), "the link is replaced by the file");
    assert_eq!(std::fs::read_to_string(&dropin).unwrap(), WANT_GRAPHICAL);
    assert!(!d.0.join("root/etc/cmdline.d/.yggdrasil-bootscreen.conf.tmp").exists());
    assert_eq!(mode(&d.p("root/etc/cmdline.d")), 0o700, "a folder that is there keeps its mode");
}

#[test]
fn ready_on_systemd_boot_reads_what_the_next_images_are_built_with() {
    let d = TempDir::new();
    let p = world(&d, true);
    std::fs::write(&p.dropin, DROPIN_TEXT).unwrap(); // Plymouth is in the start-up image
    let put = |rel: &str, text: &str| {
        let f = d.0.join("root").join(rel);
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(f, text).unwrap();
    };
    let clear = || {
        let _ = std::fs::remove_dir_all(d.p("root/etc/cmdline.d"));
        std::fs::write(d.p("root/etc/kernel/cmdline"), BASE).unwrap();
    };
    std::fs::write(&p.grub_default, "GRUB_CMDLINE_LINUX_DEFAULT='quiet splash'\n").unwrap();
    assert!(!ready(&p).unwrap(), "GRUB's settings are not what systemd-boot starts with");
    for text in [WANT_MESSAGES, WANT_GRAPHICAL] {
        put("etc/cmdline.d/yggdrasil-bootscreen.conf", text);
        assert!(ready(&p).unwrap(), "Yggdrasil's drop-in: {text:?}");
    }
    for (rel, text, want) in [
        ("etc/kernel/cmdline", "quiet splash rw\n", true),
        ("etc/cmdline.d/labyrinth-x.conf", "loglevel=3\nsplash\n", true),
        ("etc/cmdline.d/sub/deeper/x.conf", "splash", true),
        // mkinitcpio keeps only lines that do not start with "#"
        ("etc/cmdline.d/x.conf", "# splash\n", false),
        ("etc/cmdline.d/x.conf", " # splash\n", true),
        ("etc/kernel/cmdline", "#quiet splash\nrw\n", false),
        // the word itself
        ("etc/cmdline.d/x.conf", "splash=silent nosplash plymouth.splash\n", false),
        ("etc/cmdline.d/x.conf", "quiet\tsplash\r\n", true),
        // only *.conf files
        ("etc/cmdline.d/x.conf.off", "splash\n", false),
        ("etc/cmdline.d/x", "splash\n", false),
    ] {
        clear();
        put(rel, text);
        assert_eq!(ready(&p).unwrap(), want, "{rel}: {text:?}");
    }
    // links: to a file counts (find -xtype f), a folder through a link is not entered
    clear();
    put("elsewhere/a.conf", "splash\n");
    std::fs::create_dir_all(d.p("root/etc/cmdline.d")).unwrap();
    std::os::unix::fs::symlink(d.p("root/elsewhere"), d.p("root/etc/cmdline.d/linked")).unwrap();
    assert!(!ready(&p).unwrap(), "a folder through a link");
    std::os::unix::fs::symlink(d.p("root/elsewhere/a.conf"), d.p("root/etc/cmdline.d/b.conf")).unwrap();
    assert!(ready(&p).unwrap(), "a link to a file");
}

#[test]
fn ready_on_grub_reads_grubs_settings_only() {
    let d = TempDir::new();
    let p = world(&d, false);
    std::fs::write(&p.dropin, DROPIN_TEXT).unwrap();
    std::fs::create_dir_all(d.p("root/etc/cmdline.d")).unwrap();
    std::fs::write(d.p("root/etc/cmdline.d/yggdrasil-bootscreen.conf"), WANT_GRAPHICAL).unwrap();
    assert!(!ready(&p).unwrap(), "a drop-in is not GRUB's settings");
    std::fs::write(&p.grub_default, grub_splash(GRUB)).unwrap();
    assert!(ready(&p).unwrap());
}

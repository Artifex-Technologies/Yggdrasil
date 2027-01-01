//! Lists of apps, all made up.

use super::*;
use crate::names::tests::entry;

fn set(names: &[&str]) -> HashSet<String> {
    names.iter().map(|n| n.to_string()).collect()
}

fn list(names: &[&str]) -> Vec<String> {
    names.iter().map(|n| n.to_string()).collect()
}

fn pacman(names: &[&str]) -> Source {
    Source::Pacman(list(names))
}

fn aur(names: &[&str]) -> Source {
    Source::Aur(list(names))
}

/// The operating system's catalog of these tests: a painter, a player that comes with the system, a chat app from Flathub, a
/// companion with an add-on, a notes app from the AUR.
pub(crate) fn own() -> Vec<Entry> {
    let os = "Example OS";
    let mut all = vec![
        entry("painter", "Painter", true, os, pacman(&["painter", "painter-brushes"])),
        entry("player", "Player", true, os, pacman(&["player"])),
        entry("chat", "Chat", true, os, Source::Flatpak("org.example.Chat".into())),
        entry("companion", "Companion", true, os, Source::Component("companion".into())),
        entry("cards", "Cards", true, os, pacman(&["companion-cards"])),
        entry("notes", "Notes", true, os, aur(&["notes-bin"])),
    ];
    all[1].preinstalled = true;
    all[4].addon_of = "companion".into();
    all
}

fn item(source: Source) -> Item {
    Item { name: String::new(), source }
}

fn sources(items: &[Item]) -> Vec<Source> {
    items.iter().map(|i| i.source.clone()).collect()
}

#[test]
fn a_list_has_what_was_asked_for_and_nothing_that_comes_with_the_system() {
    let installed = Installed {
        pacman: set(&["painter", "painter-brushes", "player", "companion-git", "companion-model", "base", "libthing", "vlc", "dkms"]),
        flatpak: set(&["org.example.Chat", "org.example.Maps", "org.example.Work"]),
        components: vec![("companion".into(), list(&["companion-git", "companion-model"]))],
        ..Default::default()
    };
    let here = Here {
        // libthing came in as a dependency; the driver, the hand-built tool and the system's own build are in no repository
        explicit: set(&["painter", "player", "companion-git", "base", "vlc", "dkms", "driver-dkms", "own-tool"]),
        foreign: set(&["driver-dkms", "own-tool"]),
        base: set(&["base", "player"]),
        in_menu: set(&["painter", "player", "vlc"]),
        flathub: list(&["org.example.Chat", "org.example.Maps"]),
        own_builds: list(&["own-tool"]),
    };
    let l = gather(&own(), &installed, &here);
    let names: Vec<&str> = l.apps.iter().map(|i| i.name.as_str()).collect();
    assert_eq!(names, ["Chat", "Companion", "org.example.Maps", "Painter", "vlc"], "an app is there once, by the catalog's name");
    assert_eq!(sources(&l.others), [pacman(&["dkms"]), aur(&["driver-dkms"])]);
}

#[test]
fn an_app_of_the_catalog_that_the_system_brought_is_not_in_the_list() {
    let installed = Installed { pacman: set(&["painter", "painter-brushes"]), ..Default::default() };
    let here = Here { explicit: set(&["painter"]), base: set(&["painter"]), ..Default::default() };
    assert_eq!(gather(&own(), &installed, &here), List::default());
}

#[test]
fn a_list_reads_as_it_was_written() {
    let l = List {
        saved: "2026-12-30".into(),
        apps: vec![
            Item { name: "Painter".into(), source: pacman(&["painter", "painter-brushes"]) },
            Item { name: "Chat".into(), source: Source::Flatpak("org.example.Chat".into()) },
            Item { name: "Companion".into(), source: Source::Component("companion".into()) },
        ],
        others: vec![Item { name: "driver-dkms".into(), source: aur(&["driver-dkms"]) }],
    };
    let text = write(&l);
    assert!(text.contains("not their settings or files"), "the file says what it is: {text}");
    let back = read(&text).unwrap();
    assert_eq!((back.saved.as_str(), sources(&back.apps), sources(&back.others)), ("2026-12-30", sources(&l.apps), sources(&l.others)));
    assert!(back.apps.iter().all(|i| i.name.is_empty()), "the names in the file are not believed");
}

/// A list with one item.
fn with(item: &str) -> String {
    format!(r#"{{"agora_list": 1, "apps": [{item}]}}"#)
}

#[test]
fn a_list_can_name_packages_only() {
    for bad in [
        r#"{"from": "repositories", "packages": ["--config=/tmp/x"]}"#,
        r#"{"from": "repositories", "packages": ["fine", "a; rm -r x"]}"#,
        r#"{"from": "repositories", "packages": ["$(id)"]}"#,
        r#"{"from": "repositories", "packages": ["/tmp/evil.pkg.tar.zst"]}"#,
        r#"{"from": "repositories", "packages": ["https://example.org/evil.pkg.tar.zst"]}"#,
        r#"{"from": "aur", "packages": ["two\nlines"]}"#,
        r#"{"from": "aur", "packages": []}"#,
        r#"{"from": "aur", "packages": "notes-bin"}"#,
        r#"{"from": "aur", "packages": [7]}"#,
        r#"{"from": "aur"}"#,
        r#"{"from": "flathub", "id": "-y"}"#,
        r#"{"from": "flathub", "id": ""}"#,
        r#"{"from": "system", "id": "../companion"}"#,
        r#"{"from": "https://example.org", "packages": ["x"]}"#,
        r#"{"command": "id"}"#,
        r#""painter""#,
    ] {
        let said = read(&with(bad)).expect_err(bad);
        assert!(said.contains("Couldn't open the list"), "{bad}: {said}");
    }
    let long = "x".repeat(5000);
    let said = read(&with(&format!(r#"{{"from": "aur", "packages": ["{long}"]}}"#))).unwrap_err();
    assert!(said.len() < 200, "what is odd is said in short: {said}");
    assert_eq!(read(&with(r#"{"from": "aur", "packages": ["c++-lib_1.0@x"]}"#)).unwrap().apps.len(), 1);
}

#[test]
fn what_is_no_list_is_refused() {
    for bad in ["", "[]", "{}", "not json", r#"{"apps": []}"#, r#"{"agora_list": "1"}"#, r#"{"agora_list": 1, "apps": {}}"#] {
        assert!(read(bad).is_err(), "{bad}");
    }
    assert!(read(r#"{"agora_list": 2}"#).unwrap_err().contains("newer version of Agora"));
    let many = vec![r#"{"from": "aur", "packages": ["a"]}"#; MOST_ITEMS + 1].join(",");
    assert!(read(&with(&many)).unwrap_err().contains("too long"));
    // a thing named twice counts once, also when both parts have it; a day that is none is dropped
    let twice = r#"{"agora_list": 1, "saved": "<b>today</b>", "apps": [{"from": "aur", "packages": ["a"]}, {"from": "aur", "packages": ["a"]}],
                    "other_packages": [{"from": "aur", "packages": ["a"]}]}"#;
    let l = read(twice).unwrap();
    assert_eq!((l.saved.as_str(), l.apps.len(), l.others.len()), ("", 1, 0));
}

#[test]
fn only_a_plain_file_of_a_lists_size_is_read() {
    let dir = std::env::temp_dir().join(format!("agora-carry-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("list.json");
    std::fs::write(&file, with(r#"{"from": "aur", "packages": ["a"]}"#)).unwrap();
    assert_eq!(open(&file).unwrap().apps.len(), 1);
    std::fs::write(&file, " ".repeat(MOST_BYTES as usize) + &with("")).unwrap();
    assert!(open(&file).is_err(), "too large");
    std::fs::write(&file, [0xff, 0xfe, 0x00]).unwrap();
    assert!(open(&file).is_err(), "no text");
    assert!(open(&dir).is_err(), "a folder");
    assert!(open(Path::new("/dev/zero")).is_err(), "a device");
    assert!(open(&dir.join("none")).is_err());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_list_is_judged_by_what_this_computer_has() {
    let l = List {
        apps: vec![
            item(pacman(&["painter", "painter-brushes"])),
            item(pacman(&["vlc"])),
            item(pacman(&["gone"])),
            item(aur(&["notes-bin"])),
            item(aur(&["moved"])),
            item(aur(&["dropped"])),
            item(aur(&["own-tool"])),
            item(Source::Flatpak("org.example.Chat".into())),
            item(Source::Flatpak("org.example.Old".into())),
            item(Source::Component("companion".into())),
            item(Source::Component("unknown".into())),
        ],
        others: vec![item(pacman(&["moved"])), item(pacman(&["dkms"]))],
        ..Default::default()
    };
    let known = Known {
        repositories: Some(set(&["painter", "painter-brushes", "vlc", "moved", "dkms"])),
        aur: Some(set(&["notes-bin", "own-tool"])),
        flathub: Some([("org.example.Chat".to_string(), "10 MB".to_string())].into()),
        own_builds: list(&["own-tool"]),
    };
    let installed = Installed { pacman: set(&["vlc"]), ..Default::default() };
    let rows = judge(&l, &own(), &installed, &known);
    let of = |source: &Source| rows.iter().find(|r| r.source == *source).unwrap_or_else(|| panic!("{source:?}"));
    assert_eq!(rows.len(), 12, "what both parts name is there once: {rows:?}");
    let painter = of(&pacman(&["painter", "painter-brushes"]));
    assert_eq!((painter.name.as_str(), painter.entry, painter.app), ("Painter", Some(0), true));
    assert_eq!(painter.state, State::Get);
    assert_eq!(of(&pacman(&["vlc"])).state, State::Here);
    assert_eq!((of(&aur(&["notes-bin"])).name.as_str(), of(&aur(&["notes-bin"])).whence), ("Notes", "AUR"));
    assert_eq!(of(&pacman(&["moved"])).state, State::Get, "it moved from the AUR to the repositories");
    assert!(of(&pacman(&["moved"])).app);
    assert!(!of(&pacman(&["dkms"])).app);
    for (source, why) in [
        (pacman(&["gone"]), "repositories"),
        (aur(&["dropped"]), "no longer in the AUR"),
        (aur(&["own-tool"]), "not from the AUR"),
        (Source::Flatpak("org.example.Old".into()), "Flathub"),
        (Source::Component("unknown".into()), "catalog"),
    ] {
        assert!(matches!(&of(&source).state, State::Gone(w) if w.contains(why)), "{:?}", of(&source));
    }
    assert_eq!(of(&Source::Component("companion".into())).state, State::Get);

    // without the network and package lists nothing is called gone
    let rows = judge(&l, &own(), &installed, &Known::default());
    let gone: Vec<&str> = rows.iter().filter(|r| matches!(r.state, State::Gone(_))).map(|r| r.name.as_str()).collect();
    assert_eq!(gone, ["unknown"]);
}

#[test]
fn an_add_on_goes_with_its_app() {
    let l = List { apps: vec![item(Source::Component("companion".into())), item(pacman(&["companion-cards"]))], ..Default::default() };
    let own = own();
    let nothing = Installed::default();
    let rows = judge(&l, &own, &nothing, &Known::default());
    let both: HashSet<String> = rows.iter().map(|r| key(&r.source)).collect();
    assert!(can_tick(&rows, &both, &own, &nothing, &rows[1]));
    let alone: HashSet<String> = [key(&rows[1].source)].into();
    assert!(!can_tick(&rows, &alone, &own, &nothing, &rows[1]), "its app is not ticked");
    let has = Installed {
        pacman: set(&["companion-git"]),
        components: vec![("companion".into(), list(&["companion-git"]))],
        ..Default::default()
    };
    let rows = judge(&l, &own, &has, &Known::default());
    assert!(can_tick(&rows, &alone, &own, &has, &rows[1]), "its app is here");
    assert!(!can_tick(&rows, &both, &own, &has, &rows[0]), "what is here is not installed again");
}

#[test]
fn the_rest_is_one_terminal_command() {
    let rest = [pacman(&["dkms"]), aur(&["driver-dkms"]), pacman(&["vlc", "vlc-x"]), Source::Flatpak("org.example.Maps".into())];
    let script = terminal_script(&rest, false).unwrap();
    assert_eq!(
        script, "sudo pacman -S --needed dkms vlc vlc-x; yay -S --needed driver-dkms; flatpak install flathub org.example.Maps",
        "nothing answers a question for me"
    );
    assert!(terminal_script(&rest, true).unwrap().starts_with("sudo pacman -Syu; sudo pacman -S --needed dkms"));
    assert_eq!(terminal_script(&rest[3..], true).unwrap(), "flatpak install flathub org.example.Maps", "Flatpak needs no package lists");
    assert_eq!(terminal_script(&[], true), None);
    assert_eq!(terminal_script(&[pacman(&["a;b"])], false), None, "whatever a caller hands over");
}

#[test]
fn a_package_with_a_menu_entry_is_an_app() {
    let files = "vlc /usr/share/applications/\nvlc /usr/share/applications/vlc.desktop\nvlc /usr/bin/vlc\n\
                 tool /usr/share/doc/x.desktop\nhelper /usr/share/applications/helper.desktop\nlink /usr/share/applications/link.desktop\n";
    let read = |f: &str| {
        Some(match f {
            "/usr/share/applications/vlc.desktop" => {
                "# x\n[Desktop Entry]\nType=Application\nName=VLC\n[Desktop Action x]\nNoDisplay=true\n".to_string()
            }
            "/usr/share/applications/helper.desktop" => "[Desktop Entry]\nType=Application\nNoDisplay=true\n".to_string(),
            "/usr/share/applications/link.desktop" => "[Desktop Entry]\nType=Link\n".to_string(),
            other => panic!("{other} was read"),
        })
    };
    assert_eq!(in_menu(files, read), set(&["vlc"]));
}

#[test]
fn what_the_tools_print_is_read() {
    assert_eq!(base_names("# the base\nbase linux  # both\n\nmesa\n"), set(&["base", "linux", "mesa"]));
    let flatpaks = "org.example.Chat\tflathub\norg.example.Own\tcompany\norg.example.Chat\tflathub\n";
    assert_eq!(from_flathub(flatpaks), ["org.example.Chat"]);
    let yay = "Repository                    : aur\nName                          : yay-bin\nVersion                       : 13\n\n\
               Repository                    : aur\nName                          : notes-bin\n";
    // yay 13.1: an unknown name, and no network
    let unknown = " -> No AUR package found for gone-bin\n";
    assert_eq!(aur_answer(yay, unknown), Some(set(&["yay-bin", "notes-bin"])));
    let silent = " -> request failed: Get \"https://aur.archlinux.org/rpc?type=info&v=5\": dial tcp: lookup aur.archlinux.org: \
                  Temporary failure in name resolution\n -> No AUR package found for yay-bin\n -> No AUR package found for gone-bin\n";
    assert_eq!(aur_answer("", silent), None, "no answer is not a no");
    assert_eq!(flathub_apps("ai.jan.Jan\t685.2 MB\n")["ai.jan.Jan"], "685.2 MB");
    assert_eq!(bytes("685.2 MB"), Some(685_200_000));
    assert_eq!(bytes("1.2\u{a0}GB"), Some(1_200_000_000));
    assert_eq!(bytes("much"), None);
    assert_eq!(size_words(10), "less than 1 MB");
    assert_eq!(size_words(81_900_000), "78.1 MB");
    assert_eq!(size_words(1_200_000_000), "1.1 GB");
}

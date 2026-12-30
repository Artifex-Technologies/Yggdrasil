//! Agora's tests ask nothing of the computer they run on (YGG-406): before the first of them starts, this gives the test program an
//! empty home and a made-up operating system. Whatever a test writes to the settings, the cache, the state, the session's folder (where
//! an Agora that is open keeps its files) or the temporary one lands there, and a component of a catalog is read the same with and
//! without an operating system that has some.

use std::path::PathBuf;
use std::sync::OnceLock;

/// The operating system's integration file, as an operating system with components of its own has it.
const OS: &str = "kind = packages\nname = Made-up OS\nedition = made-up\ncomponent = /usr/bin/false component\n";

/// Where the integration file is, for a test program that one of the tests starts (again.rs, main.rs).
const TESTS: &str = "AGORA_TESTS";

static HOME: OnceLock<PathBuf> = OnceLock::new();

/// Before `main`, so while there is only one thread: the environment can still be changed, and nothing has asked yet.
extern "C" fn begin() {
    // a program that a test starts keeps the folders that test gave it, and in install.rs a whole system of its own
    if let Some(os) = std::env::var_os(TESTS) {
        return yggdrasil_conf::integrations::read_from(vec![os.into()]);
    }
    if std::env::var_os("AGORA_MADE_UP").is_some() {
        return;
    }
    let home = std::env::temp_dir().join(format!("agora-tests-{}", std::process::id()));
    let (os, tmp, run) = (home.join("integrations"), home.join("tmp"), home.join("run"));
    let made = [&os, &tmp, &run].iter().try_for_each(std::fs::create_dir_all);
    if let Err(e) = made.and_then(|()| std::fs::write(os.join("os.conf"), OS)) {
        eprintln!("no home for the tests in {}: {e}", home.display());
        std::process::abort();
    }
    for var in ["XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_STATE_HOME", "XDG_CACHE_HOME"] {
        std::env::remove_var(var);
    }
    for (var, folder) in [("HOME", &home), ("TMPDIR", &tmp), ("XDG_RUNTIME_DIR", &run), (TESTS, &os)] {
        std::env::set_var(var, folder);
    }
    yggdrasil_conf::integrations::read_from(vec![os]);
    let _ = HOME.set(home);
}

extern "C" fn end() {
    if let Some(home) = HOME.get() {
        let _ = std::fs::remove_dir_all(home);
    }
}

#[used]
#[link_section = ".init_array"]
static BEGIN: extern "C" fn() = begin;
#[used]
#[link_section = ".fini_array"]
static END: extern "C" fn() = end;

#[test]
fn the_tests_have_a_home_and_an_operating_system_of_their_own() {
    use yggdrasil_conf::dirs;
    let home = HOME.get().unwrap();
    for folder in [
        dirs::config(),
        dirs::data(),
        dirs::state(),
        dirs::cache(),
        std::env::temp_dir(),
        std::env::var_os("XDG_RUNTIME_DIR").unwrap().into(),
    ] {
        assert!(folder.starts_with(home), "{}", folder.display());
    }
    assert_eq!((crate::catalog::os_name(), crate::catalog::edition().as_str()), ("Made-up OS", "made-up"));
    let text = r#"{"apps": [{"id": "x", "name": "X", "source": {"type": "component", "id": "x"}}]}"#;
    let apps = |trusted| crate::catalog::parse_catalog(text, "Made-up OS", trusted).unwrap().apps;
    assert_eq!(apps(true)[0].source, crate::catalog::Source::Component("x".into()));
    assert!(apps(false).is_empty(), "a component comes from the operating system's own catalog only");
}

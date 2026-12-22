//! Which folders are caches: a fixed list, in the program and nowhere else.
//!
//! Only what an app makes again by itself is here. Where an app keeps other things beside its cache, the parts that are cache
//! are named one by one: Spotify has its sign-in and the songs kept for offline in `~/.cache/spotify`, and every Electron app
//! its settings beside its caches in `~/.config`. Where it is the other way round, what stays is named: yay's list of the
//! commits its packages were built from.

use yggdrasil_trash::dir::Keep;

/// The folder a cache is below: these follow the XDG variables, and a Flatpak has its own set.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Base {
    Home,
    Cache,
    Config,
    Data,
}

/// A folder of an app's, the parts of it that are cache (none named: all of it), and what stays of those.
#[derive(Debug)]
pub(crate) struct Place {
    pub base: Base,
    pub root: &'static str,
    pub parts: &'static [&'static str],
    pub keep: Keep,
}

#[derive(Debug)]
pub struct App {
    pub name: &'static str,
    /// The ids of its desktop entry, its Flatpak's among them.
    pub desktop: &'static [&'static str],
    /// The names its program runs under.
    pub programs: &'static [&'static str],
    pub(crate) flatpak: Option<&'static str>,
    pub(crate) places: &'static [Place],
}

macro_rules! app {
    ($name:literal, [$($desktop:literal),*], [$($program:literal),*], $flatpak:expr,
     [$(($base:ident, $root:literal, $parts:expr $(, $keep:expr)?)),+]) => {
        App {
            name: $name,
            desktop: &[$($desktop),*],
            programs: &[$($program),*],
            flatpak: $flatpak,
            places: &[$(Place { base: Base::$base, root: $root, parts: $parts, keep: app!(@keep $($keep)?) }),+],
        }
    };
    (@keep) => { &[] };
    (@keep $keep:expr) => { $keep };
}

/// What Electron keeps for itself beside an app's settings.
const ELECTRON: &[&str] = &["Cache", "Code Cache", "GPUCache", "DawnGraphiteCache", "DawnWebGPUCache"];
const VS_CODE: &[&str] = &["Cache", "CachedData", "CachedExtensionVSIXs", "Code Cache", "GPUCache", "DawnGraphiteCache", "DawnWebGPUCache"];
const SPOTIFY: &[&str] =
    &["Data", "Browser/Cache", "Browser/Code Cache", "Browser/GPUCache", "Browser/DawnGraphiteCache", "Browser/DawnWebGPUCache"];

/// Browser and app caches.
pub(crate) const CACHES: &[App] = &[
    app!(
        "Vivaldi",
        ["vivaldi-stable", "vivaldi", "com.vivaldi.Vivaldi"],
        ["vivaldi", "vivaldi-bin", "vivaldi-stable"],
        Some("com.vivaldi.Vivaldi"),
        [(Cache, "vivaldi", &[])]
    ),
    app!(
        "Firefox",
        ["firefox", "org.mozilla.firefox"],
        ["firefox", "firefox-bin"],
        Some("org.mozilla.firefox"),
        [(Cache, "mozilla/firefox", &[])]
    ),
    app!("Chromium", ["chromium", "org.chromium.Chromium"], ["chromium"], Some("org.chromium.Chromium"), [(Cache, "chromium", &[])]),
    app!(
        "Google Chrome",
        ["google-chrome", "com.google.Chrome"],
        ["chrome", "google-chrome", "google-chrome-stable"],
        Some("com.google.Chrome"),
        [(Cache, "google-chrome", &[])]
    ),
    app!(
        "Brave",
        ["brave-browser", "com.brave.Browser"],
        ["brave", "brave-browser"],
        Some("com.brave.Browser"),
        [(Cache, "BraveSoftware/Brave-Browser", &[])]
    ),
    app!(
        "Microsoft Edge",
        ["microsoft-edge", "com.microsoft.Edge"],
        ["msedge", "microsoft-edge", "microsoft-edge-stable"],
        Some("com.microsoft.Edge"),
        [(Cache, "microsoft-edge", &[])]
    ),
    app!(
        "LibreWolf",
        ["librewolf", "io.gitlab.librewolf-community"],
        ["librewolf"],
        Some("io.gitlab.librewolf-community"),
        [(Cache, "librewolf", &[])]
    ),
    app!(
        "Thunderbird",
        ["thunderbird", "org.mozilla.Thunderbird"],
        ["thunderbird", "thunderbird-bin"],
        Some("org.mozilla.Thunderbird"),
        [(Cache, "thunderbird", &[])]
    ),
    app!(
        "VS Code",
        ["code", "visual-studio-code", "com.microsoft.VSCode", "com.visualstudio.code"],
        ["code"],
        Some("com.visualstudio.code"),
        [(Config, "Code", VS_CODE)]
    ),
    app!("Code - OSS", ["code-oss"], ["code", "code-oss"], None, [(Config, "Code - OSS", VS_CODE)]),
    app!(
        "VSCodium",
        ["codium", "vscodium", "com.vscodium.codium"],
        ["codium", "vscodium"],
        Some("com.vscodium.codium"),
        [(Config, "VSCodium", VS_CODE)]
    ),
    app!(
        "Spotify",
        ["spotify", "spotify-launcher", "com.spotify.Client"],
        ["spotify", "spotify-launcher"],
        Some("com.spotify.Client"),
        [(Cache, "spotify", SPOTIFY)]
    ),
    app!("Discord", ["discord", "com.discordapp.Discord"], ["discord"], Some("com.discordapp.Discord"), [(Config, "discord", ELECTRON)]),
    app!("Slack", ["slack", "com.slack.Slack"], ["slack"], Some("com.slack.Slack"), [(Config, "Slack", ELECTRON)]),
    app!("Obsidian", ["obsidian", "md.obsidian.Obsidian"], ["obsidian"], Some("md.obsidian.Obsidian"), [(Config, "obsidian", ELECTRON)]),
    app!(
        "Signal",
        ["signal-desktop", "signal", "org.signal.Signal"],
        ["signal-desktop"],
        Some("org.signal.Signal"),
        [(Config, "Signal", ELECTRON)]
    ),
    app!(
        "Element",
        ["element-desktop", "im.riot.Riot"],
        ["element-desktop", "element"],
        Some("im.riot.Riot"),
        [(Config, "Element", ELECTRON)]
    ),
    app!("Claude", ["claude-desktop", "com.anthropic.Claude"], ["claude-desktop"], None, [(Config, "Claude", ELECTRON)]),
    app!("pip", [], ["pip", "pip3"], None, [(Cache, "pip", &[])]),
    app!("npm", [], ["npm", "npx"], None, [(Home, ".npm", &["_cacache"])]),
    // the commit each -git package was built from, without which their updates are not seen
    app!("yay", [], ["yay"], None, [(Cache, "yay", &[], &["vcs.json"])]),
    // paru had the same list there before 2.0, and with "SaveChanges" on the clones' history has the person's own changes to the
    // PKGBUILDs; paru takes a clone's files out of it again
    app!("paru", [], ["paru"], None, [(Cache, "paru", &[], &["devel.json", "clone/*/.git", "clone/repo/*/.git"])]),
];

/// Shaders built for games. The graphics driver's have no program of their own: a running game stands for it.
pub(crate) const SHADERS: &[App] = &[
    app!(
        "Steam",
        ["steam", "com.valvesoftware.Steam"],
        ["steam"],
        None,
        [
            (Data, "Steam/steamapps/shadercache", &[]),
            (Home, ".var/app/com.valvesoftware.Steam/.local/share/Steam/steamapps/shadercache", &[])
        ]
    ),
    app!("Graphics driver (Mesa)", [], [], None, [(Cache, "mesa_shader_cache", &[]), (Cache, "mesa_shader_cache_db", &[])]),
    app!("Graphics driver (NVIDIA)", [], [], None, [(Cache, "nvidia/GLCache", &[]), (Home, ".nv/GLCache", &[])]),
];

//! Game stats (MangoHud, for a game started with MANGOHUD=1) in Yggdrasil's look: one slim line across the top centre, the
//! accent from Settings > Appearance and the desktop's font. The game draws it itself, so it costs next to nothing and does
//! not stop the game's frames going straight to the monitor.
//!
//! The session writes the look to `$XDG_RUNTIME_DIR/yggdrasil-mangohud.conf` at sign-in and names it in
//! MANGOHUD_CONFIGFILE. A person's own `~/.config/MangoHud/MangoHud.conf`, or a MANGOHUD_CONFIGFILE they set themselves,
//! wins: nothing is written then.

use std::path::PathBuf;
use std::process::Command;

use crate::run;

/// The look, as MangoHud's settings file. `font_file` is the desktop's font (a file; none: MangoHud's own).
pub fn conf_text(accent: [u8; 3], font_file: &str) -> String {
    let accent = format!("{:02x}{:02x}{:02x}", accent[0], accent[1], accent[2]);
    let mut out = String::from(
        "# Written by Yggdrasil's session at sign-in; your own ~/.config/MangoHud/MangoHud.conf is used instead when it exists.\n\
         horizontal\nhud_compact\nposition=top-center\noffset_y=6\nround_corners=10\nbackground_color=0b0c10\n\
         background_alpha=0.8\ntext_color=e8e9ee\ntext_outline=0\n",
    );
    // a path is one line of the file, or it is left out (MangoHud's own font then)
    if !font_file.is_empty() && !font_file.chars().any(char::is_control) {
        out += &format!("font_file={font_file}\n");
    }
    out += "font_size=16\nfps\nframetime\nframe_timing=0\nthrottling_status=0\ncpu_stats\ncpu_temp\ngpu_stats\ngpu_temp\n";
    for what in ["cpu", "gpu", "engine", "frametime", "horizontal_separator"] {
        out += &format!("{what}_color={accent}\n");
    }
    out += "toggle_hud=Shift_R+F12\n";
    out
}

/// The person's own settings file for MangoHud, which wins when it is there.
pub fn own_conf() -> PathBuf {
    run::xdg("XDG_CONFIG_HOME", ".config").join("MangoHud/MangoHud.conf")
}

/// The look written for this session, when the person has no settings file of their own: the file to name in
/// MANGOHUD_CONFIGFILE. None when they have one, or when it could not be written (MangoHud then shows its own look).
pub fn prepare() -> Option<PathBuf> {
    if own_conf().exists() {
        return None;
    }
    let accent = yggdrasil_conf::appearance::load().accent.unwrap_or_else(yggdrasil_conf::integrations::default_accent);
    let font = run::output(Command::new("fc-match").args(["-f", "%{file}", "sans-serif"]));
    let out = run::runtime_dir().join("yggdrasil-mangohud.conf");
    match std::fs::write(&out, conf_text(accent, &String::from_utf8_lossy(&font))) {
        Ok(()) => Some(out),
        Err(e) => {
            eprintln!("yggdrasil-compositor-session: game stats keep MangoHud's own look: {}: {e}", out.display());
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_look_is_one_slim_line_in_the_accent_with_the_desktops_font() {
        let text = conf_text([255, 136, 0], "/usr/share/fonts/example/Example-Regular.ttf");
        let lines: Vec<&str> = text.lines().collect();
        for want in [
            "horizontal",
            "hud_compact",
            "position=top-center",
            "font_file=/usr/share/fonts/example/Example-Regular.ttf",
            "fps",
            "frametime",
            "cpu_color=ff8800",
            "gpu_color=ff8800",
            "frametime_color=ff8800",
            "toggle_hud=Shift_R+F12",
        ] {
            assert!(lines.contains(&want), "{want} is missing:\n{text}");
        }
        // a colour is always six digits, and every line is one setting (nothing a font's path could add)
        assert!(conf_text([1, 2, 3], "").lines().any(|l| l == "cpu_color=010203"));
        assert!(!conf_text([1, 2, 3], "").contains("font_file"), "no font found: MangoHud's own");
        let odd = conf_text([0, 0, 0], "/tmp/a\nfps_limit=1\n");
        assert!(!odd.lines().any(|l| l == "fps_limit=1"), "a path with a line break is not written:\n{odd}");
    }
}

//! The assistant the operating system provides, if any (an `assistant` integration file, see Yggdrasil's docs/INTEGRATIONS.md).
//! The panel owns the talk key (tap to talk hands-free, tap again to end), the recording, Fylgja's listening and speaking animation and the answer card; the
//! assistant's programs do the rest. With no assistant installed, none of this is offered.

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::{Mutex, OnceLock};

pub struct Assistant {
    pub name: String,
    ask: Vec<String>,
    speak: Option<Vec<String>>,
    warm: Option<Vec<String>>,
    rest: Option<Vec<String>>,
    runtime: Option<String>,
    /// The keys that talk to it, as people read them ("Win + S"), for messages.
    shortcut: String,
}

static ASSISTANT: OnceLock<Option<Assistant>> = OnceLock::new();

/// The installed assistant (read once).
pub fn get() -> Option<&'static Assistant> {
    ASSISTANT
        .get_or_init(|| {
            let i = crate::addons::integration("assistant")?;
            Some(Assistant {
                name: i.get("name").unwrap_or("Assistant").to_string(),
                ask: i.command("ask")?,
                speak: i.command("speak"),
                warm: i.command("warm"),
                rest: i.command("rest"),
                runtime: i.get("runtime").filter(|r| !r.contains('/') && !r.contains("..")).map(str::to_string),
                shortcut: shown(i.get("shortcut").unwrap_or("Super+S")),
            })
        })
        .as_ref()
}

/// The assistant's name, for text (or a neutral word when there is none).
pub fn name() -> &'static str {
    get().map(|a| a.name.as_str()).unwrap_or("The assistant")
}

/// A shortcut as people read it: "Win + S" for the integration's "Super+S".
fn shown(shortcut: &str) -> String {
    let key = |k: &str| if k.trim().eq_ignore_ascii_case("super") { "Win".to_string() } else { k.trim().to_string() };
    shortcut.split('+').map(key).collect::<Vec<_>>().join(" + ")
}

fn command(v: &[String]) -> Command {
    let mut c = Command::new(&v[0]);
    c.args(&v[1..]);
    c
}

impl Assistant {
    /// Asks with a recording (added as the last argument).
    pub fn ask(&self, recording: &std::path::Path) -> Command {
        let mut c = command(&self.ask);
        c.arg(recording);
        c
    }
    pub fn speak(&self) -> Option<Command> {
        self.speak.as_deref().map(command)
    }
    pub fn shortcut(&self) -> String {
        self.shortcut.clone()
    }

    pub fn warm(&self) -> Option<Command> {
        self.warm.as_deref().map(command)
    }
    /// Where it reports that it is speaking (speaking.pid) and keeps conversations (conv-ID.session).
    pub fn runtime_dir(&self) -> Option<PathBuf> {
        let r = self.runtime.as_ref()?;
        std::env::var_os("XDG_RUNTIME_DIR").map(|d| PathBuf::from(d).join(r))
    }
}

/// The process of the game the last look found: one game is told once.
static GAME: Mutex<Option<u32>> = Mutex::new(None);

/// Whether the assistant is told to leave the graphics card: a game runs, and the last look did not find it or a question was
/// just `asked`.
fn rests(last: &mut Option<u32>, game: Option<u32>, asked: bool) -> bool {
    let new = *last != game;
    *last = game;
    game.is_some() && (new || asked)
}

/// A game gets the graphics card: while one runs, the assistant's models leave it (its `rest` command) once, when the game
/// begins, and after each spoken question (`asked`). A window that appears is the moment to look, so nothing runs on a timer
/// for this; the look through /proc happens beside the panel's own work, and not at all without such a command.
pub fn rest_for_a_game(asked: bool) {
    let Some(rest) = get().and_then(|a| a.rest.as_deref()) else { return };
    std::thread::spawn(move || {
        let told = {
            let mut last = GAME.lock().unwrap_or_else(|e| e.into_inner());
            rests(&mut last, crate::slideshow::game().map(|g| g.pid), asked)
        };
        if told {
            let _ = command(rest).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::{rests, shown};

    #[test]
    fn its_shortcut_is_named_as_on_the_keyboard() {
        assert_eq!(shown("Super+S"), "Win + S");
        assert_eq!(shown("super + Ctrl + S"), "Win + Ctrl + S");
    }

    #[test]
    fn each_game_is_told_once_and_again_after_a_question() {
        let mut last = None;
        assert!(!rests(&mut last, None, false), "no game");
        assert!(!rests(&mut last, None, true), "a question without a game leaves the models loaded for the next one");
        assert!(rests(&mut last, Some(7), false), "a game begins");
        assert!(!rests(&mut last, Some(7), false), "another window during it");
        assert!(rests(&mut last, Some(7), true), "a question during it");
        assert!(rests(&mut last, Some(9), false), "the next game, with no look in between");
        assert!(!rests(&mut last, None, false), "it is over");
        assert!(rests(&mut last, Some(9), true), "a game first seen after a question");
        assert!(!rests(&mut last, Some(9), false));
    }
}

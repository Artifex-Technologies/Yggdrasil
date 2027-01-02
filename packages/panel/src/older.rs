//! In an older version, a restore point that was started from the boot menu or once from Settings: a notice after the sign-in says so, since
//! nothing else on the screen does, and what is changed in the system there is gone with the session. Restart does what it does in the
//! start menu, a countdown that can be cancelled. A click beside the buttons does nothing. Settings > Restore points says the same.
//!
//! It is looked at once, when the panel starts, and said once in a session. The list of the notifications is in the home folder, which the
//! normal system has too, so one that was left there is taken away at the next start of the panel.

use std::path::PathBuf;

use yggdrasil_conf::older::{self, Older};

use crate::notify::{self, NMsg, Notif};

/// What these notices open, and how they are known: Settings' page.
const LINK: &str = "restore";

/// Whether `n` is this notice.
pub fn is_one(n: &Notif) -> bool {
    n.link == LINK
}

/// There once it was said in this session.
fn said() -> Option<PathBuf> {
    std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).filter(|d| d.is_absolute()).map(|d| d.join("yggdrasil-older-said"))
}

fn notice(is: &Older) -> Notif {
    // (it stays on the screen until somebody has seen it)
    let (id, asks) = notify::own_question();
    let button = |(key, label): (&str, &str)| (key.to_string(), label.to_string());
    Notif {
        id,
        app: "Restore points".into(),
        entry: String::new(),
        icon: "document-revert-symbolic".into(),
        summary: older::TITLE.into(),
        body: is.says(),
        urgency: 1,
        time: notify::now_secs(),
        actions: [("restart", "Restart"), ("later", "Later")].map(button).into(),
        link: LINK.into(),
        image: String::new(),
        sound: String::new(),
        asks,
        from: None,
        reply: String::new(),
    }
}

/// What is to be done with the list, when the panel starts: `kept`, these in it from before, go unless this session said them, and the
/// notice comes once. `said`: whether it did.
fn look(is: Option<Older>, kept: Vec<u32>, said: bool) -> Vec<NMsg> {
    if is.is_some() && said {
        return vec![];
    }
    let gone = kept.into_iter().map(NMsg::Close);
    gone.chain(is.map(|is| NMsg::New(Box::new(notice(&is))))).collect()
}

/// `list`: the notifications as they were kept from before.
pub fn spawn<'a>(tx: calloop::channel::Sender<NMsg>, list: impl Iterator<Item = &'a Notif>) {
    let kept: Vec<u32> = list.filter(|n| is_one(n)).map(|n| n.id).collect();
    std::thread::spawn(move || {
        let (is, said) = (Older::running(), said());
        let before = said.as_ref().is_some_and(|f| f.exists());
        if let Some(file) = said.filter(|_| is.is_some()) {
            let _ = std::fs::write(file, "");
        }
        for m in look(is, kept, before) {
            let _ = tx.send(m);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn is() -> Option<Older> {
        Some(Older { taken: None, home_stays: true, normal_next: true })
    }

    fn done(list: Vec<NMsg>) -> Vec<String> {
        let word = |m| match m {
            NMsg::New(n) => format!("new: {}", n.summary),
            NMsg::Close(id) => format!("close {id}"),
            _ => "other".into(),
        };
        list.into_iter().map(word).collect()
    }

    #[test]
    fn an_older_version_is_said_once_in_a_session_and_never_in_the_next() {
        let new = format!("new: {}", older::TITLE);
        assert_eq!(done(look(is(), vec![], false)), [new.as_str()]);
        assert_eq!(done(look(is(), vec![7], true)), [""; 0], "the panel was started again");
        // (the home folder has the one of an older version that ran before)
        assert_eq!(done(look(is(), vec![7], false)), ["close 7".into(), new]);
        assert_eq!(done(look(None, vec![7, 8], false)), ["close 7", "close 8"]);
        assert_eq!(done(look(None, vec![], false)), [""; 0]);
    }

    /// All of it is on the pop-up, in the panel's normal and largest text and in each of the fonts Settings offers that is installed,
    /// whatever is known of the restore point (YGG-856).
    #[test]
    fn the_notice_is_never_cut_off() {
        use crate::paint::{text_width, Face, Fonts};
        let Some(own) = Fonts::load() else { return };
        // (the panel falls back to another font where one is missing: that is the same test again)
        let named = |f: &yggdrasil_conf::fonts::Choice| {
            Some(Fonts { regular: Face::load(f.family, false)?, bold: Face::load(&format!("{}:bold", f.family), true)?, id: 0 })
        };
        let all: Vec<Fonts> = yggdrasil_conf::fonts::SANS.iter().filter_map(named).chain([own]).collect();
        for (taken, home_stays, normal_next) in [(true, true, true), (true, true, false), (false, true, true), (true, false, true)] {
            let n = notice(&Older { taken: taken.then_some(1_798_484_709), home_stays, normal_next });
            for (font, zoom) in all.iter().flat_map(|f| [(f, 1.0), (f, yggdrasil_conf::PANEL_ZOOM_MAX)]) {
                let (title, text) = notify::toast_words(&n, notify::TOAST_LINES, font);
                assert_eq!((title.join(" "), text.join(" ")), (n.summary.clone(), n.body.clone()), "all of it, in {text:?}");
                let room = (notify::TOAST_RIGHT - notify::TOAST_LEFT) * zoom;
                assert!(text.iter().all(|line| text_width(&font.regular, 12.0 * zoom, line) <= room + 1.0), "{zoom}: {text:?}");
            }
        }
    }

    #[test]
    fn the_notice_says_what_settings_says_and_waits_for_its_answer() {
        let n = notice(&is().unwrap());
        assert!(is_one(&n) && n.asks.is_some() && n.body == is().unwrap().says());
        assert_eq!(notify::toast_actions(&n).iter().map(|(_, l)| l.as_str()).collect::<Vec<_>>(), ["Restart", "Later"]);
        assert!(matches!(n.row_act(), notify::NAct::Row(_)), "a click beside the buttons does nothing");
    }
}

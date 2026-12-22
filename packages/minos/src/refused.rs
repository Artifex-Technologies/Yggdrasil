//! The pop-up for an archive that Heimdall's file guard refused to unpack: it names the archive and the reason in plain words.
//! It is the one place the reason is shown: the transfers list says only "Not unpacked" for it.
//! A bomb that is a size, ratio or entries limit the guard says another run may pass has Allow and Don't allow; Allow runs
//! that one extraction again with `--allow-large` and is never remembered (the next archive asks again, and so does this one
//! next time). Every other refusal (a name that escapes, a trick, a file the checks refused, a damaged archive) shows only the
//! reason with OK. The guard has removed everything it wrote and Minos its staging folder, so Don't allow leaves nothing.

use std::collections::VecDeque;

use eframe::egui::{self, vec2, Align2, Key, RichText};
use minos_core::archive::Refusal;

use crate::transfers::ExtractSpec;

/// The refusals waiting for an answer, the first one shown.
#[derive(Default)]
pub struct Refusals {
    q: VecDeque<(ExtractSpec, Refusal)>,
}

/// What the person chose.
pub enum Answer {
    /// Allow: the same extraction again, with `--allow-large`.
    Allow(ExtractSpec),
    /// Don't allow, or OK: nothing more happens; the archive's file name.
    Dismissed(String),
}

fn archive_name(spec: &ExtractSpec) -> String {
    spec.archive.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| spec.archive.display().to_string())
}

impl Refusals {
    pub fn push(&mut self, spec: ExtractSpec, refusal: Refusal) {
        self.q.push_back((spec, refusal));
    }

    /// The one being asked about: the archive's name, the reason in plain words, and whether Allow is offered.
    pub fn current(&self) -> Option<(String, String, bool)> {
        self.q.front().map(|(s, r)| (archive_name(s), r.plain(), r.can_allow()))
    }

    /// Answers the one being asked about. Allow counts only when Allow was offered.
    pub fn answer(&mut self, allow: bool) -> Option<Answer> {
        let (mut spec, r) = self.q.pop_front()?;
        if allow && r.can_allow() {
            spec.allow_large = true;
            Some(Answer::Allow(spec))
        } else {
            Some(Answer::Dismissed(archive_name(&spec)))
        }
    }

    /// Shows the pop-up for the first refusal, in the middle of the window.
    pub fn show(&mut self, ctx: &egui::Context) -> Option<Answer> {
        let (name, reason, can_allow) = self.current()?;
        let mut choice: Option<bool> = None;
        egui::Window::new(format!("Not unpacked: {name}"))
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
            .default_width(400.0)
            .show(ctx, |ui| {
                ui.set_max_width(400.0);
                ui.label(RichText::new(&name).strong());
                ui.add_space(4.0);
                ui.label(format!("{reason}."));
                ui.add_space(4.0);
                ui.label(RichText::new("Heimdall stopped it and nothing was unpacked.").small());
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if can_allow {
                        if ui.button("Allow").clicked() {
                            choice = Some(true);
                        }
                        if ui.button("Don't allow").clicked() {
                            choice = Some(false);
                        }
                    } else if ui.button("OK").clicked() {
                        choice = Some(false);
                    }
                });
            });
        if choice.is_none() && ctx.input(|i| i.key_pressed(Key::Escape)) {
            choice = Some(false);
        }
        self.answer(choice?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn refusal(kind: &str, limit: Option<&str>, allowable: bool) -> Refusal {
        Refusal {
            kind: kind.into(),
            limit: limit.map(Into::into),
            value: 7_730_941_133,
            max: 512 << 20,
            allowable,
            why: "it unpacks to more than 512 MiB in all".into(),
            listed: None,
        }
    }

    fn spec(name: &str) -> ExtractSpec {
        ExtractSpec { archive: format!("/x/{name}").into(), dest: "/x/out".into(), inner: String::new(), here: false, allow_large: false }
    }

    #[test]
    fn a_size_bomb_names_the_archive_and_offers_allow() {
        let mut a = Refusals::default();
        a.push(spec("big.zip"), refusal("bomb", Some("size"), true));
        let (name, why, allow) = a.current().unwrap();
        assert_eq!(name, "big.zip");
        assert_eq!(why, "This archive is over the 512 MiB limit");
        assert!(allow);
    }

    #[test]
    fn allow_runs_it_again_with_the_flag_and_is_not_remembered() {
        let mut a = Refusals::default();
        a.push(spec("big.zip"), refusal("bomb", Some("size"), true));
        let Some(Answer::Allow(s)) = a.answer(true) else { panic!("allowed") };
        assert!(s.allow_large && s.archive.ends_with("big.zip"));
        assert!(a.current().is_none());
        // the original spec is unchanged for the next time: a new refusal asks again
        a.push(spec("big.zip"), refusal("bomb", Some("size"), true));
        assert!(a.current().unwrap().2);
        assert!(matches!(a.answer(false), Some(Answer::Dismissed(n)) if n == "big.zip"));
    }

    #[test]
    fn only_a_limit_the_guard_says_is_allowable_gets_allow() {
        for (r, offered) in [
            (refusal("bomb", Some("ratio"), true), true),
            (refusal("bomb", Some("entries"), true), true),
            (refusal("bomb", Some("file-size"), true), true),
            (refusal("bomb", Some("file-size"), false), false),
            (refusal("bomb", Some("size"), false), false),
            (refusal("bomb", Some("entries"), false), false),
            (refusal("bomb", None, true), false),
            (refusal("escape", None, true), false),
            (refusal("trick", Some("size"), true), false),
            (refusal("scan", None, false), false),
            (refusal("other", None, false), false),
        ] {
            let mut a = Refusals::default();
            a.push(spec("x.zip"), r);
            assert_eq!(a.current().unwrap().2, offered);
            // answering Allow where it is not offered does not run anything
            assert_eq!(matches!(a.answer(true), Some(Answer::Allow(_))), offered);
        }
    }

    #[test]
    fn the_reasons_are_in_plain_words() {
        let mut r = refusal("bomb", Some("ratio"), true);
        (r.value, r.max) = (900, 100);
        assert_eq!(r.plain(), "This archive unpacks to more than 100 times its own size");
        let mut r = refusal("bomb", Some("entries"), true);
        (r.value, r.max) = (2_000_000, 1_000_000);
        assert_eq!(r.plain(), "This archive holds more than the 1000000 files and folders allowed");
        let mut r = refusal("escape", None, false);
        r.why = "a name leaves the folder (zip slip).".into();
        assert!(r.plain().starts_with("This archive has a name that would unpack outside its folder"), "{}", r.plain());
    }
}

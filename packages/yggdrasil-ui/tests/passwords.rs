//! Every password box of ours is `widgets::password`: it keeps no undo history (YGG-772).

use eframe::egui::{self, Event, Key, Modifiers, TextEdit};
use yggdrasil_ui::widgets::password;

/// One picture of a window with the box, `text` in it, at `time` seconds.
fn picture(ctx: &egui::Context, text: &mut String, time: f64, events: Vec<Event>, plain: bool) {
    let input = egui::RawInput { time: Some(time), events, ..Default::default() };
    let mut out = ctx.run_ui(input, |ui| {
        let field = TextEdit::singleline(text);
        let resp = if plain { ui.add(field) } else { password(ui, field) };
        resp.request_focus();
    });
    out.textures_delta.clear();
}

/// What stands in a box that is emptied after a password was in it, once Ctrl+Z was pressed.
fn after_undo(plain: bool) -> String {
    let ctx = egui::Context::default();
    let mut text = String::new();
    picture(&ctx, &mut text, 0.0, vec![], plain);
    picture(&ctx, &mut text, 0.1, vec![Event::Text("made up".into())], plain);
    assert_eq!(text, "made up");
    picture(&ctx, &mut text, 5.0, vec![], plain);
    // (closed, and opened for something else)
    text.clear();
    picture(&ctx, &mut text, 10.0, vec![], plain);
    let modifiers = Modifiers { ctrl: true, command: true, ..Default::default() };
    let undo = Event::Key { key: Key::Z, physical_key: None, pressed: true, repeat: false, modifiers };
    picture(&ctx, &mut text, 10.1, vec![undo], plain);
    text
}

#[test]
fn ctrl_z_brings_no_password_back() {
    assert_eq!(after_undo(true), "made up", "a box for text has a history");
    assert_eq!(after_undo(false), "");
}

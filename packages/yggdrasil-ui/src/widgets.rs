//! Small controls more than one app draws the same way.

use eframe::egui::{self, vec2, Color32, CornerRadius, Sense};

use crate::theme::Palette;

/// An on/off switch (the track in the accent colour when on); its response is marked changed when it was flipped.
///
/// To screen readers it is a switch that says whether it is on. Its name is the row's around it (Settings' `ui::row` names
/// the controls in it after its title, as `egui::Ui::name_inputs` does) or one the caller gives
/// (`Response::labelled_by`, `Response::accessible_name`). Nothing of this is done while no screen reader listens.
pub fn switch(ui: &mut egui::Ui, pal: &Palette, on: &mut bool) -> egui::Response {
    let (rect, mut resp) = ui.allocate_exact_size(vec2(44.0, 24.0), Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    let state = *on;
    // no name of its own: an empty one would hide the row's
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Switch, ui.is_enabled(), state, ""));
    let t = ui.ctx().animate_bool(resp.id, *on);
    let track = if *on { pal.accent } else { pal.hover };
    ui.painter().rect_filled(rect, CornerRadius::same(12), track);
    let x = egui::lerp(rect.left() + 12.0..=rect.right() - 12.0, t);
    ui.painter().circle_filled(egui::pos2(x, rect.center().y), 9.0, if *on { pal.on_accent() } else { Color32::WHITE });
    resp
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The accessibility tree of one frame of `draw`, as a screen reader would get it (AccessKit on).
    fn tree(ctx: &egui::Context, draw: impl FnMut(&mut egui::Ui)) -> Vec<(egui::accesskit::NodeId, egui::accesskit::Node)> {
        ctx.enable_accesskit();
        let mut draw = draw;
        let mut out = ctx.run_ui(Default::default(), |ui| draw(ui));
        out.textures_delta.clear();
        out.platform_output.accesskit_update.expect("AccessKit is on").nodes
    }

    #[test]
    fn a_switch_is_a_named_switch_with_its_state() {
        let ctx = egui::Context::default();
        let pal = crate::theme::palette(true);
        for on in [false, true] {
            let mut v = on;
            let nodes = tree(&ctx, |ui| {
                ui.name_inputs("Night Light", |ui| switch(ui, &pal, &mut v));
            });
            let sw: Vec<_> = nodes.iter().filter(|(_, n)| n.role() == egui::accesskit::Role::Switch).collect();
            assert_eq!(sw.len(), 1, "one switch");
            let n = &sw[0].1;
            assert_eq!(n.label(), Some("Night Light"), "named after the row");
            let want = if on { egui::accesskit::Toggled::True } else { egui::accesskit::Toggled::False };
            assert_eq!(n.toggled(), Some(want), "on or off");
            assert!(n.supports_action(egui::accesskit::Action::Click), "a reader can flip it");
        }
    }

    #[test]
    fn without_a_reader_nothing_is_built() {
        let ctx = egui::Context::default();
        let pal = crate::theme::palette(true);
        let mut v = true;
        let mut out = ctx.run_ui(Default::default(), |ui| {
            ui.name_inputs("Night Light", |ui| switch(ui, &pal, &mut v));
        });
        out.textures_delta.clear();
        assert!(out.platform_output.accesskit_update.is_none(), "no tree while no screen reader listens");
    }
}

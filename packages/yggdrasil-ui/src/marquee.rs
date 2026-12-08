//! A line of text that scrolls when it does not fit its space (a marquee), as the player's video title in its top bar.
//!
//! Text that fits stands still. Text that does not is clipped to its space, waits `WAIT` seconds at its start, then moves left
//! at `SPEED` points a second until its start comes round again after a gap (`GAP`), and waits again. It stops while the
//! pointer is over it, and while the window is minimized or hidden; when it was not drawn (a bar that hides) it starts again
//! from its start. With reduced motion (Settings > Accessibility) it does not move: it ends in an ellipsis and its tooltip
//! has the whole text. To screen readers it is always the whole text.
//!
//! Light: the window is woken only while the text moves, once for every pixel it moves (about 30 times a second), and once at
//! the end of a wait; never while it fits, waits under the pointer, is still or is not drawn.

use eframe::egui::{self, pos2, vec2, Color32, FontId, Sense};

/// How long the text stands at its start before it moves, and between rounds, in seconds.
pub const WAIT: f64 = 2.0;
/// How fast it moves, in points a second.
pub const SPEED: f32 = 30.0;
/// The space between the end of the text and its start coming round again, in points.
pub const GAP: f32 = 48.0;
/// The most one frame moves the text on (beyond what was left of a wait): after a time the window was not drawn, the text
/// goes on from where it was instead of jumping.
const MAX_STEP: f64 = 0.1;

/// Where the text is after `elapsed` seconds of moving time, for a round of `travel` points (the text's width and the gap):
/// how far it has moved left (0 while it waits at its start), and how long until it moves again (0 while it moves).
pub fn offset_at(elapsed: f64, travel: f32) -> (f32, f64) {
    if travel <= 0.0 {
        return (0.0, f64::INFINITY);
    }
    let round = WAIT + f64::from(travel) / f64::from(SPEED);
    let t = elapsed.max(0.0) % round;
    if t < WAIT {
        (0.0, WAIT - t)
    } else {
        ((((t - WAIT) * f64::from(SPEED)) as f32).min(travel), 0.0)
    }
}

/// The moving time after a frame `dt` seconds after the last one: on by `dt`, but never more than what was left of a wait
/// plus `MAX_STEP`.
pub fn advance(elapsed: f64, dt: f64, travel: f32) -> f64 {
    let (_, wait) = offset_at(elapsed, travel);
    elapsed + dt.clamp(0.0, wait + MAX_STEP)
}

/// What a marquee keeps between frames.
#[derive(Clone, Copy)]
struct Run {
    /// The text it was showing (a new text starts again).
    text: egui::Id,
    elapsed: f64,
    /// The input time of the last frame it was drawn in, and that frame's pass.
    time: f64,
    pass: u64,
}

/// `text` in `font` and `color`, at most `max_width` wide; scrolls when it does not fit (see the module's notes).
pub fn marquee(ui: &mut egui::Ui, text: &str, font: FontId, color: Color32, max_width: f32) -> egui::Response {
    show(ui, text, font, color, max_width, crate::theme::reduce_motion())
}

fn show(ui: &mut egui::Ui, text: &str, font: FontId, color: Color32, max_width: f32, still: bool) -> egui::Response {
    let max_width = max_width.max(0.0);
    let galley = ui.painter().layout_no_wrap(text.to_owned(), font.clone(), color);
    let size = galley.size();
    let (rect, resp) = ui.allocate_exact_size(vec2(size.x.min(max_width), size.y), Sense::hover());
    let enabled = ui.is_enabled();
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, enabled, text));
    if size.x <= max_width {
        ui.painter().galley(rect.min, galley, color);
        return resp;
    }
    let painter = ui.painter_at(rect);
    // reduced motion, or no room to show any of it moving
    if still || rect.width() < 1.0 {
        let mut job = egui::text::LayoutJob::simple_singleline(text.to_owned(), font, color);
        job.wrap = egui::text::TextWrapping::truncate_at_width(max_width);
        painter.galley(rect.min, painter.layout_job(job), color);
        return resp.on_hover_text(text);
    }

    let travel = size.x + GAP;
    let ctx = ui.ctx().clone();
    let (now, hidden) = ui.input(|i| (i.time, i.viewport().minimized == Some(true) || i.viewport().occluded == Some(true)));
    let pass = ctx.cumulative_pass_nr();
    let text_id = egui::Id::unique(text);
    let fresh = Run { text: text_id, elapsed: 0.0, time: now, pass };
    let mut run =
        ui.data(|d| d.get_temp::<Run>(resp.id)).filter(|r| r.text == text_id && pass.saturating_sub(r.pass) <= 1).unwrap_or(fresh);
    let paused = hidden || resp.hovered();
    if !paused {
        run.elapsed = advance(run.elapsed, now - run.time, travel);
    }
    run.time = now;
    run.pass = pass;
    ui.data_mut(|d| d.insert_temp(resp.id, run));

    let (off, next) = offset_at(run.elapsed, travel);
    let x = rect.left() - off;
    painter.galley(pos2(x, rect.top()), galley.clone(), color);
    painter.galley(pos2(x + travel, rect.top()), galley, color);
    if !paused {
        // while it moves, a frame for each pixel it moves; while it waits, one when the wait is over
        let step = if next > 0.0 { next as f32 } else { 1.0 / (SPEED * ctx.pixels_per_point()) };
        ctx.request_repaint_after_secs(step);
    }
    resp
}

#[cfg(test)]
mod tests {
    use super::*;

    const TRAVEL: f32 = 300.0;

    #[test]
    fn it_waits_at_its_start_then_moves_at_its_speed() {
        assert_eq!(offset_at(0.0, TRAVEL), (0.0, WAIT));
        assert_eq!(offset_at(1.5, TRAVEL), (0.0, WAIT - 1.5));
        let (off, next) = offset_at(WAIT + 1.0, TRAVEL);
        assert!((off - SPEED).abs() < 0.01 && next == 0.0, "{off} {next}");
        let (off, _) = offset_at(WAIT + 4.0, TRAVEL);
        assert!((off - 4.0 * SPEED).abs() < 0.01);
    }

    #[test]
    fn a_round_ends_where_it_began_and_waits_again() {
        let round = WAIT + f64::from(TRAVEL / SPEED);
        let (off, _) = offset_at(round - 0.001, TRAVEL);
        assert!(off <= TRAVEL && off > TRAVEL - 0.1, "{off}");
        assert_eq!(offset_at(round, TRAVEL), (0.0, WAIT));
        assert_eq!(offset_at(round + 0.5, TRAVEL).0, 0.0);
        let (a, _) = offset_at(WAIT + 3.0, TRAVEL);
        let (b, _) = offset_at(round + WAIT + 3.0, TRAVEL);
        assert!((a - b).abs() < 0.01, "every round is the same");
    }

    #[test]
    fn nothing_to_travel_never_moves() {
        assert_eq!(offset_at(10.0, 0.0), (0.0, f64::INFINITY));
        assert_eq!(advance(10.0, 5.0, 0.0), 15.0);
    }

    #[test]
    fn a_long_gap_between_frames_is_not_a_jump() {
        // in the wait: at most what is left of it, plus one step
        assert_eq!(advance(0.0, 60.0, TRAVEL), WAIT + MAX_STEP);
        assert_eq!(advance(0.5, 0.25, TRAVEL), 0.75);
        // moving: at most one step
        assert_eq!(advance(WAIT + 1.0, 60.0, TRAVEL), WAIT + 1.0 + MAX_STEP);
        assert_eq!(advance(WAIT + 1.0, 0.033, TRAVEL), WAIT + 1.0 + 0.033);
        // a clock that went back never moves it back
        assert_eq!(advance(3.0, -1.0, TRAVEL), 3.0);
    }

    /// A few frames of `show` (a new context's first ones are drawn again anyway); after the last, the text screen readers get (a
    /// label's text is its value) and whether the window asked to be drawn again.
    fn frame(ctx: &egui::Context, text: &str, width: f32, still: bool) -> (Option<String>, bool) {
        ctx.enable_accesskit();
        let run = || {
            let mut out = ctx.run_ui(Default::default(), |ui| {
                show(ui, text, FontId::proportional(14.0), Color32::WHITE, width, still);
            });
            out.textures_delta.clear();
            out
        };
        run();
        run();
        let out = run();
        let nodes = out.platform_output.accesskit_update.expect("AccessKit is on").nodes;
        let label = nodes.iter().find(|(_, n)| n.role() == egui::accesskit::Role::Label).and_then(|(_, n)| n.value().map(str::to_owned));
        let again = out.viewport_output.values().any(|v| v.repaint_delay < std::time::Duration::from_secs(60));
        (label, again)
    }

    #[test]
    fn screen_readers_get_the_whole_text_and_only_a_long_one_wakes_the_window() {
        let long = "A rather long title of a video that will never fit in this little space";
        let ctx = egui::Context::default();
        assert_eq!(frame(&ctx, long, 80.0, false), (Some(long.to_owned()), true), "too long: it moves");
        let ctx = egui::Context::default();
        assert_eq!(frame(&ctx, long, 80.0, true), (Some(long.to_owned()), false), "reduced motion: still");
        let ctx = egui::Context::default();
        assert_eq!(frame(&ctx, "Short", 400.0, false), (Some("Short".to_owned()), false), "it fits: still");
    }
}

//! App history's "What was busy": the record (record.rs) as bars over time, and the programs of the chosen moment (YGG-794).

use super::*;
use record::{clock, Bars, Busy, Kept, Moment, View, SPANS};

pub fn days(d: u32) -> String {
    if d == 1 {
        "1 day".into()
    } else {
        format!("{d} days")
    }
}

/// "Today, 11:42", "Wed 30 Dec, 11:40 to 11:50".
fn when(from: i64, secs: i64, now: i64, h24: bool) -> String {
    let time = |t| clock(t, if h24 { c"%H:%M" } else { c"%-I:%M %p" }, false);
    let day = |t| clock(t, c"%a %-d %b", false);
    let day = if day(from) == day(now) { "Today".to_string() } else { day(from) };
    match secs {
        60 => format!("{day}, {}", time(from)),
        _ => format!("{day}, {} to {}", time(from), time(from + secs)),
    }
}

/// Every so many seconds by the clock on the wall, from before `from` to `end`: still at whole hours, or midnights, after the clocks
/// were changed. `shift` is how far that clock is ahead of UTC at a time.
fn ticks(from: i64, end: i64, every: i64, shift: impl Fn(i64) -> i64) -> Vec<i64> {
    let first = shift(from);
    let wall = (0..).map(|n| ((from + first).div_euclid(every) + n) * every);
    wall.map(|t| t - shift(t - first)).take_while(|t| *t < end).collect()
}

/// What the whole computer did then.
fn whole(m: &Moment) -> String {
    let gpu = m.gpu.map(|g| format!(", GPU {g:.0}%")).unwrap_or_default();
    let gpu_mem = m.gpu_mem.map(|(used, all)| format!(", GPU memory {} of {}", gib(used), gib(all))).unwrap_or_default();
    let rest = format!(
        "Processor {:.0}%, memory {} of {}, disk {}, network {} in and {} out",
        m.cpu,
        gib(m.mem),
        gib(m.mem_all),
        rate(m.disk),
        bits(m.net.0),
        bits(m.net.1)
    );
    rest + &gpu + &gpu_mem
}

fn sorted(mut v: Vec<Busy>, by: (Col, bool)) -> Vec<Busy> {
    v.sort_by(|a, b| {
        let name = |b: &Busy| b.name.to_lowercase();
        let o = match by.0 {
            Col::Cpu => a.cpu.total_cmp(&b.cpu),
            Col::Mem => a.mem.cmp(&b.mem),
            Col::Disk => a.disk.total_cmp(&b.disk),
            Col::Gpu => a.gpu.unwrap_or(-1.0).total_cmp(&b.gpu.unwrap_or(-1.0)),
            Col::GpuMem => a.gpu_mem.cmp(&b.gpu_mem),
            _ => name(a).cmp(&name(b)),
        };
        if by.1 { o.reverse() } else { o }.then_with(|| name(a).cmp(&name(b)))
    });
    v
}

impl App {
    /// Which half of App history is shown: the record's, once there is one, or the one chosen.
    pub fn what_was_busy(&self, data: &Data) -> bool {
        self.busy_shown.unwrap_or(data.record.as_ref().is_some_and(|k| k.on))
    }

    /// App history: what the programs used since they started, or what the record has.
    pub fn history(&mut self, ui: &mut egui::Ui, pal: &Palette, data: &Data, acts: &mut Vec<Act>) {
        let kept = data.record.as_ref();
        let busy = self.what_was_busy(data);
        self.shared.record_page.store(busy, Ordering::Relaxed);
        ui.horizontal(|ui| {
            ui.set_min_height(28.0);
            ui.spacing_mut().item_spacing.x = 4.0;
            for (which, words) in [(false, "Since they started"), (true, "What was busy")] {
                let words_on = tab_words(ui, words, if which == busy { pal.text } else { pal.dim });
                let (rect, resp) = ui.allocate_exact_size(vec2(words_on.size().x + 18.0, 26.0), Sense::click());
                if which == busy || resp.hovered() {
                    ui.painter().rect_filled(rect, CornerRadius::same(8), if which == busy { pal.select } else { pal.hover });
                }
                ui.painter().galley(rect.center() - words_on.size() / 2.0, words_on, pal.text);
                table::one_of(&resp, egui::Role::Tab, which == busy, words);
                if resp.clicked() {
                    self.busy_shown = Some(which);
                }
            }
            let Some(kept) = kept.filter(|_| busy) else { return };
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let mut on = kept.on;
                if widgets::switch(ui, pal, &mut on).accessible_name("Keep a record").changed() {
                    // (also the page that opened by itself because the record is on stays)
                    self.busy_shown = Some(true);
                    acts.push(Act::Record(on));
                }
                ui.label("Keep a record");
            });
        });
        ui.add_space(6.0);
        if !busy {
            return self.since_start(ui, pal, data);
        }
        let Some(kept) = kept else {
            ui.label(RichText::new("Reading...").color(pal.dim));
            return;
        };
        if !kept.on && kept.bytes == 0 {
            ui.add_space(6.0);
            let about = "With a record you can see later which programs were busy. Once a minute it writes down how busy \
                         the computer was and the names of the programs that used the most. It never holds window titles or addresses, \
                         and it stays on this computer.";
            ui.add(egui::Label::new(RichText::new(about).color(pal.dim)).wrap());
            return;
        }
        self.record_bar(ui, kept, acts);
        ui.add_space(6.0);
        let bars = &*kept.bars;
        let Some(at) = self.bars(ui, pal, kept, bars) else {
            ui.add_space(6.0);
            let why = match kept.bytes {
                0 => "Nothing was recorded yet. A minute is added at the end of every minute.",
                _ if kept.on && self.view == View::default() => "Nothing was recorded in the last hour. Choose a longer time to see more.",
                _ => "Nothing was recorded in this time.",
            };
            ui.label(RichText::new(why).color(pal.dim));
            return;
        };
        ui.add_space(8.0);
        let title = when(bars.begins(at), bars.secs, kept.now, kept.clock_24h);
        ui.horizontal(|ui| {
            ui.label(RichText::new(title).size(15.0).strong());
            if bars.secs > 60 && ui.button("Look closer").on_hover_text("This time in shorter bars, down to single minutes").clicked() {
                self.wider.push(self.view);
                let begins = bars.begins(at);
                self.show_part(self.view.closer(begins), Some(begins + bars.secs / 2));
            }
        });
        let Some(m) = &bars.all[at] else {
            ui.label(RichText::new("Nothing was recorded then: the computer was off or asleep, or the record was.").color(pal.dim));
            return;
        };
        ui.add(egui::Label::new(RichText::new(whole(m)).color(pal.dim)).wrap());
        ui.add_space(4.0);
        self.busy_table(ui, pal, m, bars.gpu());
    }

    fn show_part(&mut self, view: View, moment: Option<i64>) {
        (self.view, self.moment) = (view, moment);
        *self.shared.view.lock().unwrap() = view;
        self.refresh();
    }

    /// Which part of the record is shown, how long it is kept, and its end.
    fn record_bar(&mut self, ui: &mut egui::Ui, kept: &Kept, acts: &mut Vec<Act>) {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            // (looked at closer, it is still a part of this)
            let first = self.wider.first().unwrap_or(&self.view).hours;
            let mut hours = first;
            let words = SPANS.iter().find(|s| s.1 == hours).map_or("", |s| s.0);
            let spans = egui::ComboBox::from_id_salt("span").selected_text(words).show_ui(ui, |ui| {
                // (not further back than it is kept)
                for (name, h) in SPANS.iter().filter(|s| s.1 <= kept.days.max(1) * 24) {
                    ui.selectable_value(&mut hours, *h, *name);
                }
            });
            spans.response.accessible_name("Time shown");
            if hours != first {
                self.wider.clear();
                self.show_part(View { hours, end: None }, None);
            }
            if !self.wider.is_empty() && ui.button("Back").on_hover_text("The longer time again").clicked() {
                let view = self.wider.pop().unwrap_or_default();
                self.show_part(view, self.moment);
            }
            ui.add_space(8.0);
            ui.label("Keep");
            let mut chosen = kept.days;
            let list = egui::ComboBox::from_id_salt("days").selected_text(days(kept.days)).show_ui(ui, |ui| {
                for d in record::DAYS {
                    ui.selectable_value(&mut chosen, d, days(d));
                }
            });
            list.response.accessible_name("How long the record is kept");
            if chosen != kept.days {
                acts.push(Act::RecordDays(chosen));
            }
            if kept.bytes > 0 && ui.button("Delete the record").on_hover_text(format!("It takes {}.", human_size(kept.bytes))).clicked() {
                acts.push(Act::DeleteRecord);
            }
        });
    }

    /// The processor as bars, memory as a line over them. A click, or the arrow keys, choose a moment: the bar that is chosen.
    fn bars(&mut self, ui: &mut egui::Ui, pal: &Palette, kept: &Kept, bars: &Bars) -> Option<usize> {
        let t = front::tones(pal);
        let at = bars.at(self.moment);
        ui.horizontal(|ui| {
            for (color, words) in [(t.cpu, "Processor"), (t.mem, "Memory")] {
                let (r, _) = ui.allocate_exact_size(vec2(8.0, 12.0), Sense::hover());
                ui.painter().circle_filled(r.center(), 3.5, color);
                ui.label(RichText::new(words).size(12.0).color(pal.dim));
            }
        });
        // (lower in a low window: some programs are to be seen under them)
        let high = (ui.available_height() - 210.0).clamp(56.0, 120.0);
        let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), high), Sense::click_and_drag());
        let p = ui.painter().with_clip_rect(rect);
        p.rect_filled(rect, CornerRadius::same(8), pal.field);
        for i in 1..4 {
            p.hline(rect.x_range(), rect.top() + rect.height() * i as f32 / 4.0, Stroke::new(1.0, pal.border.gamma_multiply(0.5)));
        }
        let step = rect.width() / bars.all.len() as f32;
        let place = |i: usize| rect.left() + step * i as f32;
        let up = |x: f32| rect.bottom() - (rect.height() - 6.0) * (x / 100.0).clamp(0.0, 1.0);
        let over = resp.hover_pos().map(|q| (((q.x - rect.left()) / step) as usize).min(bars.all.len() - 1));
        let mut before: Option<egui::Pos2> = None;
        for (i, m) in bars.all.iter().enumerate() {
            let column = Rect::from_x_y_ranges(place(i)..=place(i + 1), rect.y_range());
            if Some(i) == at {
                p.rect_filled(column, CornerRadius::ZERO, pal.select);
            } else if Some(i) == over {
                p.rect_filled(column, CornerRadius::ZERO, pal.hover);
            }
            let Some(m) = m else {
                before = None;
                continue;
            };
            // (a bar at rest is still seen: something was recorded)
            let bar = Rect::from_min_max(pos2(column.left() + step * 0.12, up(m.cpu).min(rect.bottom() - 1.5)), column.right_bottom());
            p.rect_filled(
                bar.with_max_x(column.right() - step * 0.12),
                CornerRadius::ZERO,
                if Some(i) == at { t.cpu } else { t.cpu.gamma_multiply(0.6) },
            );
            let mem = pos2(column.center().x, up(m.mem as f32 / m.mem_all.max(1) as f32 * 100.0));
            p.line_segment([before.unwrap_or(mem - vec2(step * 0.4, 0.0)), mem], Stroke::new(1.5, t.mem));
            before = Some(mem);
        }
        self.times(ui, pal, rect, kept, bars);
        let words = |i: usize| when(bars.begins(i), bars.secs, kept.now, kept.clock_24h);
        let said = at.and_then(|i| Some(format!("{}. {}", words(i), whole(bars.all[i].as_ref()?))));
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Slider, true, "Moment"));
        resp.ctx.accesskit_node_builder(resp.id, |node| node.set_value(said.unwrap_or_else(|| "Nothing was recorded".into())));

        let mut to = resp.interact_pointer_pos().and(over).filter(|_| resp.clicked() || resp.dragged());
        if resp.clicked() || resp.drag_started() {
            resp.request_focus();
        }
        if resp.has_focus() {
            let keys = egui::EventFilter { horizontal_arrows: true, ..Default::default() };
            ui.memory_mut(|m| m.set_focus_lock_filter(resp.id, keys));
            let key = |k| ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, k));
            for (k, right) in [(egui::Key::ArrowLeft, false), (egui::Key::ArrowRight, true)] {
                if key(k) {
                    to = at.and_then(|i| bars.beside(i, right));
                }
            }
            if key(egui::Key::Home) {
                to = bars.all.iter().position(Option::is_some);
            }
            if key(egui::Key::End) {
                to = bars.all.iter().rposition(Option::is_some);
            }
        }
        if let Some(i) = to {
            // (the newest one goes on with the time)
            self.moment = (Some(i) != bars.at(None)).then(|| bars.begins(i));
            ui.ctx().request_repaint();
        }
        if let Some(i) = over {
            let m = bars.all[i].as_ref().map_or("Nothing was recorded".to_string(), |m| format!("Processor {:.0}%", m.cpu));
            resp.on_hover_text_at_pointer(format!("{}\n{m}", words(i)));
        }
        at
    }

    /// The times under the bars, as many as there is room for.
    fn times(&self, ui: &mut egui::Ui, pal: &Palette, rect: Rect, kept: &Kept, bars: &Bars) {
        let (row, _) = ui.allocate_exact_size(vec2(rect.width(), 14.0), Sense::hover());
        let hours = kept.view.hours;
        let days = hours > 24;
        let form = match (days, kept.clock_24h) {
            (true, _) => c"%-d %b",
            (_, true) => c"%H:%M",
            _ => c"%-I:%M %p",
        };
        // (whole hours, or midnights, where the computer is)
        let every = match hours {
            0..=1 => 600,
            2..=4 => 1800,
            5..=6 => 3600,
            7..=12 => 2 * 3600,
            13..=24 => 3 * 3600,
            25..=168 => 86_400,
            169..=720 => 5 * 86_400,
            _ => 15 * 86_400,
        };
        let shift = |t: i64| -> i64 {
            let mut tm: libc::tm = unsafe { std::mem::zeroed() };
            unsafe { libc::localtime_r(&t, &mut tm) };
            tm.tm_gmtoff
        };
        let end = bars.from + bars.secs * bars.all.len() as i64;
        let mut free = row.left();
        for t in ticks(bars.from, end, every, shift) {
            let x = rect.left() + rect.width() * (t - bars.from) as f32 / (end - bars.from) as f32;
            let words = ui.painter().layout_no_wrap(clock(t, form, false), FontId::proportional(11.0), pal.dim);
            let left = x - words.size().x / 2.0;
            if left >= free && left + words.size().x <= row.right() {
                ui.painter().vline(x, rect.bottom()..=rect.bottom() + 3.0, Stroke::new(1.0, pal.dim));
                free = left + words.size().x + 14.0;
                ui.painter().galley(pos2(left, row.top() + 2.0), words, pal.dim);
            }
        }
    }

    fn busy_table(&mut self, ui: &mut egui::Ui, pal: &Palette, m: &Moment, gpu: (bool, bool)) {
        // (with a card's columns everything still fits the smallest window)
        let narrow = ui.available_width() < 700.0;
        let wide = |usual: f32, least: f32| if narrow { least } else { usual };
        let mut cols = vec![
            c(Col::Name, "Name", 0.0, false),
            c(Col::Cpu, "CPU", wide(100.0, 72.0), true),
            c(Col::Mem, "Memory", wide(120.0, 92.0), true),
            c(Col::Disk, "Disk", wide(120.0, 88.0), true)
                .tip("Of your own programs: Linux does not say what another account's use, the system's included"),
        ];
        if gpu.0 {
            cols.push(c(Col::Gpu, "GPU", wide(80.0, 62.0), true));
        }
        if gpu.1 {
            cols.push(c(Col::GpuMem, "GPU memory", wide(110.0, 100.0), true));
        }
        header(ui, pal, &cols, Some(&mut self.busy_sort));
        let t = front::tones(pal);
        let all: Vec<Busy> = sorted(m.busy.iter().filter(|b| self.matches(&b.name)).cloned().collect(), self.busy_sort);
        if all.is_empty() {
            ui.add_space(8.0);
            let none = if self.search.is_empty() { "No program used anything worth naming." } else { "No program of that name." };
            ui.label(RichText::new(none).color(pal.dim));
            return;
        }
        let w = widths(&cols, ui.available_width());
        let at = self.sel_busy.as_ref().and_then(|n| all.iter().position(|b| &b.name == n));
        let to = table::lines(
            ui,
            "What was busy",
            ROW_H,
            all.len(),
            at,
            |i| Some(&all[i].name),
            |ui, i, rect, resp| {
                let b = &all[i];
                if at == Some(i) || resp.hovered() {
                    ui.painter().rect_filled(rect, CornerRadius::same(4), if at == Some(i) { pal.select } else { pal.hover });
                }
                let cells = cells(&w, rect);
                for (cell, color, x) in
                    [(1, t.cpu, b.cpu / 100.0), (2, t.mem, b.mem as f32 / m.mem_all.max(1) as f32), (3, t.disk, (b.disk / 100e6) as f32)]
                {
                    ui.painter().rect_filled(cells[cell].shrink2(vec2(1.0, 1.0)), CornerRadius::same(4), front::heat(color, x));
                }
                let r = Rect::from_center_size(pos2(cells[0].left() + 20.0, rect.center().y), vec2(16.0, 16.0));
                let (icon, own) = (self.apps.named(&b.name).map(|a| a.icon.as_str()), b.name.to_lowercase());
                sysicon::paint_app(ui.painter(), r, &icon.into_iter().chain([&*own, "application-x-executable"]).collect::<Vec<_>>());
                cell_text(ui, pal, cells[0].with_min_x(cells[0].left() + 28.0), &b.name, false, None);
                let (cpu, mem, disk) = (format!("{:.1}%", b.cpu), mb(b.mem), rate(b.disk));
                cell_text(ui, pal, cells[1], &cpu, true, None);
                cell_text(ui, pal, cells[2], &mem, true, None);
                cell_text(ui, pal, cells[3], &disk, true, None);
                gpu_cells(ui, pal, &cols, &cells, 4, (b.gpu, "", b.gpu_mem, None), m.gpu_mem.map_or(0, |g| g.1), None);
                table::said(resp, &b.name, at == Some(i), None, || {
                    format!("CPU {cpu}, memory {mem}, disk {disk}") + &gpu_words(b.gpu, b.gpu_mem)
                });
                if resp.clicked() {
                    self.sel_busy = Some(b.name.clone());
                }
            },
        );
        if let Some(i) = to {
            self.sel_busy = Some(all[i].name.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_times_stay_at_midnight_when_the_clocks_change() {
        // Berlin in 2026: summer time ends on October 25 and begins on March 29, each at 01:00 UTC
        const H: i64 = 3600;
        let (ends, begins) = (1_792_890_000, 1_774_746_000);
        for (from, change, before, after) in [(ends - 60 * H, ends, 2 * H, H), (begins - 60 * H, begins, H, 2 * H)] {
            let shift = |t| if t < change { before } else { after };
            let all = ticks(from, from + 7 * 24 * H, 24 * H, shift);
            assert!(all.iter().all(|t| (t + shift(*t)) % (24 * H) == 0), "{all:?}");
            let days: Vec<i64> = all.iter().map(|t| (t + shift(*t)) / (24 * H)).collect();
            assert!(days.windows(2).all(|d| d[1] == d[0] + 1) && (7..=8).contains(&days.len()), "{days:?}");
        }
    }

    #[test]
    fn a_moment_in_words() {
        let now = record::now();
        let words = when(now, 60, now, true);
        assert!(words.starts_with("Today, ") && words.len() == 12, "{words}");
        let words = when(now - 86_400 * 2, 600, now, false);
        assert!(!words.contains("Today") && words.contains(" to ") && words.ends_with('M'), "{words}");
    }
}

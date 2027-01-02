//! Settings > General > Weather: whether the weather follows this computer's location, the place it is for otherwise, and the units.
//! Here only while the weather is installed (packages/weather). It is asked with `yggdrasil-weather place ...`, one JSON answer per
//! call, and makes the same choices as the top bar's card. The network is asked for a place only by the switch (beaconDB) and by
//! Search (Open-Meteo).

use crate::{loading, sys, tools_ui, ui, App, Msg, Page};
use eframe::egui::{self, RichText};
use serde::Deserialize;
use yggdrasil_ui::theme::Palette;

const PROGRAM: &str = "yggdrasil-weather";

/// The program's answer (packages/weather/src/place.rs).
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct Weather {
    /// "auto", "timezone" or "manual"; None when no place could be found at all
    pub mode: Option<String>,
    pub name: Option<String>,
    #[serde(default)]
    pub units: String,
    /// the place that was picked last, also while another choice is in use
    pub chosen: Option<String>,
    #[serde(default)]
    pub said: String,
    #[serde(default)]
    pub failed: bool,
    #[serde(default)]
    pub results: Vec<Found>,
    #[serde(default)]
    pub kp: Kp,
    /// where the official warnings go: "off", "card" or "notify"
    #[serde(default)]
    pub warnings: String,
    /// who warns at this place; None where no such service is asked, or with a weather from before it asked any
    #[serde(default)]
    pub warned_by: Option<String>,
}

const WARNINGS: [&str; 3] = ["off", "card", "notify"];

/// When the top bar shows the Kp index (packages/weather/src/kp.rs): "off", "always" or "from", and from which level.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Kp {
    pub show: String,
    pub from: u8,
}

impl Default for Kp {
    fn default() -> Kp {
        Kp { show: "off".into(), from: 5 }
    }
}

const KP_SHOW: [&str; 3] = ["off", "always", "from"];
/// Each level from 1 on, NOAA's words for the storms.
const KP_LEVELS: [&str; 9] = [
    "1, nearly always",
    "2, quiet",
    "3, slightly unsettled",
    "4, active",
    "5, minor storm",
    "6, moderate storm",
    "7, strong storm",
    "8, severe storm",
    "9, extreme storm",
];

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Found {
    pub name: String,
    pub lat: f64,
    pub lon: f64,
}

impl Weather {
    pub fn follows(&self) -> bool {
        self.mode.as_deref() == Some("auto")
    }

    /// For the row on Date & time: what the weather goes by.
    pub fn short(&self) -> String {
        match (self.follows(), &self.name) {
            (true, _) => "Follows your computer".into(),
            (false, Some(n)) => n.clone(),
            (false, None) => "No place set".into(),
        }
    }
}

/// What the page keeps between two frames.
#[derive(Default)]
pub struct State {
    query: String,
    results: Vec<Found>,
    /// what the last change or search said, and whether it is a failure
    said: Option<(String, bool)>,
    /// a call is under way: the page's choices wait for its answer
    busy: bool,
    /// "Chosen location" was pressed before any place was ever chosen: the search is shown, and nothing has changed yet
    choosing: bool,
}

pub fn installed() -> bool {
    tools_ui::installed(PROGRAM)
}

pub fn ask(args: &[&str]) -> Result<Weather, String> {
    let all: Vec<&str> = std::iter::once("place").chain(args.iter().copied()).collect();
    let text = sys::run(PROGRAM, &all).ok_or("The weather service isn't responding.")?;
    serde_json::from_str(&text).map_err(|_| "Settings couldn't read the weather service's answer. Update both apps.".into())
}

/// The page's own reading, and the row on Date & time.
pub fn load() -> Option<Weather> {
    installed().then(|| ask(&[]).unwrap_or_default())
}

impl App {
    /// A choice or a search, on a thread of its own.
    fn ask_weather(&mut self, ctx: &egui::Context, args: Vec<String>) {
        self.weather.busy = true;
        self.weather.said = None;
        let (tx, ctx) = (self.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(Msg::WeatherAnswer(ask(&args.iter().map(String::as_str).collect::<Vec<_>>())));
            ctx.request_repaint();
        });
    }

    pub(crate) fn weather_answered(&mut self, answer: Result<Weather, String>) {
        let st = &mut self.weather;
        st.busy = false;
        match answer {
            Ok(w) => {
                st.results = w.results.clone();
                st.said = (!w.said.is_empty()).then(|| (w.said.clone(), w.failed));
                if !w.failed && w.results.is_empty() {
                    st.choosing = false;
                }
                if let Some(t) = &mut self.data.time {
                    t.weather = Some(w.clone());
                }
                self.data.weather = Some(w);
            }
            Err(e) => st.said = Some((e, true)),
        }
    }

    pub(crate) fn page_weather(&mut self, ui: &mut egui::Ui, pal: &Palette, ctx: &egui::Context) {
        let Some(w) = self.data.weather.clone() else { return loading(ui) };
        let mut call: Option<Vec<String>> = None;
        let words = |t: &[&str]| Some(t.iter().map(|s| s.to_string()).collect());
        let st = &mut self.weather;
        let mut follows = w.follows();
        ui::group(ui, pal, Some("Location"), |ui| {
            let sub =
                "Based only on your IP address, looked up at beaconDB every few hours. Nearby Wi-Fi networks aren't used. Nothing is looked up \
                 while a VPN is on.";
            ui::row(ui, pal, true, "Use your computer's location", Some(sub), |ui| {
                if ui::switch(ui, pal, &mut follows).changed() && !st.busy {
                    // off: back to the place that was chosen once, else to the time zone's
                    call = words(&[if follows {
                        "auto"
                    } else if w.chosen.is_some() {
                        "chosen"
                    } else {
                        "timezone"
                    }]);
                }
            });
            if w.follows() {
                if let Some(n) = &w.name {
                    ui::row(ui, pal, false, "Place", Some("Approximate: the city or region"), |ui| {
                        ui.label(RichText::new(n).color(pal.dim));
                    });
                }
                return;
            }
            let chosen = w.mode.as_deref() == Some("manual") || st.choosing;
            let name = w.name.as_deref().filter(|_| !st.choosing).unwrap_or("Search for a place below");
            ui::row(ui, pal, false, "Place", Some(name), |ui| {
                match ui::segmented(ui, pal, &["From time zone", "Chosen location"], usize::from(chosen)) {
                    Some(0) if st.choosing => st.choosing = false,
                    Some(0) if !st.busy => call = words(&["timezone"]),
                    Some(1) if w.chosen.is_none() => st.choosing = true,
                    Some(1) if !st.busy => call = words(&["chosen"]),
                    _ => {}
                }
            });
            if !chosen {
                return;
            }
            ui::row(ui, pal, false, "Another place", Some("Enter a city. What you type is sent to Open-Meteo when you search."), |ui| {
                let go = ui::action(ui, pal, "Search").clicked();
                let field = ui::field(ui, pal, &mut st.query, "Search for a city", 200.0, false).accessible_name("City");
                let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if (go || enter) && !st.busy && !st.query.trim().is_empty() {
                    call = words(&["search", st.query.trim()]);
                }
            });
            for f in &st.results {
                if ui::nav_row(ui, pal, false, &f.name, Some(&format!("{:.2}, {:.2}", f.lat, f.lon)), |_| {}) && !st.busy {
                    call = words(&["at", &f.lat.to_string(), &f.lon.to_string(), &f.name]);
                }
            }
        });
        if let Some((said, failed)) = &st.said {
            ui.add_space(4.0);
            ui.label(RichText::new(said).color(if *failed { pal.red } else { pal.dim }));
        }
        ui::group(ui, pal, Some("Units"), |ui| {
            ui::row(ui, pal, true, "Temperature", None, |ui| {
                let us = w.units == "us";
                if let Some(i) = ui::segmented(ui, pal, &["Celsius", "Fahrenheit"], usize::from(us)) {
                    if !st.busy {
                        call = words(&["units", ["metric", "us"][i]]);
                    }
                }
            });
        });
        // (at a place that nobody warns for there is nothing to choose)
        if let Some(by) = &w.warned_by {
            ui::group(ui, pal, Some("Severe weather"), |ui| {
                let about = format!(
                    "Issued by: {by}. They're listed on the weather card, and you get one notification for each severe warning, even during a game."
                );
                let now = WARNINGS.iter().position(|s| *s == w.warnings).unwrap_or(2);
                ui::row(ui, pal, true, "Official warnings", Some(&about), |ui| {
                    if let Some(i) = ui::segmented(ui, pal, &["Off", "On the card", "Notify me"], now) {
                        if !st.busy {
                            call = words(&["warnings", WARNINGS[i]]);
                        }
                    }
                });
            });
        }
        ui::group(ui, pal, Some("Northern and southern lights"), |ui| {
            let about =
                "Shown to the right of the weather. It measures how disturbed the Earth's magnetic field is, from 0 to 9. The higher it \
                 is, the farther from the poles the lights reach. It's requested from NOAA only while this is on.";
            let now = KP_SHOW.iter().position(|s| *s == w.kp.show).unwrap_or(0);
            ui::row(ui, pal, true, "Kp index in the top bar", Some(about), |ui| {
                if let Some(i) = ui::segmented(ui, pal, &["Off", "Always", "Only when high"], now) {
                    if !st.busy {
                        call = words(&["kp", KP_SHOW[i]]);
                    }
                }
            });
            if now == 2 {
                ui::row(ui, pal, false, "Level", Some("Below this level, only the weather card shows the index"), |ui| {
                    let level = |n: u8| KP_LEVELS[usize::from(n.clamp(1, 9)) - 1];
                    let list =
                        egui::ComboBox::from_id_salt("kp-level").selected_text(level(w.kp.from)).width(200.0_f32.min(ui.available_width()));
                    let list = list.show_ui(ui, |ui| {
                        ui::long_names(ui);
                        for n in 1..=9 {
                            if ui.selectable_label(n == w.kp.from, level(n)).clicked() && n != w.kp.from && !st.busy {
                                call = words(&["kp", "from", &n.to_string()]);
                            }
                        }
                    });
                    list.response.accessible_name("Level");
                });
            }
        });
        let mut time = false;
        ui::group(ui, pal, Some("Time"), |ui| {
            time = ui::nav_row(ui, pal, true, "Time zone", Some("Can also follow your computer's location"), |_| {});
        });
        ui::footnote(
            ui,
            pal,
            "The weather services see your IP address, as every website does, and get the place rounded to two decimals (about 1 km). The \
             weather in the top bar updates within a minute of a change here.",
        );
        if let Some(args) = call {
            self.ask_weather(ctx, args);
        }
        if time {
            self.open_page(Page::DateTime, ctx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn weather(text: &str) -> Weather {
        serde_json::from_str(text).unwrap()
    }

    #[test]
    fn the_programs_answer_is_read() {
        let w = weather(
            r#"{"mode":"timezone","name":"Denver","units":"metric","found_at":null,"chosen":null,"said":"","failed":false,
                "results":[{"name":"Oslo, Norway","lat":59.91,"lon":10.75}]}"#,
        );
        assert!(!w.follows() && w.short() == "Denver" && w.results[0].name == "Oslo, Norway");
        let w = weather(r#"{"mode":null,"name":null,"units":"metric"}"#);
        assert_eq!(w.short(), "No place set");
        assert_eq!(weather(r#"{"mode":"auto","name":"Oslo","units":"us"}"#).short(), "Follows your computer");
        assert_eq!((&w.kp, &w.warned_by), (&Kp::default(), &None));
        assert_eq!(weather(r#"{"mode":"auto","name":"Oslo","units":"us","kp":{"show":"from","from":7}}"#).kp.from, 7);
    }

    /// A failure says why and leaves the page's place; an answer ends the search it came from.
    #[test]
    fn an_answer_ends_the_waiting() {
        let mut app = App::bare();
        app.data.weather = Some(weather(r#"{"mode":"timezone","name":"Denver","units":"metric"}"#));
        (app.weather.busy, app.weather.choosing) = (true, true);
        app.weather_answered(Err("The weather service isn't responding.".into()));
        assert!(!app.weather.busy && app.weather.choosing && app.weather.said.as_ref().is_some_and(|s| s.1));
        assert_eq!(app.data.weather.as_ref().unwrap().short(), "Denver");
        let found = r#"{"mode":"timezone","name":"Denver","units":"metric","results":[{"name":"Oslo, Norway","lat":59.91,"lon":10.75}]}"#;
        app.weather_answered(Ok(weather(found)));
        assert!(app.weather.choosing && app.weather.results.len() == 1, "the results wait for a choice");
        app.weather_answered(Ok(weather(r#"{"mode":"manual","name":"Oslo, Norway","units":"metric","chosen":"Oslo, Norway"}"#)));
        assert!(!app.weather.choosing && app.weather.results.is_empty());
        assert_eq!(app.data.weather.unwrap().short(), "Oslo, Norway");
    }
}

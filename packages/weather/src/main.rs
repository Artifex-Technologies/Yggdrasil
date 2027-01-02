use std::process::ExitCode;

use yggdrasil_weather::ask::{
    fetch, fetch_nowcast, fetch_rain_hours, get_cached, history_paths, hours_for, http_get, learned_weights, load_config, save_place,
    MAX_STATION_KM, MIN_SCORED, PANEL_CACHE_S,
};
use yggdrasil_weather::card;
use yggdrasil_weather::config::{self, Config};
use yggdrasil_weather::kp;
use yggdrasil_weather::locate;
use yggdrasil_weather::nowcast::{self, WatchState};
use yggdrasil_weather::openmeteo;
use yggdrasil_weather::place;
use yggdrasil_weather::report::{self, BarInput};
use yggdrasil_weather::timeutil::{now_epoch, parse_local};
use yggdrasil_weather::verify::{self, Obs, Record};
use yggdrasil_weather::warnings::{self, Clock, Told, Warning};

/// Finds the place from the IP address (beaconDB; not while a VPN is on) and saves it as the automatic place, keeping the rest
/// of `base`.
fn detect_and_save(base: Config) -> Result<Config, String> {
    let f = locate::from_ip().map_err(|e| e.to_string())?;
    let c = Config { name: f.name, lat: f.lat, lon: f.lon, mode: "auto".into(), detected_at: now_epoch(), ..base };
    save_place(&c)?;
    Ok(c)
}

/// `yggdrasil-weather locate`: switch to the automatic place and find it now.
fn cmd_locate() -> ExitCode {
    let base = load_config().unwrap_or(Config {
        name: String::new(),
        lat: 0.0,
        lon: 0.0,
        units: "metric".into(),
        mode: "auto".into(),
        detected_at: 0,
        chosen: None,
        kp: Default::default(),
        warnings: Default::default(),
    });
    match detect_and_save(base) {
        Ok(c) => {
            println!("found {} ({:.2}, {:.2})", c.name, c.lat, c.lon);
            ExitCode::SUCCESS
        }
        Err(e) => die(&e),
    }
}

fn cmd_bar() -> ExitCode {
    // The bar must always print one valid JSON line, even when something is wrong.
    let fail = |msg: &str| {
        println!("{}", serde_json::json!({"text": "", "tooltip": msg}));
        ExitCode::SUCCESS
    };
    let cfg = match load_config() {
        Ok(c) => c,
        Err(e) => return fail(&e),
    };
    let fetched = match fetch(&cfg, PANEL_CACHE_S) {
        Ok(f) => f,
        Err(e) => return fail(&format!("Couldn't load the weather. {e}")),
    };
    let weights = learned_weights();
    let hours = hours_for(&fetched, &weights);
    let input = BarInput {
        hours: &hours,
        utc_offset_s: fetched.forecast.utc_offset_s,
        units: &cfg.units,
        place: &cfg.name,
        how: cfg.how(),
        observed: fetched.station.as_ref().map(|(s, d)| (s, *d)),
        weighted: !weights.is_empty(),
    };
    println!("{}", report::bar_json(&input));
    ExitCode::SUCCESS
}

/// The Yggdrasil panel's bar add-on: always one JSON object, with its card (the weather, or the place and units).
fn cmd_panel() -> ExitCode {
    let st = card::load_state(now_epoch());
    let cfg = match load_config() {
        Ok(c) => c,
        Err(_) => {
            println!(
                "{}",
                serde_json::json!({"text": "Set your location", "state": "warn", "icon": "weather-few-clouds-symbolic",
                "help": "Choose your location in Settings below. It can be found automatically, or you can choose a city.", "card": card::blocks(None, &st, boreas().is_some())})
            );
            return ExitCode::SUCCESS;
        }
    };
    let fetched = fetch(&cfg, PANEL_CACHE_S).ok();
    let weights = learned_weights();
    let hours = fetched.as_ref().map(|f| hours_for(f, &weights)).unwrap_or_default();
    let input = fetched.as_ref().map(|f| BarInput {
        hours: &hours,
        utc_offset_s: f.forecast.utc_offset_s,
        units: &cfg.units,
        place: &cfg.name,
        how: cfg.how(),
        observed: f.station.as_ref().map(|(s, d)| (s, *d)),
        weighted: !weights.is_empty(),
    });
    let outlook = fetch_nowcast(&cfg, PANEL_CACHE_S);
    let sky = get_cached(&openmeteo::current_url(cfg.lat, cfg.lon), PANEL_CACHE_S).ok().and_then(|t| openmeteo::parse_current(&t));
    let rain = fetch_rain_hours(&cfg, PANEL_CACHE_S).and_then(|(hours, offset)| {
        let clock = clock(Some(offset));
        // (without the day: half a day has every time once)
        report::rain_row(&hours, &cfg.units, |t| clock.say(t, t))
    });
    let mut v = report::panel_json(input.as_ref(), outlook.as_ref(), rain, sky, &cfg.units, now_epoch());
    if cfg.kp.show != kp::Show::Off {
        let reading = get_cached(kp::URL, PANEL_CACHE_S).ok().and_then(|t| kp::reading(&kp::parse(&t), now_epoch()));
        if let Some(r) = reading {
            // (without a forecast the place's time is not known, and nothing is said of a time)
            let offset = fetched.as_ref().map(|f| f.forecast.utc_offset_s);
            kp::add(&mut v, cfg.kp, kp::Reading { peak: r.peak.filter(|_| offset.is_some()), ..r }, offset.unwrap_or(0));
        }
    }
    if cfg.warnings != warnings::Show::Off {
        let offset = fetched.as_ref().map(|f| f.forecast.utc_offset_s);
        let all = warnings::fetch(cfg.lat, cfg.lon, now_epoch(), &|url| get_cached(url, PANEL_CACHE_S)).unwrap_or_default();
        warnings::add(&mut v, &all, now_epoch(), clock(offset));
    }
    if st.view == "settings" {
        // the settings take the card's room: the weather stays in the pill
        v["lines"] = serde_json::json!([]);
        v.as_object_mut().map(|o| o.remove("help"));
    }
    v["card"] = card::blocks(Some(&cfg), &st, boreas().is_some());
    println!("{v}");
    ExitCode::SUCCESS
}

/// The weather app, when it is installed.
fn boreas() -> Option<std::path::PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?).map(|d| d.join("boreas")).find(|p| p.is_file())
}

/// `yggdrasil-weather press ID [TEXT]`: a press on the card (the panel runs it, then `panel` again).
fn cmd_press(args: &[String]) -> ExitCode {
    let Some(id) = args.first().filter(|i| i.len() <= 64 && i.chars().all(|c| c.is_ascii_alphanumeric() || "._:-".contains(c))) else {
        return die("usage: press ID [TEXT]");
    };
    if id == card::OPEN {
        // (a session of its own: the panel waits for this program, not for the window)
        let null = std::process::Stdio::null;
        let opened =
            boreas().map(|b| std::process::Command::new("setsid").arg("-f").arg(b).stdin(null()).stdout(null()).stderr(null()).status());
        return if matches!(opened, Some(Ok(s)) if s.success()) { ExitCode::SUCCESS } else { die("Couldn't open Boreas") };
    }
    let now = now_epoch();
    let mut st = card::load_state(now);
    let current = load_config().ok();
    let changed = card::press(
        id,
        args.get(1).map(String::as_str),
        &mut st,
        current,
        now,
        locate::from_timezone,
        locate::from_ip,
        locate::search_places,
    );
    if let Some(c) = changed {
        if let Err(e) = save_place(&c) {
            st.status = e;
        }
    }
    card::save_state(&st);
    ExitCode::SUCCESS
}

/// `yggdrasil-weather place ...`: the same choices for another program, answered in JSON (place.rs).
fn cmd_place(args: &[String]) -> ExitCode {
    let asked = match place::asked(args) {
        Ok(a) => a,
        Err(e) => return die(&e),
    };
    let current = load_config().ok();
    let Some((id, mut st)) = asked else {
        println!("{}", place::answer(current.as_ref(), &card::CardState::default(), false));
        return ExitCode::SUCCESS;
    };
    let changed =
        card::press(&id, None, &mut st, current.clone(), now_epoch(), locate::from_timezone, locate::from_ip, locate::search_places);
    let saved = changed.as_ref().map(save_place);
    let mut failed = false;
    if let Some(Err(e)) = &saved {
        st.status = e.clone();
        failed = true;
    }
    // a press that changes nothing and says why did not do what was asked
    failed |= changed.is_none() && !st.status.is_empty();
    let now = if matches!(saved, Some(Ok(()))) { changed } else { current };
    println!("{}", place::answer(now.as_ref(), &st, failed));
    ExitCode::SUCCESS
}

/// Run every 10 minutes (a systemd user timer): one notification when rain is about to start.
fn cmd_watch() -> ExitCode {
    let mut cfg = match load_config() {
        Ok(c) => c,
        Err(e) => return die(&e),
    };
    // the automatic place is found again every few hours (a laptop travels); if that fails, or a VPN is on, the last place stays
    if cfg.mode == "auto" && now_epoch() - cfg.detected_at > 3 * 3600 {
        match detect_and_save(cfg.clone()) {
            Ok(c) => cfg = c,
            Err(e) => eprintln!("yggdrasil-weather: keeping {}: {e}", cfg.name),
        }
    }
    let Some(o) = fetch_nowcast(&cfg, 300) else { return die("no nowcast (offline, or Open-Meteo did not answer)") };
    let Some(path) = config::data_dir().map(|d| d.join("nowcast-state.json")) else { return die("no data directory") };
    let mut st: WatchState = std::fs::read_to_string(&path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
    let before = st.clone();
    if let Some((title, body)) = nowcast::decide(&o, now_epoch(), &mut st) {
        // no -A: notify-send waits for an answer when it offers actions
        let sent = std::process::Command::new("notify-send")
            .args(["-a", "Weather", "-i", "weather-showers-symbolic", &title, &body])
            .stdin(std::process::Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if !sent {
            return die("notify-send failed");
        }
        println!("{title}: {body}");
    }
    if st != before {
        let _ = std::fs::create_dir_all(path.parent().unwrap());
        if let Err(e) = std::fs::write(&path, serde_json::to_string(&st).unwrap()) {
            return die(&e.to_string());
        }
    }
    ExitCode::SUCCESS
}

fn clock(offset: Option<i64>) -> Clock {
    Clock { offset, h24: yggdrasil_conf::PanelConf::load().clock_24h }
}

/// Run every 10 minutes beside the rain watch, also during a game: one notification for each new severe warning.
fn cmd_warnings() -> ExitCode {
    let cfg = match load_config() {
        Ok(c) => c,
        Err(e) => return die(&e),
    };
    if cfg.warnings != warnings::Show::Notify || warnings::services(cfg.lat, cfg.lon).is_empty() {
        return ExitCode::SUCCESS;
    }
    let now = now_epoch();
    let Some(all) = warnings::fetch(cfg.lat, cfg.lon, now, &|url| get_cached(url, 300)) else { return die("no answer about warnings") };
    let Some(path) = config::data_dir().map(|d| d.join("warnings-told.json")) else { return die("no data directory") };
    let mut told: Told = std::fs::read_to_string(&path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
    let before = told.clone();
    let new: Vec<Warning> = told.new_ones(&all, now).into_iter().cloned().collect();
    if !new.is_empty() {
        // all but the American service give their times in UTC; the forecast knows the place's own
        let utc = new.iter().any(|w| w.offset.is_none());
        let offset = utc.then(|| fetch(&cfg, 3600).ok()).flatten().map(|f| f.forecast.utc_offset_s);
        for w in &new {
            let (title, text) = w.told(now, clock(offset));
            // (the panel reads a notification's text as markup)
            let text = text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
            let urgency = if w.level == warnings::Level::Extreme { "critical" } else { "normal" };
            let sent = std::process::Command::new("notify-send")
                .args(["-a", "Weather", "-i", "weather-severe-alert-symbolic", "-u", urgency, "--", &title, &text])
                .stdin(std::process::Stdio::null())
                .status();
            if !sent.is_ok_and(|s| s.success()) {
                return die("notify-send failed");
            }
            println!("{title}: {text}");
        }
    }
    if told != before {
        let _ = std::fs::create_dir_all(path.parent().unwrap());
        if let Err(e) = std::fs::write(&path, serde_json::to_string(&told).unwrap_or_default()) {
            return die(&e.to_string());
        }
    }
    ExitCode::SUCCESS
}

fn cmd_forecast(n_hours: usize) -> ExitCode {
    let cfg = match load_config() {
        Ok(c) => c,
        Err(e) => return die(&e),
    };
    let f = match fetch(&cfg, PANEL_CACHE_S) {
        Ok(f) => f,
        Err(e) => return die(&e),
    };
    let weights = learned_weights();
    let hours = hours_for(&f, &weights);
    let Some(start) = report::current_index(&hours, f.forecast.utc_offset_s, now_epoch()) else { return die("no forecast data") };
    println!("{}  ({})", cfg.name, if weights.is_empty() { "models weighted equally" } else { "weighted by measured accuracy" });
    println!("{:<17} {:>6} {:>13} {:>9} {:>6}  agreement", "time", "temp", "models", "ens +/-", "rain");
    for h in hours.iter().skip(start).take(n_hours).step_by(3) {
        let u = |c: f64| format!("{:.0}", report::to_units(c, &cfg.units));
        let half = |a: f64, b: f64| format!("{:.0}", (report::to_units(b, &cfg.units) - report::to_units(a, &cfg.units)) / 2.0);
        let ens = h.ensemble.map(|(a, _, b)| half(a, b)).unwrap_or_else(|| "-".into());
        println!(
            "{:<17} {:>6} {:>13} {:>9} {:>5}%  {}",
            h.time.replace('T', " "),
            u(h.mean),
            format!("{} to {}", u(h.low), u(h.high)),
            ens,
            h.precip_prob.map(|p| format!("{p:.0}")).unwrap_or_else(|| "-".into()),
            h.confidence.label()
        );
    }
    if let Some((s, km)) = &f.station {
        println!("measured at {} ({:.0} km away): {:.1} deg C", s.id, km, s.temp_c);
    } else {
        println!("no weather station within {MAX_STATION_KM:.0} km for measured readings");
    }
    ExitCode::SUCCESS
}

fn cmd_set_location(args: &[String]) -> ExitCode {
    let base = load_config().unwrap_or(Config {
        name: String::new(),
        lat: 0.0,
        lon: 0.0,
        units: "metric".into(),
        mode: "manual".into(),
        detected_at: 0,
        chosen: None,
        kp: Default::default(),
        warnings: Default::default(),
    });
    let cfg = if args.first().map(String::as_str) == Some("--coords") {
        let (Some(lat), Some(lon)) = (args.get(1).and_then(|s| s.parse().ok()), args.get(2).and_then(|s| s.parse().ok())) else {
            return die("usage: set-location --coords LAT LON [NAME]");
        };
        let name = if args.len() > 3 { args[3..].join(" ") } else { format!("{lat:.2}, {lon:.2}") };
        Config {
            name: name.clone(),
            lat,
            lon,
            mode: "manual".into(),
            detected_at: 0,
            chosen: Some(config::Chosen { name, lat, lon }),
            ..base
        }
    } else {
        let query = args.join(" ");
        if query.trim().is_empty() {
            return die("usage: set-location CITY  |  set-location --coords LAT LON [NAME]");
        }
        let places = match http_get(&openmeteo::geocode_url(&query)).and_then(|t| openmeteo::parse_places(&t)) {
            Ok(p) => p,
            Err(e) => return die(&e),
        };
        let Some(p) = places.first() else { return die(&format!("no place found for {query:?}")) };
        for (i, other) in places.iter().enumerate().skip(1) {
            eprintln!("(other match {i}: {} at {:.3},{:.3}; use --coords to pick it)", other.label(), other.latitude, other.longitude);
        }
        Config {
            name: p.label(),
            lat: p.latitude,
            lon: p.longitude,
            mode: "manual".into(),
            detected_at: 0,
            chosen: Some(config::Chosen { name: p.label(), lat: p.latitude, lon: p.longitude }),
            ..base
        }
    };
    match save_place(&cfg) {
        Ok(()) => {
            println!("location set to {} ({:.3}, {:.3})", cfg.name, cfg.lat, cfg.lon);
            ExitCode::SUCCESS
        }
        Err(e) => die(&e),
    }
}

fn cmd_units(u: &str) -> ExitCode {
    let Ok(mut c) = load_config() else { return die("set a location first") };
    if u != "metric" && u != "us" {
        return die("units must be metric or us");
    }
    c.units = u.into();
    match save_place(&c) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => die(&e),
    }
}

/// Run hourly (a systemd timer): store what each model predicts for the next 24 hours and
/// what the nearest station actually measured. Scoring needs days of this.
fn cmd_record() -> ExitCode {
    let cfg = match load_config() {
        Ok(c) => c,
        Err(e) => return die(&e),
    };
    let Some((rp, op)) = history_paths() else { return die("no data directory") };
    let f = match fetch(&cfg, 0) {
        Ok(f) => f,
        Err(e) => return die(&e),
    };
    let now = now_epoch();
    let off = f.forecast.utc_offset_s;
    let mut records = vec![];
    for m in &f.forecast.models {
        for (i, t) in f.forecast.times.iter().enumerate() {
            let (Some(target), Some(Some(p))) = (parse_local(t, off), m.temp_c.get(i)) else { continue };
            if target > now && target <= now + 24 * 3600 {
                records.push(Record { source: m.source.clone(), issued: now, target, predicted_c: *p });
            }
        }
    }
    if let Err(e) = verify::append_jsonl(&rp, &records) {
        return die(&e.to_string());
    }
    let mut stored_obs = false;
    if let Some((s, _)) = &f.station {
        let known: Vec<Obs> = verify::read_jsonl(&op);
        if !known.iter().any(|o| o.epoch == s.obs_epoch && o.station == s.id) {
            let _ = verify::append_jsonl(&op, &[Obs { epoch: s.obs_epoch, temp_c: s.temp_c, station: s.id.clone() }]);
            stored_obs = true;
        }
    }
    prune(&rp, now - 30 * 86_400);
    println!("recorded {} predictions{}", records.len(), if stored_obs { " and 1 measurement" } else { "" });
    ExitCode::SUCCESS
}

/// Keep the history file bounded: drop predictions whose target is older than `cutoff`.
fn prune(path: &std::path::Path, cutoff: i64) {
    if std::fs::metadata(path).map(|m| m.len()).unwrap_or(0) < 4_000_000 {
        return;
    }
    let keep: Vec<Record> = verify::read_jsonl::<Record>(path).into_iter().filter(|r| r.target >= cutoff).collect();
    let tmp = path.with_extension("jsonl.tmp");
    let _ = std::fs::remove_file(&tmp);
    if verify::append_jsonl(&tmp, &keep).is_ok() {
        let _ = std::fs::rename(&tmp, path);
    }
}

fn cmd_score() -> ExitCode {
    let Some((rp, op)) = history_paths() else { return die("no data directory") };
    let (records, obs): (Vec<Record>, Vec<Obs>) = (verify::read_jsonl(&rp), verify::read_jsonl(&op));
    let scores = verify::score(&records, &obs, 1800);
    let weights = verify::weights(&scores, MIN_SCORED);
    println!("{} predictions and {} measurements on file", records.len(), obs.len());
    if scores.is_empty() {
        println!("nothing scored yet: needs predictions whose time has passed and a measurement near that time.\nRun `yggdrasil-weather record` hourly (the systemd timer does this).");
        return ExitCode::SUCCESS;
    }
    println!("{:<16} {:>6} {:>9} {:>9} {:>8}", "source", "n", "MAE (C)", "bias (C)", "weight");
    let mut rows: Vec<_> = scores.iter().collect();
    rows.sort_by(|a, b| a.1.mae.partial_cmp(&b.1.mae).unwrap());
    for (k, s) in rows {
        let w = weights.get(k).map(|w| format!("{w:.2}")).unwrap_or_else(|| format!("1.00 (<{MIN_SCORED} samples)"));
        println!("{:<16} {:>6} {:>9.2} {:>+9.2} {:>8}", k, s.n, s.mae, s.bias, w);
    }
    ExitCode::SUCCESS
}

fn die(msg: &str) -> ExitCode {
    eprintln!("yggdrasil-weather: {msg}");
    ExitCode::from(1)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("bar") => cmd_bar(),
        Some("panel") => cmd_panel(),
        Some("press") => cmd_press(&args[1..]),
        Some("place") => cmd_place(&args[1..]),
        Some("watch") => cmd_watch(),
        Some("warnings") => cmd_warnings(),
        Some("forecast") => cmd_forecast(args.get(1).and_then(|s| s.parse().ok()).unwrap_or(24)),
        Some("set-location") => cmd_set_location(&args[1..]),
        Some("units") if args.len() == 2 => cmd_units(&args[1]),
        Some("record") => cmd_record(),
        Some("locate") => cmd_locate(),
        Some("score") => cmd_score(),
        _ => {
            eprintln!("usage: yggdrasil-weather bar | panel | press ID [TEXT] | place [...] | watch | warnings | forecast [HOURS] | set-location CITY | set-location --coords LAT LON [NAME] | units metric|us | locate | record | score");
            ExitCode::from(2)
        }
    }
}

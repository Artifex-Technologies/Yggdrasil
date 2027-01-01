use std::fs;
use std::path::PathBuf;
use yggdrasil_daylight::place::{find, Files, Source};

/// A folder of the test's own with the weather's file, the zone tables and the link that /etc/localtime is.
struct Made {
    dir: PathBuf,
    files: Files,
}

const TAB_1970: &str = "# a comment\n\
    US\t+394421-1045903\tAmerica/Denver\tMountain (most areas)\n\
    US\t+340308-1181434\tAmerica/Los_Angeles\tPacific\n\
    DE,DK,NO,SE,SJ\t+5230+01322\tEurope/Berlin\tmost of Germany\n\
    AQ\t-720041+0023106\tAntarctica/Troll\tTroll\n\
    XX\tnonsense\tNo/Where\n\
    XX\t+9999+00000\tToo/Far\n\
    XX\n";
const TAB: &str = "# a comment\nNO\t+5955+01045\tEurope/Oslo\nIN\t+2232+08822\tAsia/Kolkata\n";
const ZI: &str = "# version 2026b\nR d 1916 o - Jun 14 23s 1 S\nZ America/Denver -6:59:56 - LMT 1883 N 18 19u\n\
    L America/Los_Angeles US/Pacific\nL Asia/Kolkata Asia/Calcutta\nL Europe/Berlin Arctic/Longyearbyen\n\
    L One/Way Other/Way\nL Other/Way One/Way\n";

impl Made {
    fn new(name: &str) -> Made {
        let dir = std::env::temp_dir().join(format!("ygg-daylight-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let zones = dir.join("usr/share/zoneinfo");
        fs::create_dir_all(&zones).unwrap();
        fs::write(zones.join("zone1970.tab"), TAB_1970).unwrap();
        fs::write(zones.join("zone.tab"), TAB).unwrap();
        fs::write(zones.join("tzdata.zi"), ZI).unwrap();
        let files = Files { weather: dir.join("weather.json"), zones, localtime: dir.join("localtime"), tz: None };
        Made { dir, files }
    }

    fn weather(&self, text: &str) {
        fs::write(&self.files.weather, text).unwrap();
    }

    fn link(&self, to: &str) {
        let _ = fs::remove_file(&self.files.localtime);
        std::os::unix::fs::symlink(to, &self.files.localtime).unwrap();
    }

    /// Latitude, longitude, and where they are from.
    fn found(&self, hours: f64) -> (f64, f64, Source) {
        let (place, source) = find(&self.files, hours);
        ((place.latitude() * 100.0).round() / 100.0, (place.longitude() * 100.0).round() / 100.0, source)
    }

    fn zone(&mut self, tz: &str) -> (f64, f64, Source) {
        self.files.tz = Some(tz.into());
        self.found(-3.0)
    }
}

impl Drop for Made {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn named(zone: &str) -> Source {
    Source::Zone(zone.into())
}

#[test]
fn a_place_chosen_by_hand_comes_first() {
    let m = Made::new("chosen");
    m.link("../usr/share/zoneinfo/America/Denver");
    m.weather(r#"{"name": "Kyoto", "lat": 35.01, "lon": 135.77, "units": "metric", "mode": "manual", "detected_at": 0}"#);
    assert_eq!(m.found(9.0), (35.01, 135.77, Source::Chosen("Kyoto".into())));
    // it counts without a name too
    m.weather(r#"{"lat": 35.01, "lon": 135.77, "mode": "manual"}"#);
    assert_eq!(m.found(9.0), (35.01, 135.77, Source::Chosen(String::new())));
    // a file from before there were modes was chosen by hand
    m.weather(r#"{"name": "Kyoto", "lat": 35.01, "lon": 135.77}"#);
    assert_eq!(m.found(9.0), (35.01, 135.77, Source::Chosen("Kyoto".into())));
}

#[test]
fn a_place_the_weather_found_by_itself_does_not_count() {
    let m = Made::new("auto");
    m.link("../usr/share/zoneinfo/America/Denver");
    for text in [
        r#"{"name": "Here", "lat": 35.01, "lon": 135.77, "mode": "auto", "detected_at": 5}"#,
        // one that was chosen earlier and given up since is only kept for a click on "Chosen location"
        r#"{"name": "Here", "lat": 1, "lon": 2, "mode": "auto", "chosen": {"name": "Kyoto", "lat": 35.01, "lon": 135.77}}"#,
        r#"{"name": "Denver", "lat": 1, "lon": 2, "mode": "timezone"}"#,
        r#"{"name": "x", "lat": 1, "lon": 2, "mode": "another"}"#,
        r#"{"name": "x", "lat": 91, "lon": 2, "mode": "manual"}"#,
        r#"{"name": "x", "lon": 2, "mode": "manual"}"#,
        r#"{"name": "x", "lat": "35", "lon": 2}"#,
        "{",
        "",
    ] {
        m.weather(text);
        assert_eq!(m.found(-7.0), (39.74, -104.98, named("America/Denver")), "{text}");
    }
}

#[test]
fn the_time_zone_has_a_main_city() {
    let mut m = Made::new("zone");
    // the link as systemd makes it, a full path, and the tables' second and third copies
    for to in [
        "../usr/share/zoneinfo/America/Denver",
        "/usr/share/zoneinfo/America/Denver",
        "/usr/share/zoneinfo/posix/America/Denver",
        "/usr/share/zoneinfo/right/America/Denver",
    ] {
        m.link(to);
        assert_eq!(m.found(0.0), (39.74, -104.98, named("America/Denver")), "{to}");
    }
    // a link to a link, as some systems have it
    let file = m.files.zones.join("Europe/Berlin");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(&file, "TZif").unwrap();
    std::os::unix::fs::symlink(&file, m.dir.join("static")).unwrap();
    m.link("static");
    assert_eq!(m.found(0.0), (52.5, 13.37, named("Europe/Berlin")));
    // TZ goes before the link, in each of the ways it is written
    assert_eq!(m.zone("Antarctica/Troll"), (-72.01, 2.52, named("Antarctica/Troll")));
    assert_eq!(m.zone(":America/Los_Angeles"), (34.05, -118.24, named("America/Los_Angeles")));
    assert_eq!(m.zone("/usr/share/zoneinfo/America/Los_Angeles"), (34.05, -118.24, named("America/Los_Angeles")));
    // and as the link itself, which is there to spare a program some reading
    m.link("../usr/share/zoneinfo/America/Denver");
    let link = m.files.localtime.to_str().unwrap().to_string();
    assert_eq!(m.zone(&format!(":{link}")), (39.74, -104.98, named("America/Denver")));
    // one that is only in zone.tab, where every country has its own
    assert_eq!(m.zone("Europe/Oslo"), (59.92, 10.75, named("Europe/Oslo")));
}

#[test]
fn an_old_name_leads_to_the_new_one() {
    let mut m = Made::new("alias");
    assert_eq!(m.zone("US/Pacific"), (34.05, -118.24, named("America/Los_Angeles")));
    assert_eq!(m.zone("Asia/Calcutta"), (22.53, 88.37, named("Asia/Kolkata")));
    // two names that lead to each other lead nowhere
    assert_eq!(m.zone("One/Way").2, Source::Clock);
    // without tzdata.zi: the list of links as the tz project writes it
    fs::remove_file(m.files.zones.join("tzdata.zi")).unwrap();
    assert_eq!(m.zone("US/Pacific").2, Source::Clock);
    fs::write(m.files.zones.join("backward"), "# links\nLink\tAmerica/Los_Angeles\tUS/Pacific\nLink\tUS/Pacific\t\tOld/Pacific # x\n")
        .unwrap();
    assert_eq!(m.zone("US/Pacific"), (34.05, -118.24, named("America/Los_Angeles")));
    assert_eq!(m.zone("Old/Pacific"), (34.05, -118.24, named("America/Los_Angeles")));
}

#[test]
fn without_a_city_the_clock_tells_the_longitude() {
    let mut m = Made::new("clock");
    for tz in ["", "UTC", "<+03>-3", "EST5EDT", "Etc/GMT+3", "No/Where", "Too/Far", "nonsense", "../../../etc/passwd", "#", "XX"] {
        assert_eq!(m.zone(tz), (40.0, -45.0, Source::Clock), "{tz}");
    }
    // no link, a file in its place, and no tables at all
    m.files.tz = None;
    assert_eq!(m.found(5.5), (40.0, 82.5, Source::Clock));
    fs::write(&m.files.localtime, "TZif").unwrap();
    assert_eq!(m.found(-11.0), (40.0, -165.0, Source::Clock));
    fs::remove_dir_all(&m.dir).unwrap();
    m.files.tz = Some("America/Denver".into());
    assert_eq!(m.found(-7.0), (40.0, -105.0, Source::Clock));
    // clocks beyond the date line
    assert_eq!(m.found(12.0), (40.0, -180.0, Source::Clock));
    assert_eq!(m.found(14.0), (40.0, -150.0, Source::Clock));
    assert_eq!(m.found(f64::NAN), (40.0, 0.0, Source::Clock));
}

/// Whoever asks for the place may be the lock screen: it never waits for a file.
#[test]
fn a_pipe_in_the_place_of_the_weathers_file_keeps_nobody_waiting() {
    let mut made = Made::new("pipe");
    let pipe = std::ffi::CString::new(made.files.weather.to_str().unwrap()).unwrap();
    // SAFETY: a path that ends in a zero
    assert_eq!(unsafe { libc::mkfifo(pipe.as_ptr(), 0o600) }, 0);
    let (tell, told) = std::sync::mpsc::channel();
    std::thread::spawn(move || tell.send(made.zone("Europe/Berlin")));
    let (.., source) = told.recv_timeout(std::time::Duration::from_secs(20)).expect("an answer");
    assert_eq!(source, Source::Zone("Europe/Berlin".into()));
}

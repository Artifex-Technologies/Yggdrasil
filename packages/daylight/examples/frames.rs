//! Pictures of a day file to look at, and the time they take. Nothing of this is installed.
//!
//!   cargo run --release --example frames -- FILE.day time
//!       the processor's time for a picture of 3440 x 1440 points, over a day, and how many pictures the day has
//!   cargo run --release --example frames -- FILE.day FOLDER LATITUDE LONGITUDE HOURS SCALE TIME...
//!       FOLDER/TIME.png for each time: seconds since 1970, or sunrise, day, sunset or night

use std::path::Path;
use yggdrasil_daylight::{sky::Place, Day, Phase, View};

type Fault = Box<dyn std::error::Error>;

fn main() -> Result<(), Fault> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        [file, "time"] => measure(file.as_ref()),
        [file, folder, lat, lon, hours, scale, ref times @ ..] if !times.is_empty() => {
            let place = Place::new(lat.parse()?, lon.parse()?).ok_or("no such place")?;
            pictures(&Day::open(file.as_ref())?, folder.as_ref(), place, hours.parse()?, scale.parse()?, times)
        }
        _ => Err("see the first lines of examples/frames.rs".into()),
    }
}

fn pictures(day: &Day, folder: &Path, place: Place, hours: f64, scale: usize, times: &[&str]) -> Result<(), Fault> {
    let (w, h) = day.size();
    let view = View::new(scale, 0, 0, w * scale, h * scale);
    let mut out = vec![0; view.stride * view.height];
    for time in times {
        let look = match *time {
            "sunrise" => day.still(Phase::Sunrise),
            "day" => day.still(Phase::Day),
            "sunset" => day.still(Phase::Sunset),
            "night" => day.still(Phase::Night),
            time => day.look(time.parse()?, place, hours),
        };
        day.paint(&look, &view, &mut out)?;
        out.as_chunks_mut::<4>().0.iter_mut().for_each(|p| p.swap(0, 2));
        let file = std::fs::File::create(folder.join(format!("{time}.png")))?;
        let mut png = png::Encoder::new(file, view.width as u32, view.height as u32);
        png.set_color(png::ColorType::Rgba);
        png.write_header()?.write_image_data(&out)?;
    }
    Ok(())
}

/// The processor's time this thread has used, in milliseconds.
fn used() -> f64 {
    let mut t = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: a clock that every Linux has, and room for its answer
    unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut t) };
    t.tv_sec as f64 * 1e3 + t.tv_nsec as f64 / 1e6
}

fn measure(file: &Path) -> Result<(), Fault> {
    let start = used();
    let day = Day::open(file)?;
    println!("reading the file: {:.2} ms", used() - start);
    let (w, h) = day.size();
    let scale = 3440usize.div_ceil(w).max(1440usize.div_ceil(h));
    let view = View::new(scale, (w * scale - 3440) / 2, (h * scale - 1440) / 2, 3440, 1440);
    let tokyo = Place::new(35.7, 139.7).ok_or("no such place")?;
    // (2026-10-25 in Tokyo, the night before the full moon)
    let start_of_day = 1_792_854_000;
    let mut taken = [const { vec![] }; 4];
    for quarter in 0..96 {
        let time = start_of_day + quarter * 900;
        let start = used();
        // memory that nobody has touched before, as a new picture for the screen has it
        let mut out = vec![0; view.stride * view.height];
        day.frame(time, tokyo, 9.0, &view, &mut out, &mut None)?;
        let drawn = used();
        let mut shown = None;
        day.frame(time, tokyo, 9.0, &view, &mut out, &mut shown)?;
        let again = used();
        assert!(!day.frame(time, tokyo, 9.0, &view, &mut out, &mut shown)?);
        let same = used();
        day.next(time, tokyo, 9.0);
        for (list, t) in taken.iter_mut().zip([drawn - start, again - drawn, same - again, used() - same]) {
            list.push(t);
        }
    }
    for (what, list) in
        ["a picture into new memory", "the same into memory in use", "nothing has changed", "when to look again"].iter().zip(&mut taken)
    {
        list.sort_by(f64::total_cmp);
        println!("{what}: {:.2} ms in the middle, {:.2} ms at most", list[list.len() / 2], list[list.len() - 1]);
    }
    let (mut time, mut pictures) = (start_of_day, 0);
    while time < start_of_day + 86_400 {
        time = day.next(time, tokyo, 9.0);
        pictures += 1;
    }
    println!("{pictures} pictures in this day");
    Ok(())
}

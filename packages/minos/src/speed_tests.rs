//! How fast big folders are (YGG-366): measured, not judged, so these run only when asked for.
//! `MINOS_SPEED_MANY=<folder of many files> MINOS_SPEED_PHOTOS=<folder of large photos> CARGO_PROFILE_DEV_OPT_LEVEL=3 cargo test --bin minos speed_tests -- --ignored --nocapture --test-threads 1`

use super::undo_tests::Window;
use super::*;

fn folder(var: &str) -> Option<PathBuf> {
    let found = std::env::var_os(var).map(PathBuf::from).filter(|p| p.is_dir());
    if found.is_none() {
        eprintln!("{var} names no folder: nothing measured");
    }
    found
}

/// The memory this process has, in MB.
fn memory() -> u64 {
    let s = std::fs::read_to_string("/proc/self/statm").unwrap_or_default();
    s.split_whitespace().nth(1).and_then(|n| n.parse::<u64>().ok()).unwrap_or(0) * 4096 / 1_000_000
}

/// The window in a home of its own, with `folder` open.
fn opened(folder: &Path, view: ViewMode) -> (Window, Duration) {
    let home = std::env::temp_dir().join(format!("minos-speed-{}", std::process::id()));
    std::fs::create_dir_all(home.join("home/Documents")).unwrap();
    let mut w = Window::new(&home);
    w.app.apply(&w.ctx, vec![Action::SetView(0, view)]);
    let since = Instant::now();
    w.app.apply(&w.ctx, vec![Action::Go(0, folder.to_path_buf())]);
    while w.app.panes[0].cur().shown().is_empty() {
        w.draw(Default::default(), vec![]);
    }
    let took = since.elapsed();
    (w, took)
}

/// The time of one drawn window, of the middle one of 21.
fn frame(w: &mut Window) -> Duration {
    // (`draw` draws four)
    let mut all: Vec<Duration> = (0..21)
        .map(|_| {
            let since = Instant::now();
            w.draw(Default::default(), vec![]);
            since.elapsed() / 4
        })
        .collect();
    all.sort();
    all[10]
}

#[test]
#[ignore = "a measurement"]
fn many_files() {
    let Some(d) = folder("MINOS_SPEED_MANY") else { return };
    for view in [ViewMode::Details, ViewMode::Gallery] {
        let (mut w, took) = opened(&d, view);
        println!("{view:?}, {} files: listed after {took:?}, a frame takes {:?}", w.app.panes[0].cur().shown().len(), frame(&mut w));
    }
}

#[test]
#[ignore = "a measurement"]
fn photos() {
    let Some(d) = folder("MINOS_SPEED_PHOTOS") else { return };
    let before = memory();
    let (mut w, _) = opened(&d, ViewMode::Gallery);
    let (since, mut most) = (Instant::now(), 0);
    let mut last = (Instant::now(), 0);
    while last.0.elapsed() < Duration::from_secs(2) {
        w.draw(Default::default(), vec![]);
        let now = memory();
        most = most.max(now);
        if now.abs_diff(last.1) > 2 {
            last = (Instant::now(), now);
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    println!("photos: at rest after {:?}, {} MB more, {} MB at most", last.0 - since, memory().saturating_sub(before), most - before);
}

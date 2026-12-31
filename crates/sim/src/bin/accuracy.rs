//! Prints how far the measured delay is from the true one, for many scenes.
//!
//! `cargo run --release --bin accuracy [name]`

use sim::{Webcam, scenes};
use tracker::{Status, Tracker};

fn main() {
    let filter = std::env::args().nth(1).unwrap_or_default();
    println!(
        "{:<24} {:>6} {:>8} {:>7} {:>7} {:>6} {:>6}  every second, ms per frame",
        "scene", "true", "measured", "error", "worst", "+-", "match"
    );
    for (name, config) in scenes()
        .into_iter()
        .filter(|(n, _)| n.split(',').next().is_some() && filter.split('|').any(|f| n.contains(f)))
    {
        let mut webcam = Webcam::new(config);
        let mut tracker = Tracker::new(webcam.layout);
        webcam.marker_light = tracker.marker_light();
        let (w, h) = (webcam.config.width, webcam.config.height);
        let (mut results, mut states) = (Vec::new(), String::new());
        let (mut seen, mut wrong) = (0, 0);
        let mut spent = std::time::Duration::ZERO;
        let frames = (15.0 * webcam.config.fps) as usize;
        for i in 0..frames {
            let rgba = webcam.frame(i);
            let start = std::time::Instant::now();
            tracker.process(&rgba, w, h, webcam.time(i));
            spent += start.elapsed();
            webcam.marker_light = tracker.marker_light();
            if let Some(found) = tracker.marker_positions() {
                let truth = webcam.markers(i);
                let off = (0..4)
                    .map(|k| truth[k].distance(found[k]))
                    .fold(0.0, f64::max);
                seen += 1;
                wrong += usize::from(off > 0.012 * w as f64);
            }
            if (i + 1) % webcam.config.fps as usize == 0 {
                states.push(match tracker.status() {
                    Status::NoBox => 'b',
                    Status::NoCursor => 'c',
                    Status::NoMovement => 's',
                    Status::NoMouse => 'm',
                    Status::Collecting(_) => '.',
                    Status::Unclear => '?',
                    Status::Measured => '#',
                });
                if tracker.status() == Status::Measured {
                    results.extend(tracker.fit().map(|f| f.delay - webcam.config.delay));
                }
            }
        }
        let c = &webcam.config;
        let (mouse_row, cursor_row) = webcam.rows();
        let shutter = (mouse_row - cursor_row) * c.readout;
        let per_frame = spent.as_secs_f64() * 1000.0 / frames as f64;
        let worst = results
            .iter()
            .fold(0.0_f64, |m, e| if e.abs() > m.abs() { *e } else { m });
        match tracker.last() {
            Some(m) => print!(
                "{name:<24} {:>6.1} {:>8.1} {:>+7.1} {:>+7.1} {:>6.1} {:>6.3}  {states} {per_frame:.2}",
                c.delay * 1e3,
                m.fit.delay * 1e3,
                (m.fit.delay - c.delay) * 1e3,
                worst * 1e3,
                m.fit.error * 1e3,
                m.fit.correlation,
            ),
            None => print!(
                "{name:<24} {:>6.1} {:>8} {:>30} {states} {per_frame:.2}",
                c.delay * 1e3,
                "-",
                ""
            ),
        }
        print!("  box {}%", 100 * seen / frames);
        if wrong > 0 {
            print!(" WRONG {wrong}");
        }
        if shutter != 0.0 {
            print!("  (shutter explains {:+.1})", shutter * 1e3);
        }
        println!();
    }
}
